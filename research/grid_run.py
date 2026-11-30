"""Run a grid of backtests and collect their summaries in enumeration order.

The JSON grid requires binary, recordings, fixed and axes. Give executable,
recording and optional rules_file paths relative to the grid file or absolute.
List recordings in argument order. Use literal flag names and string values.
The last axis varies fastest. An empty axes list runs the fixed settings once.
Use rules_file for --rules-file and --keep-sessions for --session-out.
The runner also reserves --check-session.

For the bundled recording, run from the repository root:

  cargo build --release --offline -p hl-backtest
  zstd -q -c crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec > target/pons.zst

Save this grid as target/grid.json:

  {
    "binary": "release/hl-backtest",
    "recordings": ["pons.zst"],
    "fixed": {"--coin": "PONS", "--half-spread": "0.0010", "--qty": "250.00",
              "--maker-fee-bps": "0"},
    "axes": [{"flag": "--order-latency-ms", "values": ["0", "5"]},
             {"flag": "--report-latency-ms", "values": ["0", "2", "4"]}]
  }

  python3 -I -B research/grid_run.py target/grid.json --out target/grid-results --jobs 6

grid.json stores the original grid object in grid. grid_sha256, binary_sha256,
recordings_sha256 (in argument order) and rules_file_sha256 identify the input
bytes. build_identity contains commit and dirty from a reported session start.
An absent rules file or build identity is null.

runs/<index>/ holds argv.json (the argument array), stdout, stderr, result.json
and, with --keep-sessions, session.jsonl for a successful backtest. runs.jsonl
lists the zero-based index, flags, exit_status, stdout_sha256 and summary object
for each run. Failed runs have a null summary. The grid exits 0 on success, 1
for a failed run and 2 for invalid input or usage.
"""

import argparse
import asyncio
import hashlib
import itertools
import json
import math
import os
import sys
from dataclasses import dataclass
from pathlib import Path


RESERVED = {"--session-out", "--rules-file", "--check-session"}


def object_fields(pairs):
    fields = {}
    for key, value in pairs:
        if key in fields:
            raise ValueError(f"duplicate key {key!r}")
        fields[key] = value
    return fields


def check_keys(obj, required, optional=()):
    if not isinstance(obj, dict):
        raise ValueError("expected a JSON object")
    unknown = obj.keys() - required - set(optional)
    missing = required - obj.keys()
    if unknown:
        raise ValueError(f"unknown key {min(unknown)!r}")
    if missing:
        raise ValueError(f"missing key {min(missing)!r}")


def argument(value, label):
    if not isinstance(value, str) or "\x00" in value:
        raise ValueError(f"{label} must be a string without NUL")
    value.encode("utf-8")
    return value


def check_flag(flag):
    argument(flag, "flag")
    if not flag.startswith("-") or flag in ("-", "--"):
        raise ValueError(f"expected a flag name, got {flag!r}")
    if flag in RESERVED:
        raise ValueError(f"the grid runner sets {flag}")


def file_hash(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def input_file(base, name, label):
    path = base / argument(name, label)
    if not path.is_file():
        raise ValueError(f"{label} is not a file: {name!r}")
    return path


@dataclass
class Grid:
    manifest: dict
    binary: Path
    recordings: list
    rules_file: Path | None

    def runs(self):
        settings = self.manifest["grid"]
        axes = settings["axes"]
        names = [axis["flag"] for axis in axes]
        combinations = itertools.product(*(axis["values"] for axis in axes))
        for index, values in enumerate(combinations):
            yield index, {**settings["fixed"], **dict(zip(names, values))}

    def argv(self, flags, keep_sessions):
        argv = [str(self.binary), "run"]
        for flag, value in flags.items():
            argv.extend((flag, value))
        if self.rules_file is not None:
            argv.extend(("--rules-file", str(self.rules_file)))
        if keep_sessions:
            argv.extend(("--session-out", "session.jsonl"))
        argv.extend(str(path) for path in self.recordings)
        return argv


def read_grid(path):
    raw = path.read_bytes()
    grid = json.loads(raw.decode("utf-8"), object_pairs_hook=object_fields)
    check_keys(grid, {"binary", "recordings", "fixed", "axes"}, {"rules_file"})
    if not isinstance(grid["fixed"], dict) or not isinstance(grid["axes"], list):
        raise ValueError("fixed must be an object and axes must be a list")
    for flag, value in grid["fixed"].items():
        check_flag(flag)
        argument(value, flag)
    flags = set(grid["fixed"])
    for axis in grid["axes"]:
        check_keys(axis, {"flag", "values"})
        flag = axis["flag"]
        check_flag(flag)
        if flag in flags:
            raise ValueError(f"repeated flag {flag!r} in grid")
        flags.add(flag)
        values = axis["values"]
        if not isinstance(values, list) or not values:
            raise ValueError(f"axis {flag} needs a nonempty values list")
        for value in values:
            argument(value, flag)
        if len(values) != len(set(values)):
            raise ValueError(f"duplicate values for axis {flag}")

    base = path.absolute().parent
    binary = input_file(base, grid["binary"], "binary")
    if not os.access(binary, os.X_OK):
        raise ValueError(f"binary is not executable: {binary}")
    if not isinstance(grid["recordings"], list) or not grid["recordings"]:
        raise ValueError("recordings must be a nonempty list")
    recordings = [input_file(base, name, "recording") for name in grid["recordings"]]
    rules = input_file(base, grid["rules_file"], "rules_file") if "rules_file" in grid else None
    manifest = {
        "grid": grid,
        "grid_sha256": hashlib.sha256(raw).hexdigest(),
        "binary_sha256": file_hash(binary),
        "recordings_sha256": [file_hash(path) for path in recordings],
        "rules_file_sha256": file_hash(rules) if rules is not None else None,
        "build_identity": None,
    }
    return Grid(manifest, binary, recordings, rules)


def write_json(path, value):
    part = path.with_suffix(path.suffix + ".part")
    part.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")
    part.replace(path)


async def run_one(directory, argv):
    directory.mkdir(parents=True)
    write_json(directory / "argv.json", argv)
    with (directory / "stdout").open("wb") as stdout, (directory / "stderr").open("wb") as stderr:
        child = await asyncio.create_subprocess_exec(*argv, cwd=directory, stdout=stdout, stderr=stderr)
        try:
            status = await child.wait()
        except asyncio.CancelledError:
            if child.returncode is None:
                child.kill()
            await child.wait()
            raise
    write_json(directory / "result.json", {"exit_status": status})


def invalid_number(token):
    raise ValueError(f"invalid JSON number {token}")


def summary_json(raw):
    # JSON permits physical line breaks only outside strings. Keep the validated
    # tokens so even a fractional number from another build never enters a float.
    text = raw.decode("utf-8")
    obj = json.loads(text, parse_float=str, parse_int=str, parse_constant=invalid_number)
    if not isinstance(obj, dict):
        raise ValueError("expected a JSON summary object")
    return text.strip(" \t\r\n").replace("\r", " ").replace("\n", " ")


def session_build(path):
    with path.open("rb") as session:
        try:
            start = json.loads(session.readline())
        except ValueError:
            return None
    if (isinstance(start, dict) and start.get("kind") == "start"
            and isinstance(start.get("commit"), str) and isinstance(start.get("dirty"), bool)):
        return {"commit": start["commit"], "dirty": start["dirty"]}
    return None


def collect(grid, out, keep_sessions):
    failed = False
    part = out / "runs.jsonl.part"
    with part.open("w", encoding="utf-8", newline="\n") as rows:
        for index, flags in grid.runs():
            directory = out / "runs" / str(index)
            status = json.loads((directory / "result.json").read_bytes())["exit_status"]
            raw = (directory / "stdout").read_bytes()
            summary = "null"
            if status == 0:
                try:
                    summary = summary_json(raw)
                except ValueError as error:
                    raise RuntimeError(f"run {index} stdout: {error}") from error
                if keep_sessions and grid.manifest["build_identity"] is None:
                    grid.manifest["build_identity"] = session_build(directory / "session.jsonl")
            else:
                failed = True
            fields = {"index": index, "flags": flags, "exit_status": status,
                      "stdout_sha256": hashlib.sha256(raw).hexdigest()}
            prefix = json.dumps(fields, separators=(",", ":"))
            rows.write(prefix[:-1] + ',"summary":' + summary + "}\n")
    write_json(out / "grid.json", grid.manifest)
    part.replace(out / "runs.jsonl")
    return int(failed)


async def execute(grid, out, jobs, keep_sessions):
    runs = grid.runs()

    async def worker():
        for index, flags in runs:
            await run_one(out / "runs" / str(index), grid.argv(flags, keep_sessions))

    count = math.prod(len(axis["values"]) for axis in grid.manifest["grid"]["axes"])
    await asyncio.gather(*(worker() for _ in range(min(jobs, count))))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("grid", type=Path, help="JSON grid file")
    parser.add_argument("--out", type=Path, required=True, help="output directory")
    parser.add_argument("--jobs", type=int, default=1, help="maximum concurrent backtests (default 1)")
    parser.add_argument("--keep-sessions", action="store_true", help="save each backtest session")
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    try:
        grid = read_grid(args.grid)
        args.out.mkdir(parents=True)
    except (OSError, ValueError) as error:
        parser.exit(2, f"grid_run: {error}\n")
    try:
        write_json(args.out / "grid.json", grid.manifest)
        asyncio.run(execute(grid, args.out, args.jobs, args.keep_sessions), debug=False)
        return collect(grid, args.out, args.keep_sessions)
    except (OSError, RuntimeError) as error:
        parser.exit(1, f"grid_run: {error}\n")


if __name__ == "__main__":
    sys.exit(main())
