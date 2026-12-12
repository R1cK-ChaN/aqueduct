"""Exercise the recording inventory with synthetic file names and public records."""

from datetime import UTC, date, datetime, timedelta
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch


RESEARCH = Path(__file__).resolve().parents[1]
COMMAND = RESEARCH / "recording_days.py"
SPEC = importlib.util.spec_from_file_location("recording_days", COMMAND)
inventory = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(inventory)
NOW = datetime(2000, 1, 3, 5, 30, tzinfo=UTC)
EXAMPLE = RESEARCH / "example" / "registry"


def recording(folder, day, hour, opened=1, suffix=".hlrec.zst"):
    return folder / f"synth-feed-{day}T{hour:02}-{opened}{suffix}"


def command(*args):
    return subprocess.run([sys.executable, "-I", "-B", COMMAND, *args], capture_output=True, text=True)


class RecordingDaysTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name) / "synth-feed"
        self.root.mkdir()

    def test_coverage_counts_open_hours_and_all_file_bytes(self):
        for day in ("20000102", "20000101"):
            folder = self.root / day
            folder.mkdir()
            for hour in range(24):
                if day == "20000102" and hour in (0, 2, 12, 23):
                    continue
                recording(folder, day, hour).write_bytes(b"x")
        second = self.root / "20000102"
        recording(second, "20000102", 1, 2).write_bytes(b"abc")
        recording(second, "20000102", 2, suffix=".truncated.hlrec.zst").write_bytes(b"x")
        recording(second, "20000102", 12, suffix=".hlrec.zst.part").touch()

        report = inventory.recordings(self.root, now=NOW)
        first, last = report["days"]
        self.assertEqual(first, {
            "day": "2000-01-01", "files": 24, "bytes": 24, "hours": 24,
            "missing_hours": [], "unfinished": False, "used_by": [],
        })
        self.assertEqual(last, {
            "day": "2000-01-02", "files": 22, "bytes": 24, "hours": 21,
            "missing_hours": [0, 12, 23], "unfinished": False, "used_by": [],
        })
        self.assertEqual(inventory.recordings(second, now=NOW)["days"], [last])

    def test_missing_days_stop_at_the_recorded_bounds(self):
        for day in ("20000226", "20000227", "20000302", "20000303"):
            (self.root / day).mkdir()
        for day in ("20000227", "20000302"):
            recording(self.root / day, day, 12).touch()
        result = command(self.root, "--json")
        self.assertEqual(result.returncode, 0, result.stderr)
        days = json.loads(result.stdout)["days"]
        self.assertEqual([row["day"] for row in days], [
            "2000-02-27", "2000-02-28", "2000-02-29", "2000-03-01", "2000-03-02",
        ])
        for row in days[1:-1]:
            self.assertEqual((row["files"], row["bytes"], row["hours"]), (0, 0, 0))
            self.assertEqual(row["missing_hours"], list(range(24)))
            self.assertFalse(row["unfinished"])
        table = command(self.root)
        self.assertEqual(table.returncode, 0, table.stderr)
        self.assertEqual([line.split()[1] for line in table.stdout.splitlines()[2:]],
                         ["gaps", "missing", "missing", "missing", "gaps"])

    def test_open_file_today_extends_the_range_without_adding_coverage(self):
        recording(self.root, "20000101", 23).touch()
        recording(self.root, "20000102", 4, suffix=".hlrec.zst.part").touch()
        self.assertEqual(len(inventory.recordings(self.root, now=NOW)["days"]), 1)

        recording(self.root, "20000103", 5, suffix=".hlrec.zst.part").write_bytes(b"SYNTH")
        first, gap, today = inventory.recordings(self.root, now=NOW)["days"]
        self.assertEqual(first["day"], "2000-01-01")
        self.assertEqual(gap["missing_hours"], list(range(24)))
        self.assertEqual(today, {
            "day": "2000-01-03", "files": 0, "bytes": 0, "hours": 0,
            "missing_hours": list(range(5)), "unfinished": True, "used_by": [],
        })

    def test_flat_directory_uses_caller_time_in_utc(self):
        for hour in (0, 1, 3, 4):
            recording(self.root, "20000103", hour).touch()
        recording(self.root, "20000102", 23).touch()
        local = datetime.fromisoformat("2000-01-02T21:30:00-08:00")
        report = inventory.recordings(self.root, now=local)
        self.assertEqual(report, inventory.recordings(self.root, now=NOW))
        previous, today = report["days"]
        self.assertFalse(previous["unfinished"])
        self.assertEqual(previous["missing_hours"], list(range(23)))
        self.assertTrue(today["unfinished"])
        self.assertEqual(today["missing_hours"], [2])
        self.assertEqual(today["hours"], 4)
        self.assertEqual(inventory.recordings(self.root, now=NOW.replace(tzinfo=None))["error"], "invalid_time")

    def test_last_hour_is_still_unfinished(self):
        for hour in range(24):
            recording(self.root, "20000103", hour).touch()
        row, = inventory.recordings(self.root, now=NOW.replace(hour=23))["days"]
        self.assertTrue(row["unfinished"])
        self.assertEqual(row["missing_hours"], [])

    def test_other_sources_cannot_fill_a_gap(self):
        day = self.root / "20000101"
        day.mkdir()
        for hour in range(24):
            if hour != 12:
                recording(day, day.name, hour).touch()
        (day / "other-20000101T12-1.hlrec.zst").touch()
        for directory in (self.root, day):
            row, = inventory.recordings(directory, now=NOW)["days"]
            self.assertEqual(row["missing_hours"], [12])
        renamed = self.root.rename(self.root.parent / "mixed")
        self.assertEqual(inventory.recordings(renamed, now=NOW)["error"], "multiple_sources")

    def test_ignore_foreign_entries_and_never_follow_links(self):
        day = self.root / "20000101"
        day.mkdir()
        for name in ("notes", "synth-feed-20000101T24-1.hlrec.zst", "synth-feed-20000101T03-x.hlrec.zst",
                     "synth-feed-20000102T03-1.hlrec.zst", "synth-feed-20000101T03-1.hlrec.zst.bak"):
            (day / name).touch()
        recording(self.root, "20000230", 0).touch()
        recording(day, "20000101", 4).mkdir()
        os.mkfifo(recording(day, "20000101", 5))
        other = self.root.parent / "other"
        other.mkdir()
        target = recording(other, "20000102", 6)
        target.write_bytes(b"SYNTH")
        recording(day, "20000101", 6).symlink_to(target)
        (self.root / "20000102").symlink_to(other)
        self.assertEqual(inventory.recordings(self.root, now=NOW)["days"], [])
        self.assertIn("No recordings", command(self.root).stdout)
        link = self.root.parent / "link"
        link.symlink_to(self.root)
        for path in (link, link / day.name):
            self.assertEqual(inventory.recordings(path, now=NOW)["error"], "recordings_unreadable")

    def test_inaccessible_directories_fail_without_paths_or_partial_results(self):
        (self.root / "20000102").mkdir()
        recording(self.root, "20000101", 2).touch()
        with patch("os.scandir", side_effect=[os.scandir(self.root), PermissionError(str(self.root))]):
            error = inventory.recordings(self.root, now=NOW)
        self.assertEqual(error["error"], "recordings_unreadable")
        self.assertEqual(set(error), {"error", "message"})
        missing = self.root / "unavailable"
        result = command(missing, "--json")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(json.loads(result.stdout), error)
        self.assertNotIn(str(self.root), result.stdout + result.stderr)
        self.assertEqual(command(missing).stderr.strip(), error["message"])

    def test_public_periods_include_both_ends_and_hidden_projections(self):
        registry = self.root.parent / "registry"
        registry.mkdir()
        shutil.copy(EXAMPLE / "registry.json", registry)
        shutil.copytree(EXAMPLE / "E0001", registry / "E0001")
        path = registry / "E0001" / "stages" / "validation" / "result.json"
        result = json.loads(path.read_bytes())
        result["period"] = {"first_day": "2000-01-01", "last_day": "2000-01-03"}
        result["evaluator"] = {"note": str(self.root)}
        path.write_text(json.dumps(result) + "\n")
        for day in ("20000101", "20000103", "20000104"):
            recording(self.root, day, 7).touch()

        output = command(self.root, "--registry", registry, "--json")
        self.assertEqual(output.returncode, 0, output.stderr)
        self.assertNotIn(str(self.root.parent), output.stdout)
        report = json.loads(output.stdout)
        self.assertEqual(set(report), {"coverage_from", "days"})
        self.assertIn("file names", report["coverage_from"])
        self.assertEqual([row["used_by"] for row in report["days"]], [
            [{"experiment": "E0001", "stage": "screen"}, {"experiment": "E0001", "stage": "validation"}],
            [{"experiment": "E0001", "stage": "validation"}],
            [{"experiment": "E0001", "stage": "validation"}, {"experiment": "E0001", "stage": "holdout"}],
            [],
        ])
        table = command(self.root, "--registry", registry)
        self.assertEqual(table.returncode, 0, table.stderr)
        self.assertIn("contents unchecked", table.stdout)
        self.assertIn("00-06, 08-23", table.stdout)
        self.assertIn("E0001 holdout", table.stdout)

        result[str(self.root)] = "untrusted"
        path.write_text(json.dumps(result) + "\n")
        failed = command(self.root, "--registry", registry, "--json")
        self.assertEqual(failed.returncode, 1)
        self.assertEqual(json.loads(failed.stdout)["error"], "invalid_registry")
        self.assertNotIn(str(self.root.parent), failed.stdout + failed.stderr)

    def test_two_years(self):
        for offset in range(731):
            day = (date(2000, 1, 1) + timedelta(days=offset)).strftime("%Y%m%d")
            folder = self.root / day
            folder.mkdir()
            for hour in range(24):
                recording(folder, day, hour).touch()
        start = time.perf_counter()
        response = command(self.root, "--json")
        elapsed = time.perf_counter() - start
        self.assertEqual(response.returncode, 0, response.stderr)
        days = json.loads(response.stdout)["days"]
        self.assertEqual(len(days), 731)
        self.assertTrue(all(row["files"] == row["hours"] == 24 and not row["missing_hours"] for row in days))
        print(f"Listed {len(days) * 24:,} files in {elapsed:.3f} s", file=sys.stderr)
        self.assertLess(elapsed, 1)


if __name__ == "__main__":
    unittest.main()
