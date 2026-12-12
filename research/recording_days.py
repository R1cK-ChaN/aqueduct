"""List UTC recording days, missing hours and public experiment stages."""

import argparse
from bisect import bisect_left, bisect_right
from contextlib import ExitStack, contextmanager
from datetime import UTC, date, datetime, timedelta
import importlib.util
import json
import os
from pathlib import Path
import re
import stat
import sys


RESEARCH = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("experiments", RESEARCH / "experiments.py")
records = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(records)
RECORDING = re.compile(
    r"([a-z0-9_-]+)-([0-9]{8})T([01][0-9]|2[0-3])-[0-9]+"
    r"(?:\.truncated\.hlrec\.zst|\.hlrec\.zst(?:\.part)?)"
)


def _day(name):
    if re.fullmatch(r"[0-9]{8}", name):
        try:
            return date.fromisoformat(name)
        except ValueError:
            pass
    return None


@contextmanager
def _directory(path, parent=None):
    with ExitStack() as stack:
        parts = Path(path).parts
        for index, part in enumerate(parts, 1):
            mode = os.O_RDONLY if index == len(parts) else os.O_PATH
            parent = os.open(part, mode | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)
            stack.callback(os.close, parent)
        yield parent


def _scan(folder, sources, expected_day, today):
    with os.scandir(folder) as entries:
        for entry in entries:
            if expected_day is None and entry.is_dir(follow_symlinks=False):
                day = _day(entry.name)
                if day:
                    with _directory(entry.name, folder) as child:
                        _scan(child, sources, day, today)
                continue
            match = RECORDING.fullmatch(entry.name)
            if not match:
                continue
            source, compact, hour = match.groups()
            day = _day(compact)
            if not day or (expected_day and expected_day != day):
                continue
            partial = entry.name.endswith(".part")
            if partial and day != today:
                continue
            info = entry.stat(follow_symlinks=False)
            if not stat.S_ISREG(info.st_mode):
                continue
            rows = sources.setdefault(source, {})
            if day not in rows:
                rows[day] = {"files": 0, "bytes": 0, "hours": set()}
            if partial:
                continue
            row = rows[day]
            row["files"] += 1
            row["bytes"] += info.st_size
            row["hours"].add(int(hour))


def _daily_rows(recorded, now):
    if not recorded:
        return []
    first, last = min(recorded), max(recorded)
    days = []
    for offset in range((last - first).days + 1):
        day = first + timedelta(days=offset)
        row = recorded.get(day, {})
        hours = row.get("hours", ())
        unfinished = day == now.date()
        elapsed = now.hour if unfinished else 24
        days.append({
            "day": day.isoformat(), "files": row.get("files", 0), "bytes": row.get("bytes", 0),
            "hours": len(hours), "missing_hours": [hour for hour in range(elapsed) if hour not in hours],
            "unfinished": unfinished, "used_by": [],
        })
    return days


def _add_usage(days, registry):
    dates = [row["day"] for row in days]
    for entry in records.lineage(registry)["experiments"]:
        for stage, result in entry["stages"].items():
            period = result["period"]
            start = bisect_left(dates, period["first_day"])
            stop = bisect_right(dates, period["last_day"])
            for row in days[start:stop]:
                row["used_by"].append({"experiment": entry["id"], "stage": stage})


def recordings(directory, *, now, registry=None):
    """Build recordings.json from file metadata and optional public periods."""
    if now.utcoffset() is None:
        return {"error": "invalid_time", "message": "Supply a time with a UTC offset."}
    now = now.astimezone(UTC)
    sources = {}
    try:
        path = Path(directory).absolute()
        expected_day = _day(path.name)
        with _directory(path) as folder:
            _scan(folder, sources, expected_day, now.date())
    except (OSError, ValueError):
        return {"error": "recordings_unreadable",
                "message": "Cannot list recordings. Check the directory and its permissions."}
    source = path.parent.name if expected_day else path.name
    if len(sources) > 1 and source not in sources:
        return {"error": "multiple_sources", "message": "Select recordings from a single source."}
    rows = sources[source] if source in sources else next(iter(sources.values()), {})
    days = _daily_rows(rows, now)
    if registry is not None:
        try:
            _add_usage(days, registry)
        except (OSError, ValueError):
            return {"error": "invalid_registry",
                    "message": "Cannot read public periods. Check the experiment registry."}
    return {"days": days, "coverage_from": "file names only (contents unchecked)"}


def _ranges(hours):
    spans = []
    for hour in hours:
        if spans and spans[-1][1] + 1 == hour:
            spans[-1][1] = hour
        else:
            spans.append([hour, hour])
    return ", ".join(f"{start:02}" if start == end else f"{start:02}-{end:02}" for start, end in spans)


def _table(report):
    print(f"Coverage comes from {report['coverage_from']}.")
    if not report["days"]:
        print("No recordings found. Check the source directory and file names.")
        return
    gaps = [_ranges(item["missing_hours"]) for item in report["days"]]
    width = max(len("Missing hours"), max(map(len, gaps)))
    row = "{:<10}  {:<10}  {:>5}  {:>14}  {:>5}  {:<{width}}  {}"
    print(row.format("Day (UTC)", "State", "Files", "Bytes", "Hours", "Missing hours", "Used by", width=width))
    for item, missing in zip(report["days"], gaps):
        used = ", ".join(f"{use['experiment']} {use['stage']}" for use in item["used_by"])
        if item["unfinished"]:
            state = "unfinished"
        elif not item["files"]:
            state = "missing"
        else:
            state = "gaps" if missing else "complete"
        print(row.format(item["day"], state, item["files"], item["bytes"], item["hours"],
                         missing or "-", used or "-", width=width))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", metavar="DIR", help="source directory or UTC day directory")
    parser.add_argument("--registry", metavar="DIR", help="include stages from public periods")
    parser.add_argument("--json", action="store_true", help="print recordings.json")
    args = parser.parse_args()
    report = recordings(args.directory, now=datetime.now(UTC), registry=args.registry)
    if args.json:
        print(json.dumps(report, separators=(",", ":")))
    elif "error" in report:
        print(report["message"], file=sys.stderr)
    else:
        _table(report)
    return int("error" in report)


if __name__ == "__main__":
    sys.exit(main())
