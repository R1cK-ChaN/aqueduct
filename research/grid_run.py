"""Run a grid of backtests and collect their summaries in enumeration order.

The JSON grid requires binary, recordings, fixed and axes. Paths for binary,
recordings, rules_file and --strategy-module are absolute or relative to the
grid file. Set --strategy-module in fixed or vary it on an axis.
List recordings in argument order. Use literal flag names and string values.
The last axis varies fastest. An empty axes list runs the fixed settings once.
Use rules_file for --rules-file and --keep-sessions for --session-out.
The runner also reserves --check-session, --account-out and --account-interval-ms.

Build the executable and compress the bundled recording from the repository root.

  cargo build --release --offline -p hl-backtest
  zstd -q -c crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec > target/pons.zst

Save the example grid as target/grid.json and run the command below it.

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
An absent rules file or build identity is null. For module grids, modules_sha256
maps each path as written to the SHA-256 of the module file. Use a new output
directory if a module changed or an older module grid lacks these hashes.

runs/<index>/ holds argv.json (the argument array), stdout, stderr, result.json
and, with --keep-sessions, session.jsonl for a successful backtest. The session
argument is relative to the run's working directory. Run again with --resume
and the same grid to reuse completed runs, including failures. A child stopped
by a signal is retried. result.json is written last and binds the exit status
and saved files to the input hashes.

runs.jsonl lists the zero-based index, flags as written, exit_status,
stdout_sha256 and summary object for each run. Failed runs have a null summary.
The grid exits 0 on success, 1 for a failed run and 2 for invalid input or usage.
"""

import argparse
import asyncio
import fcntl
import hashlib
import itertools
import json
import math
import os
import shutil
import signal
import sys
from contextlib import contextmanager, suppress
from dataclasses import dataclass
from pathlib import Path


RESERVED = {"--session-out", "--account-out", "--account-interval-ms",
            "--rules-file", "--check-session"}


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
    recordings: list[Path]
    rules_file: Path | None
    modules: dict[str, Path]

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
            if flag == "--strategy-module":
                value = str(self.modules[value])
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
    values_by_flag = {}
    for flag, value in grid["fixed"].items():
        check_flag(flag)
        values_by_flag[flag] = [argument(value, flag)]
    for axis in grid["axes"]:
        check_keys(axis, {"flag", "values"})
        flag = axis["flag"]
        check_flag(flag)
        if flag in values_by_flag:
            raise ValueError(f"repeated flag {flag!r} in grid")
        values = axis["values"]
        if not isinstance(values, list) or not values:
            raise ValueError(f"axis {flag} needs a nonempty values list")
        for value in values:
            argument(value, flag)
        if len(values) != len(set(values)):
            raise ValueError(f"duplicate values for axis {flag}")
        values_by_flag[flag] = values

    base = path.absolute().parent
    binary = input_file(base, grid["binary"], "binary")
    if not os.access(binary, os.X_OK):
        raise ValueError(f"binary is not executable: {binary}")
    if not isinstance(grid["recordings"], list) or not grid["recordings"]:
        raise ValueError("recordings must be a nonempty list")
    recordings = [input_file(base, name, "recording") for name in grid["recordings"]]
    rules = input_file(base, grid["rules_file"], "rules_file") if "rules_file" in grid else None
    modules = {name: input_file(base, name, "--strategy-module")
               for name in values_by_flag.get("--strategy-module", [])}
    manifest = {
        "grid": grid,
        "grid_sha256": hashlib.sha256(raw).hexdigest(),
        "binary_sha256": file_hash(binary),
        "recordings_sha256": [file_hash(path) for path in recordings],
        "rules_file_sha256": file_hash(rules) if rules is not None else None,
    }
    if modules:
        manifest["modules_sha256"] = {name: file_hash(path) for name, path in modules.items()}
    manifest["build_identity"] = None
    return Grid(manifest, binary, recordings, rules, modules)


def write_json(path, value):
    part = path.with_suffix(path.suffix + ".part")
    part.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")
    part.replace(path)


@contextmanager
def output_directory(path, resume):
    path.mkdir(parents=True, exist_ok=resume)
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise ValueError(f"grid output is in use: {path}") from error
        yield
    finally:
        os.close(fd)


def prepare_output(out, grid):
    path = out / "grid.json"
    manifest = grid.manifest
    if not path.exists():
        if any(entry.name != "grid.json.part" for entry in out.iterdir()):
            raise ValueError(f"cannot resume without {path}")
        write_json(path, manifest)
        return

    saved = json.loads(path.read_bytes())
    if not isinstance(saved, dict):
        raise ValueError(f"invalid grid manifest: {path}")
    if saved.get("grid_sha256") != manifest["grid_sha256"] or saved.get("grid") != manifest["grid"]:
        raise ValueError("grid file changed since the previous run")
    if saved.get("binary_sha256") != manifest["binary_sha256"]:
        raise ValueError(f"binary changed: {grid.binary}")
    if saved.get("rules_file_sha256") != manifest["rules_file_sha256"]:
        raise ValueError(f"rules file changed: {grid.rules_file}")
    if grid.modules:
        previous = saved.get("modules_sha256")
        if not isinstance(previous, dict) or previous.keys() != grid.modules.keys():
            raise ValueError(f"missing module hashes in {path}. Use a new output directory")
        for name, module in grid.modules.items():
            if previous[name] != manifest["modules_sha256"][name]:
                raise ValueError(f"strategy module changed: {module}")
    previous = saved.get("recordings_sha256")
    if not isinstance(previous, list) or len(previous) != len(grid.recordings):
        raise ValueError(f"invalid recording hashes in {path}")
    for recording, old, current in zip(grid.recordings, previous, manifest["recordings_sha256"]):
        if old != current:
            raise ValueError(f"recording changed: {recording}")


def checkpoint(directory, status, inputs_hash, keep_sessions):
    names = ["argv.json", "stdout", "stderr"]
    if keep_sessions and status == 0:
        names.append("session.jsonl")
    return {
        "inputs_sha256": inputs_hash,
        "exit_status": status,
        "files": {name: file_hash(directory / name) for name in names},
    }


def complete(directory, argv, inputs_hash, keep_sessions):
    try:
        saved = json.loads((directory / "result.json").read_bytes())
        if not isinstance(saved, dict) or type(saved.get("exit_status")) is not int:
            return False
        if saved["exit_status"] < 0 or saved.get("inputs_sha256") != inputs_hash:
            return False
        if json.loads((directory / "argv.json").read_bytes()) != argv:
            return False
        return saved == checkpoint(directory, saved["exit_status"], inputs_hash, keep_sessions)
    except (FileNotFoundError, ValueError):
        return False


async def run_one(directory, argv, inputs_hash, keep_sessions):
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "result.json").unlink(missing_ok=True)
    # Keep an interrupted child's open files separate from the next attempt.
    work = directory / ".work"
    if work.exists():
        shutil.rmtree(work)
    work.mkdir()
    write_json(directory / "argv.json", argv)
    with (work / "stdout").open("wb") as stdout, (work / "stderr").open("wb") as stderr:
        child = await asyncio.create_subprocess_exec(*argv, cwd=work, stdout=stdout, stderr=stderr)
        try:
            status = await child.wait()
        except asyncio.CancelledError:
            with suppress(ProcessLookupError):
                child.kill()
            await child.wait()
            raise
    for name in ("stdout", "stderr", "session.jsonl", "session.jsonl.part"):
        if (work / name).exists():
            (work / name).replace(directory / name)
        else:
            (directory / name).unlink(missing_ok=True)
    shutil.rmtree(work)
    if status == 0:
        try:
            summary_json((directory / "stdout").read_bytes())
        except ValueError as error:
            raise RuntimeError(f"run {directory.name} stdout: {error}") from error
    write_json(directory / "result.json", checkpoint(directory, status, inputs_hash, keep_sessions))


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
            result = json.loads((directory / "result.json").read_bytes())
            status = result["exit_status"]
            summary = "null"
            if status == 0:
                summary = summary_json((directory / "stdout").read_bytes())
                if keep_sessions and grid.manifest["build_identity"] is None:
                    grid.manifest["build_identity"] = session_build(directory / "session.jsonl")
            else:
                failed = True
            fields = {"index": index, "flags": flags, "exit_status": status,
                      "stdout_sha256": result["files"]["stdout"]}
            prefix = json.dumps(fields, separators=(",", ":"))
            rows.write(prefix[:-1] + ',"summary":' + summary + "}\n")
    write_json(out / "grid.json", grid.manifest)
    part.replace(out / "runs.jsonl")
    return int(failed)


async def execute(grid, out, jobs, keep_sessions, resume):
    runs = grid.runs()
    inputs_hash = hashlib.sha256(json.dumps(grid.manifest, sort_keys=True).encode()).hexdigest()

    async def worker():
        for index, flags in runs:
            directory = out / "runs" / str(index)
            argv = grid.argv(flags, keep_sessions)
            if resume and complete(directory, argv, inputs_hash, keep_sessions):
                continue
            await run_one(directory, argv, inputs_hash, keep_sessions)

    count = math.prod(len(axis["values"]) for axis in grid.manifest["grid"]["axes"])
    loop = asyncio.get_running_loop()
    loop.add_signal_handler(signal.SIGTERM, asyncio.current_task().cancel)
    try:
        await asyncio.gather(*(worker() for _ in range(min(jobs, count))))
    finally:
        loop.remove_signal_handler(signal.SIGTERM)


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("grid", type=Path, help="JSON grid file")
    parser.add_argument("--out", type=Path, required=True, help="new output directory unless resuming")
    parser.add_argument("--jobs", type=int, default=1, help="maximum concurrent backtests (default 1)")
    parser.add_argument("--resume", action="store_true", help="reuse complete runs with matching inputs")
    parser.add_argument("--keep-sessions", action="store_true", help="save each backtest session")
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    try:
        grid = read_grid(args.grid)
        with output_directory(args.out, args.resume):
            prepare_output(args.out, grid)
            (args.out / "runs.jsonl").unlink(missing_ok=True)
            try:
                work = execute(grid, args.out, args.jobs, args.keep_sessions, args.resume)
                asyncio.run(work, debug=False)
                return collect(grid, args.out, args.keep_sessions)
            except (OSError, RuntimeError) as error:
                parser.exit(1, f"grid_run: {error}\n")
    except (OSError, ValueError) as error:
        parser.exit(2, f"grid_run: {error}\n")
    except KeyboardInterrupt:
        parser.exit(130, "grid_run: interrupted\n")
    except asyncio.CancelledError:
        parser.exit(128 + signal.SIGTERM, "grid_run: terminated\n")


if __name__ == "__main__":
    sys.exit(main())
