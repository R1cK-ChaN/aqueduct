"""Exercise the grid runner through its isolated command line."""

import hashlib
import itertools
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from contextlib import suppress
from decimal import Decimal
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "research" / "grid_run.py"
RELEASE = ROOT / "target" / "release" / "hl-backtest"
DEBUG = ROOT / "target" / "debug" / "hl-backtest"
BACKTEST = RELEASE if RELEASE.is_file() else DEBUG
STAND_IN = r'''
import json
import sys
import time
from pathlib import Path

args = sys.argv[1:]
if args[:1] != ["run"]:
    sys.exit(2)
root = Path(__file__).parent
mode = args[args.index("--mode") + 1] if "--mode" in args else "regular"
with (root / "started").open("a", encoding="utf-8") as log:
    print(mode, file=log)
if mode == "held" and (root / "hold").exists():
    (root / "waiting").touch()
    while (root / "hold").exists():
        time.sleep(0.01)
if mode == "slow":
    time.sleep(0.05)
    if (root / "parallel").exists():
        deadline = time.monotonic() + 5
        while not (root / "fast-finished").exists():
            if time.monotonic() >= deadline:
                sys.exit("fast run did not complete")
            time.sleep(0.01)
if mode in ("error", "invalid"):
    print(f"rejected {mode}", file=sys.stderr)
    sys.exit(1 if mode == "error" else 2)
if "--session-out" in args:
    session = Path(args[args.index("--session-out") + 1])
    if session.with_suffix(".jsonl.part").exists():
        sys.exit(1)
    with session.open("x", encoding="utf-8") as stream:
        print(json.dumps({"kind": "start", "commit": "2" * 40, "dirty": False}), file=stream)
print('{ "args": ' + json.dumps(args) + ',')
print('  "nested": {"decimal": "0.0100", "ratio": 0.123456789012345678901} }')
with (root / "finished").open("a", encoding="utf-8") as log:
    print(mode, file=log)
if mode == "fast":
    (root / "fast-finished").touch()
'''


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def rows(output):
    return [json.loads(line, parse_float=Decimal)
            for line in (output / "runs.jsonl").read_bytes().splitlines()]


class GridRunTest(unittest.TestCase):
    def setUp(self):
        target = ROOT / "target"
        target.mkdir(exist_ok=True)
        temp = tempfile.TemporaryDirectory(dir=target)
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.inputs = self.work / "grid inputs"
        self.inputs.mkdir()
        self.grid = self.inputs / "grid.json"
        self.binary = self.inputs / "echo backtest"
        self.binary.write_text(f"#!{sys.executable} -I\n" + STAND_IN, encoding="utf-8")
        self.binary.chmod(0o755)
        self.recordings = ["second.hlrec", "first file.hlrec"]
        for name in self.recordings:
            (self.inputs / name).write_text(name, encoding="utf-8")
        self.settings = {
            "binary": self.binary.name,
            "recordings": self.recordings,
            "fixed": {"--label": "two words"},
            "axes": [{"flag": "--scale", "values": ["0.10", "0.100"]}],
        }
        self.write_grid()

    def write_grid(self, **changes):
        self.grid.write_text(json.dumps({**self.settings, **changes}), encoding="utf-8")

    def command(self, output, *options):
        return [sys.executable, "-I", "-B", SCRIPT, self.grid, "--out", output, *options]

    def run_grid(self, output, *options):
        return subprocess.run(self.command(output, *options), cwd=self.work,
                              capture_output=True, text=True, timeout=30)

    def run_success(self, output, *options):
        result = self.run_grid(output, *options)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_one_run_with_no_axes(self):
        self.write_grid(axes=[])
        output = self.work / "out"
        self.run_success(output)
        self.assertEqual(len((output / "runs.jsonl").read_bytes().splitlines()), 1)

    def test_invalid_grids_never_start_a_run(self):
        axis = self.settings["axes"][0]
        module = self.inputs / "first.wasm"
        module.write_bytes(b"first")
        cases = {
            "unknown grid key": {"extra": "unknown"},
            "unknown axis key": {"axes": [{**axis, "extra": "unknown"}]},
            "shared flag": {"fixed": {"--scale": "1"}},
            "repeated axis": {"axes": [axis, axis]},
            "empty axis": {"axes": [{**axis, "values": []}]},
            "duplicate values": {"axes": [{**axis, "values": ["one", "one"]}]},
            "non-string fixed value": {"fixed": {"--label": 3}},
            "non-string axis value": {"axes": [{**axis, "values": ["first", 3]}]},
            "missing binary": {"binary": "absent"},
            "missing recording": {"recordings": [*self.recordings, "absent"]},
            "missing rules file": {"rules_file": "absent"},
            "missing fixed module": {"fixed": {"--strategy-module": "absent"}},
            "missing axis module": {"axes": [
                {"flag": "--strategy-module", "values": [module.name, "absent"]},
            ]},
        }
        for flag in ("--session-out", "--account-out", "--account-interval-ms",
                     "--rules-file", "--check-session"):
            cases[f"fixed {flag}"] = {"fixed": {flag: "path"}}
            cases[f"axis {flag}"] = {"axes": [{"flag": flag, "values": ["path"]}]}
        for label, changes in cases.items():
            with self.subTest(label=label):
                self.write_grid(**changes)
                result = self.run_grid(self.work / label)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertTrue(result.stderr)
                self.assertFalse((self.inputs / "started").exists())

    def test_existing_output_and_invalid_jobs(self):
        output = self.work / "out"
        output.mkdir()
        result = self.run_grid(output)
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertEqual(list(output.iterdir()), [])
        for value in ("0", "-1", "many"):
            with self.subTest(value=value):
                result = self.run_grid(self.work / "new", "--jobs", value)
                self.assertEqual(result.returncode, 2, result.stderr)
        self.assertFalse((self.inputs / "started").exists())

    def test_parallel_order_arguments_and_hashes(self):
        modes = ["slow", "fast"]
        scales = ["0.10", "0.100", "-0.25"]
        rules = self.inputs / "rules file.json"
        rules.write_text("{}", encoding="utf-8")
        self.write_grid(rules_file=rules.name, axes=[
            {"flag": "--mode", "values": modes}, {"flag": "--scale", "values": scales},
        ])
        serial, parallel = self.work / "serial", self.work / "parallel"
        self.run_success(serial, "--jobs", "1")
        (self.inputs / "finished").unlink()
        (self.inputs / "fast-finished").unlink()
        (self.inputs / "parallel").touch()
        self.run_success(parallel, "--jobs", "4")
        self.assertEqual((self.inputs / "finished").read_text().splitlines()[0], "fast")
        for filename in ("runs.jsonl", "grid.json"):
            self.assertEqual((serial / filename).read_bytes(), (parallel / filename).read_bytes())

        files = [self.inputs / name for name in self.recordings]
        manifest = {
            "grid": json.loads(self.grid.read_bytes()),
            "grid_sha256": sha256(self.grid),
            "binary_sha256": sha256(self.binary),
            "recordings_sha256": [sha256(path) for path in files],
            "rules_file_sha256": sha256(rules),
            "build_identity": None,
        }
        expected_bytes = (json.dumps(manifest, indent=2) + "\n").encode()
        self.assertEqual((parallel / "grid.json").read_bytes(), expected_bytes)

        expected = itertools.product(modes, scales)
        for index, (row, (mode, scale)) in enumerate(zip(rows(parallel), expected, strict=True)):
            flags = {"--mode": mode, "--scale": scale, **self.settings["fixed"]}
            self.assertEqual((row["index"], row["flags"], row["exit_status"]), (index, flags, 0))
            run = parallel / "runs" / str(index)
            stdout = run / "stdout"
            self.assertEqual(row["stdout_sha256"], sha256(stdout))
            self.assertEqual(row["summary"], json.loads(stdout.read_bytes(), parse_float=Decimal))
            self.assertEqual(row["summary"]["nested"], {
                "decimal": "0.0100", "ratio": Decimal("0.123456789012345678901"),
            })
            argv = json.loads((run / "argv.json").read_bytes())
            self.assertEqual(argv[:2], [str(self.binary), "run"])
            self.assertEqual(argv[1:], row["summary"]["args"])
            for flag, value in {**flags, "--rules-file": str(rules)}.items():
                self.assertEqual(argv[argv.index(flag) + 1], value)
            self.assertLess(argv.index(str(files[0])), argv.index(str(files[1])))
            self.assertEqual((run / "stderr").read_bytes(), b"")
            self.assertFalse((run / "session.jsonl").exists())

        started = self.inputs / "started"
        started.unlink()
        self.run_success(parallel, "--resume")
        self.assertFalse(started.exists())
        self.assertEqual((parallel / "grid.json").read_bytes(), expected_bytes)

    def test_failed_runs_keep_stderr_and_exit_status_on_resume(self):
        modes = ["error", "valid", "invalid", "again"]
        self.write_grid(axes=[{"flag": "--mode", "values": modes}])
        output = self.work / "out"
        for options in ((), ("--resume",)):
            result = self.run_grid(output, *options)
            self.assertEqual(result.returncode, 1, result.stderr)
            results = rows(output)
            self.assertEqual([r["exit_status"] for r in results], [1, 0, 2, 0])
            for index in (0, 2):
                run = output / "runs" / str(index)
                self.assertIsNone(results[index]["summary"])
                self.assertEqual(results[index]["stdout_sha256"], sha256(run / "stdout"))
                self.assertEqual((run / "stderr").read_text(), f"rejected {modes[index]}\n")
        self.assertEqual((self.inputs / "started").read_text().splitlines(), modes)

    def test_resume_after_interrupt_matches_an_uninterrupted_grid(self):
        modes = ["ready", "held", "last"]
        self.write_grid(axes=[{"flag": "--mode", "values": modes}])
        reference = self.work / "reference"
        self.run_success(reference)
        baseline = (reference / "runs.jsonl").read_bytes()
        started = self.inputs / "started"
        for stop in (signal.SIGKILL, signal.SIGTERM):
            with self.subTest(stop=stop):
                output = self.work / stop.name
                started.unlink()
                waiting = self.inputs / "waiting"
                waiting.unlink(missing_ok=True)
                (self.inputs / "hold").touch()
                with subprocess.Popen(self.command(output), cwd=self.work, stderr=subprocess.PIPE,
                                      start_new_session=True) as process:
                    try:
                        deadline = time.monotonic() + 10
                        while not waiting.exists() and time.monotonic() < deadline and process.poll() is None:
                            time.sleep(0.01)
                        self.assertTrue(waiting.exists(), "second run did not start")
                        self.assertTrue((output / "runs" / "0" / "result.json").is_file())
                        self.assertFalse((output / "runs.jsonl").exists())
                        if stop == signal.SIGTERM:
                            self.assertEqual(self.run_grid(output, "--resume").returncode, 2)
                            process.terminate()
                            self.assertEqual(process.wait(timeout=5), 128 + stop)
                            with self.assertRaises(ProcessLookupError):
                                os.killpg(process.pid, 0)
                        else:
                            os.killpg(process.pid, stop)
                            process.wait(timeout=5)
                    finally:
                        with suppress(ProcessLookupError):
                            os.killpg(process.pid, signal.SIGKILL)
                        (self.inputs / "hold").unlink()
                self.run_success(output, "--resume")
                self.assertEqual(started.read_text().splitlines(), ["ready", "held", "held", "last"])
                self.assertEqual((output / "runs.jsonl").read_bytes(), baseline)

    def test_resume_repairs_incomplete_and_mismatched_runs(self):
        modes = ["complete", "changed-args", "missing-stderr", "partial-session", "changed-stdout"]
        self.write_grid(axes=[{"flag": "--mode", "values": modes}])
        output = self.work / "out"
        self.run_success(output, "--keep-sessions")
        manifest = json.loads((output / "grid.json").read_bytes())
        self.assertEqual(manifest["build_identity"], {"commit": "2" * 40, "dirty": False})
        self.assertIsNone(manifest["rules_file_sha256"])
        expected = (output / "runs.jsonl").read_bytes()
        runs = output / "runs"
        (runs / "1" / "argv.json").write_text("[]")
        (runs / "2" / "stderr").unlink()
        (runs / "3" / "session.jsonl").rename(runs / "3" / "session.jsonl.part")
        (runs / "4" / "stdout").write_text("{}\n")
        started = self.inputs / "started"
        started.unlink()
        self.run_success(output, "--resume", "--keep-sessions")
        self.assertEqual(started.read_text().splitlines(), modes[1:])
        self.assertEqual((output / "runs.jsonl").read_bytes(), expected)
        for index in range(len(modes)):
            session = runs / str(index) / "session.jsonl"
            self.assertEqual(json.loads(session.read_bytes())["kind"], "start")
        started.unlink()
        self.run_success(output, "--resume")
        self.assertEqual(started.read_text().splitlines(), modes)
        self.assertFalse(list(runs.glob("*/session.jsonl")))

    def test_resume_names_changed_inputs_before_starting_runs(self):
        rules = self.inputs / "rules.json"
        rules.write_text("{}", encoding="utf-8")
        self.write_grid(axes=[], rules_file=rules.name)
        output = self.work / "out"
        self.run_success(output)
        for path, field in ((self.grid, "grid"), (self.binary, "binary"),
                            (self.inputs / self.recordings[-1], "recording"), (rules, "rules")):
            with self.subTest(field=field):
                original = path.read_bytes()
                path.write_bytes(original + b"\n")
                result = self.run_grid(output, "--resume")
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertTrue(path.name in result.stderr or field in result.stderr, result.stderr)
                path.write_bytes(original)
        self.assertEqual((self.inputs / "started").read_text().splitlines(), ["regular"])

    def test_strategy_module_paths_and_resume(self):
        flag = "--strategy-module"
        first = self.inputs / "first.wasm"
        first.write_bytes(b"a")
        changed = self.inputs / "other strategy.wasm"
        started = self.inputs / "started"
        for axis, keep in itertools.product((False, True), repeat=2):
            with self.subTest(axis=axis, keep=keep):
                changed.write_bytes(b"b")
                if axis:
                    self.write_grid(axes=[{"flag": flag, "values": [first.name, changed.name]}])
                else:
                    self.write_grid(fixed={flag: changed.name})
                output = self.work / f"out-{axis}-{keep}"
                options = ["--keep-sessions"] if keep else []
                self.run_success(output, *options)
                modules = [first, changed] if axis else [changed, changed]
                manifest = json.loads((output / "grid.json").read_bytes())
                self.assertEqual(manifest["grid"], json.loads(self.grid.read_bytes()))
                hashes = {path.name: sha256(path) for path in modules}
                self.assertEqual(manifest["modules_sha256"], hashes)
                for row, module in zip(rows(output), modules, strict=True):
                    self.assertEqual(row["flags"][flag], module.name)
                    args = row["summary"]["args"]
                    self.assertEqual(args[args.index(flag) + 1], str(module))

                started.unlink()
                self.run_success(output, "--resume", *options)
                self.assertFalse(started.exists())
                (output / "runs" / "0" / "result.json").unlink()
                changed.write_bytes(b"c")
                result = self.run_grid(output, "--resume", *options)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn(changed.name, result.stderr)
                self.assertFalse(started.exists())

    def test_resume_refuses_an_old_module_grid_without_hashes(self):
        module = self.inputs / "strategy.wasm"
        module.write_bytes(b"original")
        self.write_grid(fixed={"--strategy-module": str(module)}, axes=[])
        output = self.work / "out"
        self.run_success(output)
        path = output / "grid.json"
        manifest = json.loads(path.read_bytes())
        manifest.pop("modules_sha256", None)
        path.write_text(json.dumps(manifest), encoding="utf-8")
        result = self.run_grid(output, "--resume")
        self.assertEqual(result.returncode, 2, result.stderr)
        self.assertIn("new output directory", result.stderr)
        self.assertEqual((self.inputs / "started").read_text().splitlines(), ["regular"])

    @unittest.skipUnless(BACKTEST.is_file(), "build a debug or release hl-backtest to run the fixture grid")
    def test_recording_grid_matches_direct_replays(self):
        raw = ROOT / "crates" / "hl-codec" / "tests" / "fixtures" / "hl_ws_pons_20261124.hlrec"
        recording = self.inputs / "sample.hlrec.zst"
        subprocess.run(["zstd", "-q", raw, "-o", recording], check=True)
        fixed = {"--coin": "PONS", "--half-spread": "0.0010", "--qty": "250.00",
                 "--maker-fee-bps": "0"}
        order, report = ["0", "5"], ["0", "2", "4"]
        self.write_grid(binary=os.path.relpath(BACKTEST, self.inputs), recordings=[recording.name],
                        fixed=fixed, axes=[{"flag": "--order-latency-ms", "values": order},
                                          {"flag": "--report-latency-ms", "values": report}])
        serial, parallel = self.work / "serial", self.work / "parallel"
        self.run_success(serial, "--jobs", "1")
        self.run_success(parallel, "--jobs", "6")
        self.assertEqual((serial / "runs.jsonl").read_bytes(), (parallel / "runs.jsonl").read_bytes())
        for index, (delay, lag) in enumerate(itertools.product(order, report)):
            direct = subprocess.run([BACKTEST, "run", "--coin", "PONS", "--half-spread", "0.0010",
                                     "--qty", "250.00", "--maker-fee-bps", "0",
                                     "--order-latency-ms", delay, "--report-latency-ms", lag,
                                     recording], check=True, capture_output=True)
            for output in (serial, parallel):
                self.assertEqual((output / "runs" / str(index) / "stdout").read_bytes(), direct.stdout)


if __name__ == "__main__":
    unittest.main()
