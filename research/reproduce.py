"""Reproduce one recorded backtest and compare its exact summary (RFC 0014 D3)."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager, suppress
from dataclasses import dataclass
from datetime import datetime, timezone
import errno
import fcntl
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
import time
import uuid


SPEC = importlib.util.spec_from_file_location("experiments", Path(__file__).with_name("experiments.py"))
records = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(records)
CACHE = Path.home() / ".cache/aqueduct"
CACHE_LIMIT = 20_000_000_000
OUTPUT_LIMIT = 2 * 1024**3
TIME_LIMIT = 600
EXPORTS = {"market": "market", "analyze": "analysis"}


class Failure(Exception):
    """Only fixed error words and messages may cross the job boundary."""


def _reason(error):
    if isinstance(error, Failure):
        return dict(error=error.args[0], message=error.args[1])
    if isinstance(error, OSError):
        if error.errno in (errno.ENOSPC, errno.EDQUOT):
            return dict(error="disk", message="The disk is full.")
        return dict(error="io", message="Could not read or write the run files.")
    return dict(error="unexpected", message="An unexpected error occurred.")


@contextmanager
def _checking(code, message):
    try:
        yield
    except records._PrivateError:
        raise Failure("private", "Supply the matching private directory with owner-only permissions.") from None
    except (KeyError, ValueError, OSError, RecursionError) as error:
        if isinstance(error, OSError) and error.errno in (errno.ENOSPC, errno.EDQUOT):
            raise
        raise Failure(code, message) from None


def _check_settings(stored, registration, result, run, rules):
    try:
        summary = records._decode(stored)
    except (ValueError, RecursionError):
        return
    expected = dict(result["settings"], coin=run["coin"], order_latency_ms=run["order_latency_ms"],
                    strategy_name=registration["strategy_name"])
    if "jump_share" in expected:
        expected["jump_share"] = records._canonical(expected["jump_share"])
        expected["cancel_placement"] = "back"
    for key, value in expected.items():
        if key in summary and (type(summary[key]) is not type(value) or summary[key] != value):
            raise Failure("settings", f"The {key} setting does not match the stored summary.")
    if "files" in summary and summary["files"] != len(run["recordings"]):
        raise Failure("recording", "The recording count does not match the stored summary.")
    with _checking("rules", "The recorded rules do not match the stored summary."):
        history = records._rules(rules)[expected["network"], run["coin"]] if rules else []
        records._require(summary.get("rules", history) == history, "rules")


@dataclass
class _Record:
    hidden: bool
    registration: dict
    result: dict
    run: dict
    module: bytes
    rules: bytes | None
    stored: bytes

    def key(self, actual, exporter, missing):
        identity = [self.result["engine"]["sha256"], self.result["registration_sha256"],
                    self.result["rules_sha256"], self.result["settings"], self.run,
                    hashlib.sha256(self.stored).hexdigest(), hashlib.sha256(actual).hexdigest(),
                    exporter, sorted(missing)]
        return hashlib.sha256(json.dumps(identity, sort_keys=True).encode()).hexdigest()


def _read_run(root, experiment, stage, run_id, private):
    with _checking("registry", "The experiment record is missing or invalid."), \
            records._open(root, private=private, header_only=True) as registry:
        if not re.fullmatch(records.PATTERNS["ID"], experiment) or stage not in registry.stages:
            raise Failure("record", "The experiment or stage is unknown.")
        hidden = registry.stages[stage]
        if hidden and private is None:
            raise Failure("private", "This stage requires the owner's private directory.")
        result = registry.installed(experiment, stage)
        if not result:
            raise Failure("stage", "The stage has no recorded result.")
        if hidden:
            result = registry.evidence(experiment, stage, result)
        with _checking("settings", "The registration or run settings are invalid."):
            entry = registry.validate_publication(experiment, stage, result, new=False)
        registration = entry["registration"]
        run = next((row for row in result["runs"] if row["id"] == run_id), None)
        if not run:
            raise Failure("run", "The run was not found in this stage.")
        if run.get("exit_status") != 0:
            raise Failure("run", "The recorded run did not finish successfully.")
        with records._directory(registry.public.folder, experiment) as folder:
            with _checking("source", "The registered source is missing or changed."), \
                    records._file(folder, "source.tar") as source:
                if hashlib.file_digest(source, "sha256").hexdigest() != registration["source_sha256"]:
                    raise Failure("source", "The registered source has changed.")
            with _checking("module", "The strategy module is missing or changed."):
                module = records._read(folder, "strategy.wasm")
                records._require(hashlib.sha256(module).hexdigest() == registration["module_sha256"], "module")
        tree = registry.private if hidden else registry.public
        with records._stages(tree, experiment) as stages, records._directory(stages, stage) as folder:
            rules = None
            with _checking("rules", "The rules file is missing or changed."):
                if result["rules_sha256"] is not None:
                    rules = records._read(folder, "rules.json")
                    records._require(hashlib.sha256(rules).hexdigest() == result["rules_sha256"], "rules")
                elif records._exists(folder, "rules.json"):
                    raise Failure("rules", "The stage contains an unexpected rules file.")
            with _checking("summary", "The stored summary is missing or too large."), \
                    records._directory(folder, "runs") as runs, records._directory(runs, run_id) as child:
                stored = records._read(child, "summary.json")
        _check_settings(stored, registration, result, run, rules)
        return _Record(hidden, registration, result, run, module, rules, stored)


def _copy_digest(path, target, check):
    actual = hashlib.sha256()
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(descriptor, "rb") as source, target.open("wb") as copy:
        while block := source.read(1024 * 1024):
            check()
            actual.update(block)
            copy.write(block)
    return actual.hexdigest()


def _copy_verified(candidates, target, digest, kind, check, *, public_name=None):
    label = f"{kind} {public_name}" if public_name else kind
    with _checking(kind, f"The {label} could not be read."):
        found = False
        for path in candidates:
            try:
                mode = path.lstat().st_mode
            except FileNotFoundError:
                continue
            if not stat.S_ISREG(mode) or (kind == "engine" and not os.access(path, os.X_OK)):
                continue
            found = True
            if _copy_digest(path, target, check) == digest:
                return
        if found:
            raise Failure(kind, f"The {label} does not match the recorded SHA-256 digest.")
        raise Failure(kind, f"The required {label} is missing.")


def _prepare(record, work, engines, recordings, check):
    registration, run = record.registration, record.run
    engine = work / "hl-backtest"
    _copy_verified(engines.iterdir(), engine, record.result["engine"]["sha256"], "engine", check)
    engine.chmod(0o700)
    (work / "strategy.wasm").write_bytes(record.module)
    arguments = ["run", "--strategy-module", "../strategy.wasm", "--strategy", registration["strategy_name"]]
    for key, value in registration["parameters"][run["coin"]].items():
        arguments.extend(["--param." + key, value])
    arguments.extend(["--coin", run["coin"], "--order-latency-ms", str(run["order_latency_ms"])])
    for key, value in record.result["settings"].items():
        arguments.extend(["--" + key.replace("_", "-"), str(value)])
    if record.rules is not None:
        (work / "rules.json").write_bytes(record.rules)
        arguments.extend(["--rules-file", "../rules.json"])
    arguments.extend(["--session-out", "session.jsonl", "--account-out", "account.csv",
                      "--account-interval-ms", str(run.get("account_interval_ms", 1000))])
    with _checking("recording", "The recordings directory is missing or unreadable."):
        folders = [recordings] + sorted(path for path in recordings.iterdir()
                                        if stat.S_ISDIR(path.lstat().st_mode))
    names = []
    for item in run["recordings"]:
        name = item["name"]
        _copy_verified((folder / name for folder in folders), work / "out" / name,
                       item["sha256"], "recording", check, public_name=None if record.hidden else name)
        names.append(name)
    return arguments, names


def _differences(stored, actual, hidden):
    def fields(before, after, prefix):
        if isinstance(before, dict) and isinstance(after, dict) and prefix != "strategy":
            changed = []
            for key in sorted(before.keys() | after.keys()):
                name = f"{prefix}.{key}" if prefix else key
                if (hidden and key not in after) or not re.fullmatch(records.PATTERNS["Name"], key):
                    changed.append(prefix or "summary")
                elif key not in before or key not in after:
                    changed.append(name)
                else:
                    changed.extend(fields(before[key], after[key], name))
            return changed
        return [] if type(before) is type(after) and before == after else [prefix or "summary"]

    try:
        changed = fields(records._decode(stored), records._decode(actual), "")
    except (ValueError, RecursionError):
        return ["summary"]
    return sorted(set(changed)) or ["bytes"]


def _owner_directory(path):
    path.mkdir(mode=0o700, parents=True, exist_ok=True)
    info = path.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o077:
        raise Failure("cache", "The cache directory must be accessible only to its owner.")
    return path


def _size(folder):
    total = 0
    for directory, _, files in os.walk(folder):
        for name in files:
            with suppress(FileNotFoundError):
                total += (Path(directory) / name).lstat().st_size
    return total


@contextmanager
def open_entry(cache, run, *, private=False):
    """Pin one cache entry for the whole read. The directory mtime tracks access."""
    if not re.fullmatch(records.PATTERNS["Digest"], run):
        raise ValueError("invalid cache key")
    path = (Path(cache) / "private" if private else Path(cache)) / run
    with records._directory(None, path) as folder:
        fcntl.flock(folder, fcntl.LOCK_SH)
        if not os.path.samestat(os.fstat(folder), path.lstat()):
            raise FileNotFoundError("cache entry expired")
        os.utime(folder)
        yield path


def _trim(cache, limit):
    entries = []
    total = 0
    for parent in (cache, cache / "private"):
        if not parent.exists() or parent.is_symlink():
            continue
        for path in parent.iterdir():
            if re.fullmatch(records.PATTERNS["Digest"], path.name) and stat.S_ISDIR(path.lstat().st_mode):
                size = _size(path)
                total += size
                entries.append((path.stat().st_mtime_ns, path, size))
    for _, path, size in sorted(entries):
        if total <= limit:
            break
        with records._directory(None, path) as folder:
            try:
                fcntl.flock(folder, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                continue
            shutil.rmtree(path)
            total -= size
    return total


def trim_cache(cache=CACHE, limit=CACHE_LIMIT):
    """Trim public exports and private runs together. Return bytes still in use."""
    cache = _owner_directory(Path(cache))
    with records._directory(None, cache) as folder:
        fcntl.flock(folder, fcntl.LOCK_EX)
        return _trim(cache, limit)


def _cache_entry(cache, target, limit, output=None):
    """Reuse an existing entry or install the finished directory under the same lock."""
    with records._directory(None, cache) as folder:
        fcntl.flock(folder, fcntl.LOCK_EX)
        if target.is_dir() and not target.is_symlink():
            os.utime(target, follow_symlinks=False)
            return _trim(cache, limit) <= limit and target.exists()
        if output is None:
            return False
        remaining = limit - _size(output)
        if remaining < 0 or _trim(cache, remaining) > remaining:
            return False
        output.rename(target)
        return True


# The launcher can set limits and a Linux parent-death signal before exec
# without calling Python between fork and exec in the threaded server.
EXEC = """
import ctypes, os, resource, signal, sys
limit = int(sys.argv[1])
resource.setrlimit(resource.RLIMIT_FSIZE, (limit, limit))
resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
os.nice(10)
PR_SET_PDEATHSIG = 1
if ctypes.CDLL(None).prctl(PR_SET_PDEATHSIG, signal.SIGKILL, 0, 0, 0) or os.getppid() != int(sys.argv[2]):
    sys.exit(1)
os.execve("../hl-backtest", ["hl-backtest", *sys.argv[3:]], {})
"""


class _Job:
    def __init__(self, stop):
        self.stop = stop
        self.data = dict(job=uuid.uuid4().hex, state="queued", step="queued",
                         started_at=None, elapsed_ms=0, result=None)

    def snapshot(self):
        job = self.data.copy()
        if job["state"] == "running":
            job["elapsed_ms"] = int((time.monotonic() - self.start) * 1000)
        return job

    def check(self):
        if self.stop.is_set():
            raise Failure("stopped", "Reproduction stopped.")
        if time.monotonic() >= self.deadline:
            raise Failure("timeout", "Reproduction exceeded the time limit.")

    def engine(self, output, arguments, required):
        self.data["step"] = arguments[0]
        self.check()
        command = [sys.executable, "-I", "-B", "-c", EXEC, str(self.limit), str(os.getpid()), *arguments]
        log = output / ("engine.log" if arguments[0] == "run" else "export.log")
        stdout = output / "summary.json" if arguments[0] == "run" else Path(os.devnull)
        with log.open("ab") as errors, stdout.open("wb") as summary:
            child = subprocess.Popen(command, cwd=output, env={}, stdin=subprocess.DEVNULL, stdout=summary,
                                     stderr=errors, start_new_session=True, umask=0o077)
            try:
                while True:
                    status = child.poll()
                    self.check()
                    size = _size(output) - self.input_bytes
                    if size > self.limit or status == -signal.SIGXFSZ or (status and size >= self.limit):
                        raise Failure("output", "The engine exceeded the output size limit.")
                    if status is not None:
                        break
                    self.stop.wait(0.05)
            finally:
                with suppress(ProcessLookupError):
                    os.killpg(child.pid, signal.SIGKILL)
                child.wait()
        if status:
            with log.open("rb") as stream:
                stream.seek(max(0, log.stat().st_size - 4096))
                tail = stream.read()
            if b"No space left" in tail or b"os error 28" in tail:
                raise Failure("disk", "The disk is full.")
            if b"File too large" in tail or b"os error 27" in tail:
                raise Failure("output", "The engine exceeded the output size limit.")
            if arguments[0] == "market":
                raise Failure("engine", "The engine could not export the market recording.")
            if arguments[0] == "analyze":
                raise Failure("engine", "The engine could not analyze this session.")
            raise Failure("engine", "The engine failed during run.")
        if any(not (output / name).is_file() for name in required):
            raise Failure("engine", "The engine did not write all required files.")

    def export(self, output, command, arguments, files):
        directory = EXPORTS[command]
        required = [Path(directory) / name for name in files]
        try:
            self.engine(output, [command, "--out", directory, *arguments], required)
        except Exception as error:
            self.result["missing"][command] = _reason(error)
            for path in (output / directory, output / (directory + ".part")):
                if path.is_dir():
                    shutil.rmtree(path)
                else:
                    path.unlink(missing_ok=True)
        finally:
            (output / "export.log").unlink(missing_ok=True)

    def replay(self, registry, experiment, stage, run_id, *, engines, recordings, private=None,
               export_engine=None, cache=CACHE, time_limit=TIME_LIMIT, output_limit=OUTPUT_LIMIT,
               cache_limit=CACHE_LIMIT):
        self.deadline = self.start + time_limit
        self.limit = output_limit
        self.check()
        recordings, cache = Path(recordings), Path(cache).resolve()
        roots = [Path(path).resolve() for path in (registry, private) if path is not None]
        if any(cache.is_relative_to(root) or root.is_relative_to(cache) for root in roots):
            raise Failure("cache", "Keep the cache separate from the registry and private directory.")
        with _checking("registry", "The registry is missing or invalid."):
            if not records.read_registry(registry)["synthetic"]:
                for path in [*roots, recordings.resolve(), cache]:
                    if any((parent / ".git").exists() for parent in (path, *path.parents)):
                        raise Failure("directory", "Keep non-synthetic data outside Git working trees.")
        record = _read_run(registry, experiment, stage, run_id, private)
        _owner_directory(cache)
        parent = _owner_directory(cache / "private") if record.hidden else cache
        with tempfile.TemporaryDirectory(dir=parent, prefix=".reproduce-") as directory:
            work = Path(directory)
            output = work / "out"
            output.mkdir(mode=0o700)
            arguments, names = _prepare(record, work, Path(engines), recordings, self.check)
            self.input_bytes = _size(output)
            self.engine(output, [*arguments, "--", *names], ["session.jsonl", "account.csv"])
            self.data["step"] = "compare"
            with (output / "summary.json").open("rb") as stream:
                actual = stream.read(records.LIMITS["summary.json"] + 1)
            if not actual or len(actual) > records.LIMITS["summary.json"]:
                raise Failure("summary", "The engine summary is empty or too large.")
            equal = actual == record.stored
            self.verdict = "equal" if equal else "different"
            missing = {}
            self.result = dict(run=None, private=record.hidden, fields=[], missing=missing)
            exporter = record.result["engine"]["sha256"]
            if not equal:
                self.result["fields"] = _differences(record.stored, actual, record.hidden)
            elif export_engine is not None:
                try:
                    path = Path(export_engine).resolve()
                    if not path.is_file() or not os.access(path, os.X_OK):
                        raise Failure("engine", "The export engine is missing or not executable.")
                    exporter = _copy_digest(path, work / "hl-backtest", self.check)
                except Exception as error:
                    missing.update({command: _reason(error) for command in EXPORTS})
            key = record.key(actual, exporter, missing)
            if _cache_entry(cache, parent / key, cache_limit):
                self.result["run"] = key
                return
            if equal and not missing:
                market = ["--coin", record.run["coin"], "--network", record.result["settings"]["network"]]
                self.export(output, "market", [*market, "--", *names], ["index.json"])
                self.export(output, "analyze", ["--session", "session.jsonl"], ["fills.csv", "metrics.json"])
            elif not equal:
                (output / "stored-summary.json").write_bytes(record.stored)
                if _size(output) - self.input_bytes > self.limit:
                    raise Failure("output", "The run exceeds the output size limit.")
            for name in names:
                (output / name).unlink()
            available = [command for command in EXPORTS if equal and command not in missing]
            while True:
                key = record.key(actual, exporter, missing)
                if _cache_entry(cache, parent / key, cache_limit, output):
                    self.result["run"] = key
                    return
                if not available:
                    raise Failure("cache", "The cache has too little space for this run.")
                command = available.pop(0)
                shutil.rmtree(output / EXPORTS[command])
                missing[command] = dict(error="cache", message="The cache has too little space for this export.")

    def execute(self, *args, **options):
        self.start = time.monotonic()
        stamp = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        self.data.update(state="running", step="inputs", started_at=stamp)
        self.verdict = None
        try:
            self.replay(*args, **options)
        except Exception as error:
            if self.verdict is None:
                self.result = _reason(error)
            else:
                self.result["missing"]["cache"] = _reason(error)
        self.data.update(state=self.verdict or "failed", elapsed_ms=self.snapshot()["elapsed_ms"],
                         result=self.result)
        return self.snapshot()


def reproduce(registry, experiment, stage, run_id, *, stop=None, **options):
    """Supply engines and recordings. Optional export_engine runs market and analyze."""
    return _Job(stop or threading.Event()).execute(registry, experiment, stage, run_id, **options)


class JobQueue:
    """One worker per server. Pass private only for a stage the owner has opened."""

    def __init__(self, registry, **options):
        self.registry = registry
        self.options = options
        self.worker = ThreadPoolExecutor(max_workers=1)
        self.stop = threading.Event()
        self.lock = threading.Lock()
        self.jobs = {}
        self.latest = {}

    def submit(self, experiment, stage, run_id, *, private=None):
        key = (experiment, stage, run_id, private)
        with self.lock:
            if self.stop.is_set():
                raise RuntimeError("queue closed")
            job = self.latest.get(key)
            if job is None or job.data["state"] not in ("queued", "running"):
                job = _Job(self.stop)
                self.latest[key] = job
                self.jobs[job.data["job"]] = job
                self.worker.submit(job.execute, self.registry, experiment, stage, run_id,
                                   private=private, **self.options)
            return job.snapshot()

    def get(self, job):
        with self.lock:
            return self.jobs[job].snapshot()

    def close(self):
        with self.lock:
            self.stop.set()
        self.worker.shutdown()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("registry", type=Path)
    parser.add_argument("experiment")
    parser.add_argument("stage")
    parser.add_argument("run_id")
    parser.add_argument("--engines", required=True, type=Path)
    parser.add_argument("--recordings", required=True, type=Path)
    parser.add_argument("--export-engine", type=Path, metavar="PATH",
                        help="use this executable for market and analyze (defaults to the recorded engine)")
    parser.add_argument("--private", type=Path)
    parser.add_argument("--cache", type=Path, default=CACHE)
    parser.add_argument("--time-limit", type=int, default=TIME_LIMIT, metavar="SECONDS")
    parser.add_argument("--output-limit", type=int, default=OUTPUT_LIMIT, metavar="BYTES")
    parser.add_argument("--cache-limit", type=int, default=CACHE_LIMIT, metavar="BYTES")
    args = parser.parse_args()
    stop = threading.Event()
    for event in (signal.SIGINT, signal.SIGTERM):
        signal.signal(event, lambda *_: stop.set())
    job = reproduce(**vars(args), stop=stop)
    print(json.dumps(job))
    return int(job["state"] == "failed")


if __name__ == "__main__":
    sys.exit(main())
