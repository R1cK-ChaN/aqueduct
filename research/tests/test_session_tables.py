"""Exercise the session table CLI with writer fixtures and synthetic sessions."""

import csv
import json
import subprocess
import sys
import tempfile
import unittest
from collections import Counter
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "research" / "session_tables.py"
FIXTURES = ROOT / "crates" / "hl-backtest" / "tests"


def fixture(name):
    return [json.loads(line) for line in (FIXTURES / name).read_text().splitlines()]


def encode(row):
    return json.dumps(row, separators=(",", ":")) + "\n"


def cells(row, columns):
    values = []
    for key in columns:
        value = row.get(key)
        if value is None:
            value = ""
        elif isinstance(value, bool):
            value = json.dumps(value)
        values.append(value)
    return values


class SessionTablesTests(unittest.TestCase):
    def setUp(self):
        target = ROOT / "target"
        target.mkdir(exist_ok=True)
        work = tempfile.TemporaryDirectory(dir=target)
        self.addCleanup(work.cleanup)
        self.work = Path(work.name)
        self.output = self.work / "tables"

    def run_script(self, *args):
        return subprocess.run(
            [sys.executable, "-I", "-B", SCRIPT, *args], cwd=self.work,
            capture_output=True, text=True,
        )

    def export(self, source, output=None):
        result = self.run_script(source, "--out", output or self.output)
        self.assertEqual(result.returncode, 0, result.stderr)

    def table(self, name):
        with (self.output / name).open(encoding="utf-8", newline="") as handle:
            return list(csv.DictReader(handle))

    def metadata(self):
        return json.loads((self.output / "session.json").read_text())

    def test_backtest_fixture_preserves_all_action_and_report_variants(self):
        name = "expected-session.jsonl"
        rows = fixture(name)
        self.export(FIXTURES / name)
        metadata = self.metadata()
        self.assertEqual(metadata["start"], rows[0])
        self.assertEqual(metadata["end"], rows[-1])
        self.assertEqual(Counter(metadata["counts"]["kind"]), Counter(r["kind"] for r in rows))
        for kind in ("action", "report"):
            expected = [r for r in rows if r["kind"] == kind]
            counts = metadata["counts"]["variant"][kind]
            self.assertEqual(Counter(counts), Counter(r["variant"] for r in expected))
            actual = self.table(f"{kind}s.csv")
            all_fields = set().union(*(r.keys() for r in expected))
            self.assertEqual(set(actual[0]), all_fields)
            columns = list(actual[0])
            self.assertEqual([list(r.values()) for r in actual], [cells(r, columns) for r in expected])

    def test_checkpoint_fixture_preserves_physical_order_and_payloads(self):
        name = "checkpoint-session.jsonl"
        self.export(FIXTURES / name)
        expected = [r for r in fixture(name) if r["kind"] in ("gap", "checkpoint")]
        actual = self.table("other.csv")
        self.assertEqual(len(actual), len(expected))
        for row, source in zip(actual, expected):
            time_field = "cutoff_ns" if source["kind"] == "checkpoint" else "ts_local_ns"
            self.assertEqual((row["kind"], row["seq"], row["ts_local_ns"]),
                             (source["kind"], source.get("seq", ""), source[time_field]))
            fields = {k: v for k, v in source.items() if k not in ("kind", "seq", time_field)}
            self.assertEqual(json.loads(row["fields"]), fields)
            self.assertEqual(row["fields"], json.dumps(json.loads(row["fields"]), separators=(",", ":")))

    def test_invalid_rows_report_the_line_and_leave_no_directory(self):
        start, place, *_ = fixture("expected-session.jsonl")
        prefix = encode(start) + encode(place)
        second = {**place, "seq": "1"}
        bad_inputs = [
            (encode(place), 1),
            (encode({**start, "schema_version": 3}), 1),
            (prefix + "{", 3),
            (prefix + encode({**second, "kind": "price"}), 3),
            (prefix + encode({**second, "variant": "replace"}), 3),
            (prefix + encode({k: v for k, v in second.items() if k != "qty"}), 3),
            (prefix + encode({**second, "seq": "3"}), 3),
        ]
        path = self.work / "input.jsonl.part"
        for data, line in bad_inputs:
            with self.subTest(last_row=data.splitlines()[-1]):
                path.write_text(data, encoding="utf-8")
                result = self.run_script(path, "--out", self.output)
                self.assertNotEqual(result.returncode, 0)
                self.assertRegex(result.stderr, rf"\bline {line}\b")
                self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
