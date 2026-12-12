"""Record and reproduce a run through the isolated command and the job queue."""

import errno
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "research/reproduce.py"
FIXTURE, = (ROOT / "crates/hl-codec/tests/fixtures").glob("*.hlrec")
sys.path[:0] = [str(SCRIPT.parent), str(SCRIPT.parent / "tests")]
import test_experiments as example
import reproduce
import session_tables

records = example.records
RUN = ("E0001", "screen", "r1")


def template(directory):
    if supplied := os.environ.get("AQUEDUCT_REPLAY_FIXTURES"):
        inputs = Path(supplied).resolve()
        return inputs / "engine/hl-backtest", inputs / "touch_quote.wasm", inputs / "sample.hlrec.zst"
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    engine = next((path for path in (target / "debug/hl-backtest", target / "release/hl-backtest")
                   if path.is_file()), None)
    if not engine or b"usage: hl-backtest analyze" not in subprocess.run(
            [engine, "analyze"], capture_output=True).stderr:
        raise unittest.SkipTest("build hl-backtest with run, market and analyze to replay the fixture")
    (directory / "aqueduct").symlink_to(ROOT, target_is_directory=True)
    project = directory / "strategy"
    shutil.copytree(ROOT / "templates/strategy", project)
    subprocess.run(["cargo", "build", "--locked", "--release", "--target", "wasm32-unknown-unknown",
                    "--target-dir", project / "target"], cwd=project, check=True)
    recording = directory / "sample.hlrec.zst"
    subprocess.run(["zstd", "-q", FIXTURE, "-o", recording], check=True)
    return engine, project / "target/wasm32-unknown-unknown/release/touch_quote.wasm", recording


def synthetic_market():
    """Keep the fixture intact and supply SYNTH quotes and trades separately."""
    header = struct.Struct("<IBqQ")
    raw = FIXTURE.read_bytes()
    size, _, wall, mono = header.unpack_from(raw)
    data = raw[:header.size + size]
    connected = b'{"event":"connected"}'
    data += header.pack(len(connected), 1, wall + 61_000_000_000, mono + 61_000_000_000) + connected
    levels = [{"px": str(price), "sz": "3", "n": 1} for price in (99, 101)]
    for seconds in range(61, 65):
        offset = seconds * 1_000_000_000
        stamp = {"coin": "SYNTH", "time": (wall + offset) // 1_000_000}
        if seconds == 63:
            trade = dict(stamp, side="A", px="98", sz="1", tid=1, hash="0x" + "1" * 64,
                         users=["0x" + digit * 40 for digit in ("1", "2")])
            frame = json.dumps({"channel": "trades", "data": [trade]}).encode()
        else:
            frame = json.dumps({"channel": "bbo", "data": dict(stamp, bbo=levels)}).encode()
        data += header.pack(len(frame), 2, wall + offset, mono + offset) + frame
    # A single raw Zstandard block needs no compressor.
    return (b"\x28\xb5\x2f\xfd\xa0" + struct.pack("<I", len(data))
            + (8 * len(data) + 1).to_bytes(3, "little") + data)


class RegistryTest(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.work = Path(work.name)
        self.registry = self.work / "registry"
        self.private = self.work / "private"
        self.cache = self.work / "cache"
        self.engines = self.work / "engines"
        self.recordings = self.work / "recordings"
        self.engines.mkdir()
        self.recordings.mkdir()
        self.options = dict(engines=self.engines, recordings=self.recordings, cache=self.cache)
        self.command = [sys.executable, "-I", "-B", SCRIPT, self.registry, *RUN,
                        "--engines", self.engines, "--recordings", self.recordings, "--cache", self.cache]
        records.create_registry(self.registry, example.DEFINITION, private=self.private)

    def publish(self, engine, recordings, summary, *, log=example.LOG, rules=None, stage="screen", start=None):
        result = json.loads(example.examples("Result")[0])
        registration = self.registry / RUN[0] / "registration.json"
        result["registration_sha256"] = example.digest(registration.read_bytes())
        result["engine"]["sha256"] = example.digest(engine.read_bytes())
        values = json.loads(summary)
        result["settings"] = {key: values[key] for key in records.FIELDS["Settings"] if key in values}
        run, = result["runs"]
        del run["account_interval_ms"]
        if start:
            result["engine"].update(commit=start["commit"], dirty=start["dirty"])
            run["day"] = "2026-11-24"
            result["period"] = dict(first_day=run["day"], last_day=run["day"])
            result["started_at"] = result["finished_at"] = "2026-11-25T00:00:00Z"
        run["order_latency_ms"] = values["order_latency_ms"]
        run["recordings"] = [{"name": path.name, "sha256": example.digest(path.read_bytes())}
                             for path in recordings]
        files = {"runs/r1/summary.json": summary, "runs/r1/engine.log": log}
        result["rules_sha256"] = None
        if rules:
            files["rules.json"] = rules
            result["rules_sha256"] = example.digest(rules)
        private = self.private if stage == "holdout" else None
        if private:
            result["started_at"] = result["finished_at"]
            result["evaluator"] = {"score": "975312468"}
        records.publish_stage(self.registry, example.REGISTRY_ID, RUN[0], stage, result, files,
                              private=private)


class TemplateTest(RegistryTest):
    def test_record_then_replay(self):
        engine, module, sample = template(self.work)
        folder = self.recordings / "20261124"
        folder.mkdir()
        shutil.copyfile(sample, folder / sample.name)
        synth = folder / "synth.hlrec.zst"
        synth.write_bytes(synthetic_market())
        (self.engines / "old").write_bytes(b"other engine")
        recorded = self.engines / "recorded"
        recorded.write_text(f"#!{sys.executable} -I\nimport os, sys\n"
                            "if sys.argv[1] != 'run': sys.exit(1)\n"
                            f"os.execv({str(engine.resolve())!r}, sys.argv)\n")
        recorded.chmod(0o700)
        prediction = example.PREDICTION | {
            "strategy_name": "touch_quote", "parameters": {"SYNTH": {"qty_base": "500.00"}},
        }
        source = subprocess.check_output(["git", "archive", "HEAD:templates/strategy"], cwd=ROOT)
        records.register_experiment(self.registry, prediction, source, module.read_bytes())
        inputs = [synth, folder / sample.name]
        session = self.work / "original.jsonl"
        original = subprocess.run([
            recorded, "run", "--strategy-module", module, "--strategy", "touch_quote",
            "--param.qty_base", "500.00", "--network", "mainnet", "--coin", "SYNTH",
            "--order-latency-ms", "400", "--report-latency-ms", "250", "--maker-fee-bps", "1.5",
            "--min-notional", "10.00", "--fill-model", "l2_queue", "--jump-share", "0.40",
            "--session-out", session, "--", *inputs,
        ], capture_output=True, check=True)
        with session.open("rb") as stream:
            original_start, _ = session_tables.scan_session(stream)
        self.publish(recorded, inputs, original.stdout, log=original.stderr, start=original_start)
        before = example.snapshot(self.registry)
        process = subprocess.run([*self.command, "--export-engine", engine], capture_output=True, timeout=60)
        self.assertEqual(process.returncode, 0, process.stdout + process.stderr)
        job = json.loads(process.stdout)
        self.assertEqual(job["state"], "equal")
        self.assertFalse(job["result"]["missing"])
        output = self.cache / job["result"]["run"]
        self.assertEqual((output / "summary.json").read_bytes(), original.stdout)
        with (output / "session.jsonl").open("rb") as stream:
            start, end = session_tables.scan_session(stream)
        self.assertEqual(start, original_start)
        self.assertEqual(start["module_sha256"], example.digest(module.read_bytes()))
        self.assertCountEqual([item["path"] for item in end["manifest"]], [path.name for path in inputs])
        self.assertGreater(len((output / "account.csv").read_text().splitlines()), 2)
        index = json.loads((output / "market/index.json").read_bytes())
        self.assertEqual(sum(chunk["counts"]["quote"] for chunk in index["chunks"]), 3)
        for chunk in index["chunks"]:
            self.assertEqual(example.digest((output / "market" / chunk["file"]).read_bytes()), chunk["sha256"])
        metrics = json.loads((output / "analysis/metrics.json").read_bytes())
        fills = json.loads(original.stdout)["fills"]["count"]
        self.assertGreater(fills, 0)
        self.assertEqual(metrics["activity"]["fills"], fills)
        self.assertEqual(len((output / "analysis/fills.csv").read_text().splitlines()), fills + 1)
        self.assertEqual(example.snapshot(self.registry), before)


STAND_IN = """
import os, sys, time
from pathlib import Path

root = Path(control)
args = sys.argv[1:]
with (root / "calls").open("a") as stream:
    print(args[0], file=stream)
assert os.nice(0) > 0 and "AQUEDUCT_MARKER" not in os.environ
if args[0] not in commands:
    sys.exit("975312468: unsupported command")
if args[0] == "run":
    assert Path(args[args.index("--rules-file") + 1]).read_bytes() == rules
    assert args[args.index("--param.tag") + 1] == "x"
    assert args[args.index("--") + 1:] == ["one.hlrec.zst"]
    Path("session.jsonl").write_bytes(b"session")
    Path("account.csv").write_bytes(b"account")
    (root / "pid").write_text(str(os.getpid()))
    while (root / "hold").exists():
        time.sleep(0.01)
    if (root / "crash").exists():
        print("975312468", file=sys.stderr, flush=True)
        os.abort()
    if (root / "disk").exists():
        sys.exit("975312468: No space left on device")
    if (root / "flood").exists():
        Path("session.jsonl").write_bytes(b"x" * 100000)
    sys.stdout.buffer.write(summary)
elif args[0] == "market":
    Path("market").mkdir()
    Path("market/index.json").write_text("{}")
    if (root / "slow").exists():
        time.sleep(30)
    if (root / "large").exists():
        Path("market/chunk").write_bytes(b"x" * 3000)
else:
    assert args[0] == "analyze"
    assert Path("session.jsonl").read_bytes() == b"session"
    if (root / "reject").exists():
        Path("analysis.part").mkdir()
        sys.exit("975312468: unsupported session")
    if (root / "full").exists():
        sys.exit("975312468: No space left on device")
    Path("analysis").mkdir()
    Path("analysis/fills.csv").write_text("fills")
    Path("analysis/metrics.json").write_text("{}")
"""


class ReproduceTest(RegistryTest):
    def stand_in(self, name, commands):
        path = self.engines / name
        path.write_text(f"#!{sys.executable} -I\ncontrol = {str(self.work)!r}\ncommands = {commands!r}\n"
                        f"rules = {example.RULES!r}\nsummary = {example.SUMMARY!r}\n" + STAND_IN)
        path.chmod(0o700)
        return path

    def setUp(self):
        super().setUp()
        self.engine = self.stand_in("toy build", ["run", "market", "analyze"])
        self.recording = self.recordings / "one.hlrec.zst"
        self.recording.write_bytes(b"toy recording")
        records.register_experiment(self.registry, example.PREDICTION, example.SOURCE, example.MODULE)
        self.publish(self.engine, [self.recording], example.SUMMARY, rules=example.RULES)
        self.stage = self.registry / RUN[0] / "stages/screen"
        self.summary = self.stage / "runs/r1/summary.json"

    def replay(self, *key, **options):
        with patch.dict(os.environ, AQUEDUCT_MARKER="975312468"):
            return reproduce.reproduce(self.registry, *(key or RUN), **(self.options | options))

    def assert_failed(self, job, code):
        self.assertEqual(job["state"], "failed", job)
        self.assertEqual(job["result"]["error"], code, job)
        self.assertTrue(job["result"]["message"])
        self.assertNotIn("975312468", json.dumps(job))
        self.assertNotIn(str(self.work), json.dumps(job))

    def assert_exports(self, job, *missing):
        self.assertEqual(job["state"], "equal", job)
        result = job["result"]
        self.assertEqual(set(result["missing"]), set(missing))
        for reason in result["missing"].values():
            self.assertTrue(reason["message"])
        self.assertNotIn("975312468", json.dumps(job))
        self.assertNotIn(str(self.work), json.dumps(job))
        with reproduce.open_entry(self.cache, result["run"], private=result["private"]) as output:
            self.assertEqual((output / "session.jsonl").read_bytes(), b"session")
            self.assertEqual((output / "account.csv").read_bytes(), b"account")
            self.assertEqual((output / "summary.json").read_bytes(), example.SUMMARY)
            self.assertNotIn(b"975312468", (output / "engine.log").read_bytes())
            for command, directory in [("market", "market"), ("analyze", "analysis")]:
                self.assertFalse((output / (directory + ".part")).exists())
                self.assertEqual((output / directory).exists(), command not in missing)

    def test_run_only_engine_and_new_exports(self):
        recorded = self.stand_in("recorded", ["run"])
        self.publish(recorded, [self.recording], example.SUMMARY, rules=example.RULES, stage="holdout")
        key = (RUN[0], "holdout", RUN[2])
        partial = self.replay(*key, private=self.private)
        self.assert_exports(partial, "market", "analyze")
        exporter = self.stand_in("export engine", ["market", "analyze"])
        job = self.replay(*key, private=self.private, export_engine=exporter)
        self.assert_exports(job)
        self.assertNotEqual(job["result"]["run"], partial["result"]["run"])
        self.assertEqual((self.work / "calls").read_text().splitlines(), ["run", "market", "analyze"] * 2)

    def test_incompatible_session_and_export_retries(self):
        exporter = self.stand_in("export engine", ["market", "analyze"])
        self.assert_exports(self.replay(export_engine=self.work / "absent"), "market", "analyze")
        reject = self.work / "reject"
        reject.touch()
        partial = self.replay(export_engine=exporter)
        self.assert_exports(partial, "analyze")
        reject.unlink()
        self.assert_exports(self.replay(export_engine=exporter))
        self.stand_in(exporter.name, ["analyze"])
        self.assert_exports(self.replay(export_engine=exporter), "market")

    def test_changes_stop_before_execution(self):
        experiment = self.registry / RUN[0]
        result = json.loads((self.stage / "result.json").read_bytes())
        result["settings"]["report_latency_ms"] = 90
        for path, code, change in [
                (experiment / "strategy.wasm", "module", b"changed"),
                (experiment / "source.tar", "source", b"changed"),
                (self.stage / "rules.json", "rules", b"changed"),
                (self.stage / "result.json", "settings", example.encode(result)),
                (self.engine, "engine", b"changed"),
                (self.recording, "recording", b"changed")]:
            with self.subTest(code=code):
                original = path.read_bytes()
                path.write_bytes(change)
                self.assert_failed(self.replay(), code)
                path.write_bytes(original)
        self.recording.unlink()
        self.assert_failed(self.replay(), "recording")
        self.engine.unlink()
        self.assert_failed(self.replay(), "engine")
        self.assertFalse((self.work / "calls").exists())
        self.assertEqual(list(self.cache.glob("*")), [])

    def test_changed_summary_and_newline(self):
        values = json.loads(example.SUMMARY)
        values["pnl"]["net"] = "975312468"
        values["fills"]["count"] = 3
        values["extra"] = 0
        for data, fields in [(example.encode(values), ["extra", "fills.count", "pnl.net"]),
                             (example.SUMMARY.rstrip(), ["bytes"])]:
            self.summary.write_bytes(data)
            job = self.replay(export_engine=self.work / "absent")
            self.assertEqual(job["state"], "different", job)
            self.assertEqual(job["result"]["fields"], fields)
            self.assertFalse(job["result"]["missing"])
            self.assertNotIn("975312468", json.dumps(job))
            with reproduce.open_entry(self.cache, job["result"]["run"]) as output:
                self.assertEqual((output / "stored-summary.json").read_bytes(), data)
                self.assertEqual((output / "summary.json").read_bytes(), example.SUMMARY)
                self.assertFalse((output / "market").exists())
        self.assertEqual((self.work / "calls").read_text().splitlines(), ["run", "run"])

    def test_repeat_rechecks_inputs_and_summary_before_reusing_exports(self):
        first = self.replay()
        second = self.replay()
        self.assertEqual(first["state"], "equal")
        self.assertEqual(first["result"], second["result"])
        self.assertEqual((self.work / "calls").read_text().splitlines(), ["run", "market", "analyze", "run"])
        small = self.replay(cache_limit=1)
        self.assertEqual(small["state"], "equal")
        self.assertIsNone(small["result"]["run"])
        self.assertEqual(small["result"]["missing"]["cache"]["error"], "cache")
        self.assertEqual(list(self.cache.iterdir()), [])
        self.recording.write_bytes(b"changed")
        self.assert_failed(self.replay(), "recording")

    def test_ignore_wrong_day_and_use_verified_bytes(self):
        correct = self.recordings / "20000101"
        correct.mkdir()
        path = self.recording.rename(correct / self.recording.name)
        self.recording.write_bytes(b"other day")
        start = subprocess.Popen

        def replace_inputs(*args, **kwargs):
            path.write_bytes(b"changed after verification")
            self.engine.unlink(missing_ok=True)
            cwd = kwargs["cwd"]
            self.assertEqual((cwd / path.name).read_bytes(), b"toy recording")
            return start(*args, **kwargs)

        with patch("subprocess.Popen", side_effect=replace_inputs):
            job = self.replay()
        self.assertEqual(job["state"], "equal", job)

    def test_hidden_stage_is_separate(self):
        key = (RUN[0], "holdout", RUN[2])
        self.publish(self.engine, [self.recording], example.SUMMARY, rules=example.RULES, stage="holdout")
        self.assert_failed(self.replay(*key), "private")
        self.private.chmod(0o755)
        self.assert_failed(self.replay(*key, private=self.private), "private")
        self.private.chmod(0o700)
        before = example.snapshot(self.private)
        public = self.replay()
        job = self.replay(*key, private=self.private)
        self.assertEqual(job["state"], "equal", job)
        self.assertNotIn("975312468", json.dumps(job))
        self.assertTrue(job["result"]["private"])
        with reproduce.open_entry(self.cache, job["result"]["run"], private=True) as output:
            self.assertEqual(output.parent, self.cache / "private")
            for folder in (self.cache, output.parent, output):
                self.assertEqual(folder.stat().st_mode & 0o777, 0o700)
            self.assertNotEqual(output, self.cache / public["result"]["run"])
        (self.work / "crash").touch()
        self.assert_failed(self.replay(*key, private=self.private), "engine")
        self.assertEqual(example.snapshot(self.private), before)

    def test_hidden_differences_and_missing_recording_are_redacted(self):
        key = (RUN[0], "holdout", RUN[2])
        self.publish(self.engine, [self.recording], example.SUMMARY, rules=example.RULES, stage="holdout")
        stage = self.private / RUN[0] / "stages/holdout"
        values = json.loads(example.SUMMARY)
        values["pnl"]["net"] = "975312468"
        values["private_975312468"] = 1
        (stage / "runs/r1/summary.json").write_bytes(example.encode(values))
        job = self.replay(*key, private=self.private)
        self.assertEqual(job["state"], "different", job)
        self.assertIn("pnl.net", job["result"]["fields"])
        self.assertNotIn("975312468", json.dumps(job))
        path = stage / "result.json"
        path.write_bytes(path.read_bytes().replace(b"one.hlrec.zst", b"975312468.hlrec.zst"))
        self.assert_failed(self.replay(*key, private=self.private), "recording")

    def test_unsafe_locations(self):
        before = example.snapshot(self.registry)
        self.assert_failed(self.replay(cache=self.registry / "cache"), "cache")
        self.assertEqual(example.snapshot(self.registry), before)
        self.cache.mkdir()
        self.cache.chmod(0o755)
        self.assert_failed(self.replay(), "cache")
        (self.work / ".git").mkdir()
        header = self.registry / "registry.json"
        header.write_bytes(example.encode(json.loads(header.read_bytes()) | {"synthetic": False}))
        self.assert_failed(self.replay(), "directory")

    def test_limits_crash_and_full_disk(self):
        for mode, options, code in [("hold", {"time_limit": 0.3}, "timeout"),
                                    ("flood", {"output_limit": 4096}, "output"),
                                    ("disk", {}, "disk"), ("crash", {}, "engine")]:
            with self.subTest(mode=mode):
                flag = self.work / mode
                flag.touch()
                self.assert_failed(self.replay(**options), code)
                flag.unlink()
                self.assertEqual(list(self.cache.iterdir()), [])

    def test_limits_during_exports_preserve_the_replay(self):
        for mode, options, missing, code in [
                ("large", {"output_limit": 4096}, ["market"], "output"),
                ("full", {}, ["analyze"], "disk"),
                ("slow", {"time_limit": 0.5}, ["market", "analyze"], "timeout")]:
            with self.subTest(mode=mode):
                flag = self.work / mode
                flag.touch()
                job = self.replay(**options)
                flag.unlink()
                self.assert_exports(job, *missing)
                for reason in job["result"]["missing"].values():
                    self.assertEqual(reason["error"], code)

    def test_cache_keeps_the_replay_before_exports(self):
        self.assert_exports(self.replay())
        size = len(example.SUMMARY) + len(b"sessionaccount")
        job = self.replay(cache_limit=size)
        self.assert_exports(job, "market", "analyze")
        self.assertEqual(reproduce.trim_cache(self.cache, size), size)
        self.assert_exports(self.replay())

    def test_cache_write_failure_preserves_both_verdicts(self):
        for data, state, fields in [(example.SUMMARY, "equal", []),
                                    (example.SUMMARY.rstrip(), "different", ["bytes"])]:
            self.summary.write_bytes(data)
            with patch("os.rename", side_effect=OSError(errno.ENOSPC, "975312468")):
                job = self.replay()
            self.assertEqual(job["state"], state, job)
            self.assertEqual(job["result"]["fields"], fields)
            self.assertIsNone(job["result"]["run"])
            self.assertEqual(job["result"]["missing"]["cache"]["error"], "disk")
            self.assertNotIn("975312468", json.dumps(job))
        self.assertEqual(list(self.cache.iterdir()), [])

    def wait_for(self, condition):
        deadline = time.monotonic() + 5
        while not condition():
            self.assertLess(time.monotonic(), deadline, "job did not reach expected state")
            time.sleep(0.01)

    def test_join_and_serialize(self):
        hold = self.work / "hold"
        hold.touch()
        queue = reproduce.JobQueue(self.registry, **self.options)
        self.addCleanup(queue.close)
        first = queue.submit(*RUN)["job"]
        self.wait_for((self.work / "pid").exists)
        self.assertEqual(queue.submit(*RUN)["job"], first)
        job = queue.get(first)
        self.assertEqual(set(job), {"job", "state", "step", "started_at", "elapsed_ms", "result"})
        self.assertEqual((job["state"], job["step"]), ("running", "run"))
        second = queue.submit(*RUN[:2], "absent")
        self.assertEqual(second["state"], "queued")
        hold.unlink()
        self.wait_for(lambda: queue.get(second["job"])["state"] == "failed")
        self.assert_failed(queue.get(second["job"]), "run")
        self.assertEqual(queue.get(first)["state"], "equal")
        self.assertEqual((self.work / "calls").read_text().splitlines(), ["run", "market", "analyze"])

    def test_close_queue_cancels_running_and_queued_jobs(self):
        (self.work / "hold").touch()
        queue = reproduce.JobQueue(self.registry, **self.options)
        try:
            active = queue.submit(*RUN)
            self.wait_for((self.work / "pid").exists)
            waiting = queue.submit(*RUN[:2], "other")
        finally:
            queue.close()
        for job in (active, waiting):
            self.assert_failed(queue.get(job["job"]), "stopped")
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_terminate_command(self):
        (self.work / "hold").touch()
        with subprocess.Popen(self.command, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            try:
                self.wait_for(lambda: (self.work / "pid").exists() and (self.work / "pid").read_text())
                child = int((self.work / "pid").read_text())
            finally:
                process.terminate()
                stdout, stderr = process.communicate(timeout=5)
        self.assertNotEqual(process.returncode, 0)
        self.assertEqual(stderr, b"")
        self.assert_failed(json.loads(stdout), "stopped")
        with self.assertRaises(ProcessLookupError):
            os.kill(child, 0)
        self.assertEqual(list(self.cache.iterdir()), [])

    def test_shared_lru_skips_busy_entries(self):
        self.cache.mkdir(mode=0o700)
        private = self.cache / "private"
        private.mkdir(mode=0o700)
        first, second, third = self.cache / ("a" * 64), private / ("b" * 64), self.cache / ("c" * 64)
        for index, path in enumerate((first, second, third), 1):
            path.mkdir(mode=0o700)
            (path / "data").write_bytes(b"012345")
            os.utime(path, (index, index))
        with reproduce.open_entry(self.cache, first.name):
            self.assertEqual(reproduce.trim_cache(self.cache, 12), 12)
            self.assertFalse(second.exists())
            self.assertEqual(reproduce.trim_cache(self.cache, 0), 6)
            self.assertTrue(first.exists())
        self.assertEqual(reproduce.trim_cache(self.cache, 0), 0)
        self.assertFalse(first.exists())


if __name__ == "__main__":
    unittest.main(verbosity=2)
