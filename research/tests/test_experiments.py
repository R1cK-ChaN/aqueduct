"""Exercise the public and paired experiment readers and writers."""

import base64
from contextlib import contextmanager
from copy import deepcopy
from decimal import Decimal
import fcntl
import gzip
import hashlib
import importlib.util
import io
import json
import multiprocessing
import os
from pathlib import Path
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
import traceback
import unittest
from unittest.mock import patch


RESEARCH = Path(__file__).resolve().parents[1]
COMMAND = RESEARCH / "experiments.py"
REFERENCE = (RESEARCH.parent / "docs/experiment-records.md").read_text()
SPEC = importlib.util.spec_from_file_location("experiments", COMMAND)
records = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(records)


def examples(heading, language="json"):
    section = REFERENCE.split(f"## {heading}\n", 1)[1].split("\n##", 1)[0]
    return [block.encode() for block in re.findall(f"```{language}\n(.*?)```", section, re.S)]


def digest(data):
    return hashlib.sha256(data).hexdigest()


def encode(value):
    return (json.dumps(value, separators=(",", ":")) + "\n").encode()


def snapshot(root):
    return {str(path.relative_to(root)): path.read_bytes()
            for path in root.rglob("*") if path.is_file()}


def command(*args):
    return subprocess.run([sys.executable, "-I", "-B", COMMAND, *args], capture_output=True)


SOURCE, MODULE = map(base64.b64decode, examples("Source and module", "text"))
SOURCE = gzip.decompress(SOURCE)
RULES, = examples("`rules.json`")
SUMMARY, = examples("`summary.json`")
SESSION, = examples("`session.jsonl`", "jsonl")
ACCOUNT, = examples("`account.csv`", "csv")
LOG, FAILURE = examples("`engine.log`", "text")
FILES = {"rules.json": RULES, "runs/r1/summary.json": SUMMARY, "runs/r1/engine.log": LOG,
         "runs/r1/account.csv": ACCOUNT, "runs/r1/session.jsonl": SESSION}
FAILED_FILES = {"runs/r2/engine.log": FAILURE}
DEFINITION = json.loads(examples("Registry")[0])
REGISTRY_ID = DEFINITION["registry_id"]
del DEFINITION["schema_version"]
PREDICTION = json.loads(examples("Registration")[0])
del PREDICTION["source_sha256"], PREDICTION["module_sha256"]
CONCLUSION = json.loads(examples("Conclusion")[0])


def benchmark_writes():
    """Time writes with 24,000 installed account tables. Allow 2 GiB of temporary space."""
    account = ACCOUNT.splitlines(keepends=True)[0] + b"".join(
        f"{946684800000 + minute * 60000},1,0,0,0,99,0,0,0,0,0,0,0,0\n".encode()
        for minute in range(1440))
    summary = json.loads(SUMMARY)
    summary["events"]["bbo"] = 1440
    summary["last_ts_local_ms"] = summary["pnl"]["mark_ts_exch_ms"] = 946771140001
    result = json.loads(examples("Result")[0])
    template = result["runs"].pop()
    files = {"rules.json": RULES}
    for latency in range(48):
        name = f"delay_{latency}"
        result["runs"].append(template | {"id": name, "order_latency_ms": latency})
        files[f"runs/{name}/account.csv"] = account
        files[f"runs/{name}/summary.json"] = encode(summary | {"order_latency_ms": latency})
        files[f"runs/{name}/engine.log"] = LOG.replace(b"callbacks=1", b"callbacks=1440")

    with tempfile.TemporaryDirectory(dir=RESEARCH.parent) as directory:
        root = Path(directory) / "registry"
        records.create_registry(root, DEFINITION, private=Path(directory) / "private")
        first = records.register_experiment(root, PREDICTION, SOURCE, MODULE)
        result["registration_sha256"] = digest((root / first / "registration.json").read_bytes())
        records.publish_stage(root, REGISTRY_ID, first, "screen", result, files)
        prediction = PREDICTION | {"relation": "control", "parent": first}
        result["comparison"] = {
            "scope": [{"child": run["id"], "parent": run["id"]} for run in result["runs"]],
            "differences": {"orders": "0"}, "engine_changed": False, "rules_changed": False,
        }
        for count in (1, 500):
            for number in range(2, count + 1):
                shutil.copytree(root / first, root / f"E{number:04d}")
            registrations, publications = [], []
            for _ in range(5):
                start = time.perf_counter()
                child = records.register_experiment(root, prediction, SOURCE, MODULE)
                registrations.append(time.perf_counter() - start)
                result["registration_sha256"] = digest((root / child / "registration.json").read_bytes())
                start = time.perf_counter()
                records.publish_stage(root, REGISTRY_ID, child, "screen", result, files)
                publications.append(time.perf_counter() - start)
                shutil.rmtree(root / child)
            print(f"Existing experiments {count}, median of five: register {statistics.median(registrations):.4f} s, "
                  f"publish {statistics.median(publications):.4f} s")


def race(operation):
    context = multiprocessing.get_context("fork")
    barrier = context.Barrier(2, timeout=10)
    results = context.Queue()

    def compete(index):
        barrier.wait()
        results.put(operation(index))

    workers = [context.Process(target=compete, args=(index,)) for index in range(2)]
    for worker in workers:
        worker.start()
    answers = [results.get(timeout=15) for worker in workers]
    for worker in workers:
        worker.join(timeout=10)
        if worker.exitcode != 0:
            raise AssertionError(worker.exitcode)
    return answers


def killed_at_step(operation, stop):
    child = os.fork()
    if child:
        status = os.waitpid(child, 0)[1]
        if status == 0:
            return False
        if os.waitstatus_to_exitcode(status) != -signal.SIGKILL:
            raise AssertionError(status)
        return True

    def intercept(function, creating=lambda *args, **kwargs: True):
        def call(*args, **kwargs):
            nonlocal stop
            value = function(*args, **kwargs)
            if creating(*args, **kwargs):
                stop -= 1
                if stop == 0:
                    os.kill(os.getpid(), signal.SIGKILL)
            return value
        return call

    original = os.fdopen

    def watch_file(descriptor, mode):
        stream = original(descriptor, mode)
        if mode == "wb":
            stream.write = intercept(stream.write)
            stream.flush = intercept(stream.flush)
        return stream

    try:
        records.fcntl.flock = intercept(records.fcntl.flock)
        os.fdopen = watch_file
        os.open = intercept(os.open, lambda name, flags, *args, **kwargs: flags & os.O_CREAT)
        for name in ("mkdir", "fsync", "rename", "rmdir"):
            setattr(os, name, intercept(getattr(os, name)))
        operation()
    except BaseException:
        traceback.print_exc()
        os._exit(1)
    os._exit(0)


class ContractTest(unittest.TestCase):
    def test_field_tables(self):
        tables = {}
        for section in re.split(r"(?m)^#{2,3} ", REFERENCE):
            if "| Field | Type | Required |" not in section:
                continue
            fields = []
            for line in section.splitlines():
                if line.startswith("| `"):
                    name, kind, required = (cell.strip(" `") for cell in line.split("|")[1:4])
                    fields.append((name, kind if required == "yes" else f"{kind} {required}"))
            tables[section.splitlines()[0]] = fields
        self.assertEqual(tables, {name: list(fields.items()) for name, fields in records.FIELDS.items()})
        limits = {}
        for line in REFERENCE.split("## Files\n")[1].split("## Encoding")[0].splitlines():
            if line.startswith("| `"):
                name, kind, required, writer, limit = (cell.strip(" `") for cell in line.split("|")[1:6])
                amount, unit = limit.replace(",", "").split()
                limits[kind if kind in tables else name] = int(amount) * {
                    "bytes": 1, "KiB": 1024, "MiB": 1024**2,
                }[unit]
        self.assertEqual(limits, records.LIMITS)

    def test_scalar_and_opaque_bounds(self):
        for kind, good, bad in (
            ("Name", "x" * 64, ["A", "x" * 65, "../x", "x\n"]),
            ("ID", "E10000", ["E0000", "E1", "E00001", "E1000000000", "E00０1"]),
            ("Commit", "a" * 64, ["1" * 39, "A" * 40]),
            ("Digest", "b" * 64, ["c" * 40, "0" * 65]),
            ("Day", "2000-02-29", ["0000-01-01", "2001-02-29", "2000-1-1"]),
            ("Time", "0001-01-01T00:00:00Z", ["2000-01-01T00:00:60Z", "2000-01-01T24:00:00Z"]),
            ("Count", 2**53 - 1, [True, False, -1, 2**53, "0"]),
            ("Boolean", True, [0, 1, "true", None]),
            ("Decimal", "-0001.00", [1, ".1", "+1", "١", "1e2", "0" * 65]),
            ("Label", "é" * 128, ["é" * 129, " ", "\0", "\ud800"]),
            ("Text", "a" * 16384, [" ", "a" * 16385]),
            ("Value", "", ["\0", "x" * 4097]),
            ("FileName", "t-1.hlrec.zst", [".hlrec.zst", "/t.hlrec.zst", "x" * 246 + ".hlrec.zst"]),
        ):
            self.assertEqual(records._validate(kind, good, kind), good)
            for value in bad:
                with self.subTest(kind=kind, value=str(value)[:12]), self.assertRaises(ValueError):
                    records._validate(kind, value, kind)
        obj = {"key": [-2**53 + 1, True, None, "", {"x": 0}]}
        self.assertEqual(records._validate("Opaque", obj, "evaluator"), obj)
        deep = {}
        for depth in range(15):
            deep = {"key": deep}
        records._validate("Opaque", deep, "evaluator")
        for item in ([], {"": deep}, {"a": 2**53}, {"a": -2**53}, {"\0": 0}, {"key": "\ud800"},
                     {"x" * 16385: 1}, {"x": ["y" * 16384] * 4}):
            with self.assertRaises(ValueError):
                records._validate("Opaque", item, "evaluator")

    def test_visible_only_and_invalid_definitions(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "registry"
            stage = {"name": "only", "hidden": False}
            for changes in ({}, {"schema_version": 2}, {"stages": []}, {"stages": [stage, stage]},
                            {"stages": [stage | {"extra": 1}]}, {"registry_id": "a" * 31},
                            {"headline_metric": "unknown"}):
                with self.assertRaises(ValueError):
                    records.create_registry(root, DEFINITION | changes)
                self.assertFalse(root.exists())
            definition = DEFINITION | {"stages": [stage]}
            records.create_registry(root, definition)
            self.assertEqual(records.lineage(root)["experiments"], [])
            with self.assertRaises(ValueError):
                records.create_registry(root, definition)
            self.assertEqual(list(Path(directory).iterdir()), [root])

    def test_creation_locks_the_root_before_it_becomes_visible(self):
        rename = os.rename
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "registry"

            def install(*args, **kwargs):
                rename(*args, **kwargs)
                for path in (root.parent, root):
                    descriptor = os.open(path, os.O_DIRECTORY)
                    try:
                        with self.assertRaises(BlockingIOError):
                            fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    finally:
                        os.close(descriptor)

            with patch.object(os, "rename", install):
                records.create_registry(root, DEFINITION | {"stages": DEFINITION["stages"][:1]})

    def test_example(self):
        with tempfile.TemporaryDirectory() as directory:
            copy = Path(directory) / "example"
            subprocess.run([sys.executable, "-I", "-B", RESEARCH / "generate_experiments.py", copy],
                           check=True)
            expected = snapshot(RESEARCH / "example")
            self.assertEqual(snapshot(copy), expected)
            self.assertLess(max(map(len, expected.values())), 1024**2)
            self.assertLess(sum(map(len, expected.values())), 5 * 1024**2)
            root, private = copy / "registry", copy / "private"
            tree = records.lineage(root)
            self.assertTrue(tree["registry"]["synthetic"])
            self.assertEqual(tree["registry"]["stages"], [
                {"name": "screen", "hidden": False}, {"name": "validation", "hidden": False},
                {"name": "holdout", "hidden": True},
            ])
            experiments = tree["experiments"]
            self.assertGreaterEqual(len(experiments), 14)
            self.assertGreaterEqual(len({item["root"] for item in experiments}), 3)
            self.assertEqual({item["state"] for item in experiments}, {
                "registered", "screen_passed", "screen_failed", "validation_passed", "validation_failed",
                "holdout_failed", "confirmed",
            })
            registrations = [entry["registration"] for entry in experiments]
            self.assertTrue(all(reg["parameters"].keys() == {"SYNTH"} for reg in registrations))
            self.assertTrue(any(reg["relation"] == "control" for reg in registrations))
            roots = {entry["id"]: entry["root"] for entry in experiments}
            self.assertTrue(any(roots[ref] != entry["root"] for entry in experiments
                                for ref in entry["registration"]["references"]))
            self.assertTrue(any("diagnostic" in run for entry in experiments
                                for stage in entry["stages"].values() for run in stage.get("runs", [])))
            fills = set()
            for entry in experiments:
                name = entry["id"]
                self.assertEqual(records.read_experiment(root, name), entry)
                self.assertEqual(records.state(root, name), entry["state"])
                for stage, result in entry["stages"].items():
                    self.assertEqual(records.read_stage(root, name, stage), result)
                    path = private / name / "stages" / stage / "result.json"
                    self.assertEqual(records.read_stage(root, name, stage, private=private),
                                     json.loads(path.read_bytes()) if path.exists() else result)
                    if not result.get("metrics"):
                        continue
                    metrics = result["metrics"]
                    self.assertRegex(metrics["net"], r"^-?\d+\.\d{2}$")
                    for key in ("net", "fills"):
                        total = sum(Decimal(run["metrics"][key]) for run in result["runs"])
                        self.assertEqual(total, Decimal(metrics[key]))
                        if result["comparison"]:
                            parent = int(entry["registration"]["parent"][1:]) - 1
                            prior = experiments[parent]["stages"][stage]["metrics"][key]
                            self.assertEqual(total - Decimal(prior),
                                             Decimal(result["comparison"]["differences"][key]))
                    fills.add(metrics["fills"])
            self.assertGreater(len(fills), 1)

    def test_tree_500(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "registry.json").write_bytes(examples("Registry")[0])
            for index in range(500):
                folder = root / f"E{index + 1:04d}"
                stage = folder / "stages/screen"
                (stage / "runs/r1").mkdir(parents=True)
                (folder / "source.tar").write_bytes(SOURCE)
                (folder / "strategy.wasm").write_bytes(MODULE)
                for path, content in FILES.items():
                    (stage / path).write_bytes(content)
                registration = json.loads(examples("Registration")[0])
                result = json.loads(examples("Result")[0])
                if index % 20:
                    registration.update(relation="improvement", parent=f"E{index:04d}", references=["E0001"])
                    result["comparison"] = {"scope": [{"child": "r1", "parent": "r1"}],
                                            "differences": {"orders": "0"}, "engine_changed": False,
                                            "rules_changed": False}
                data = encode(registration)
                result["registration_sha256"] = digest(data)
                (folder / "registration.json").write_bytes(data)
                (stage / "result.json").write_bytes(encode(result))
            start = time.perf_counter()
            response = command("tree", root, "--json")
            elapsed = time.perf_counter() - start
            print(f"tree --json (500 experiments, 25 lines): {elapsed:.3f} s", file=sys.stderr)
            self.assertEqual(response.returncode, 0, response.stderr)
            entries = json.loads(response.stdout)["experiments"]
            self.assertEqual(len(entries), 500)
            for index, entry in enumerate(entries):
                self.assertEqual(entry["id"], f"E{index + 1:04d}")
                self.assertEqual(entry["root"], f"E{index - index % 20 + 1:04d}")
                self.assertEqual(entry["state"], "screen_passed")
                self.assertEqual(entry["headline"], "0")
                self.assertEqual(entry["difference"], "0" if index % 20 else None)
                self.assertEqual(entry["registration"]["parent"], f"E{index:04d}" if index % 20 else None)
                self.assertEqual(entry["registration"]["references"], ["E0001"] if index % 20 else [])
            self.assertLess(elapsed, 2)
            records.check(root)


class RegistryTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.base = Path(temporary.name)
        self.root = self.base / "registry"
        self.private = self.base / "private"
        self.assertEqual(records.create_registry(self.root, DEFINITION, private=self.private), REGISTRY_ID)
        self.assertEqual(self.register(), "E0001")

    def register(self, **changes):
        return records.register_experiment(self.root, PREDICTION | changes, SOURCE, MODULE)

    def result(self, number="E0001", failed=False):
        result = json.loads(examples("Result")[int(failed)])
        result.pop("test_number", None)
        result["registration_sha256"] = digest((self.root / number / "registration.json").read_bytes())
        return result

    def publish(self, number="E0001", stage="screen", *args, **kwargs):
        return records.publish_stage(self.root, REGISTRY_ID, number, stage, *args, **kwargs)

    def assert_private_error(self, operation, *args, **kwargs):
        with self.assertRaisesRegex(ValueError, "^invalid private record$") as raised:
            operation(*args, **kwargs)
        self.assertIsNone(raised.exception.__context__)
        self.assertIsNone(raised.exception.__cause__)

    def test_invalid_encoding_and_escaped_output(self):
        path = self.root / "E0001/registration.json"
        original = path.read_bytes()
        for data in (b"\xef\xbb\xbf" + original, original[:-1], original + b"{}\n", b'{"\xff": 1}\n',
                     original.replace(b'"tag":', b'"tag":"dup","tag":'),
                     original.replace(b'"tag"', b'"\\u0000"'), original.replace(b'"x"', b'"\\udfff"'),
                     original.replace(b'"scratch_runs":0', b'"scratch_runs":0.0'),
                     original.replace(b'"scratch_runs":0', b'"scratch_runs":NaN')):
            path.write_bytes(data)
            with self.assertRaisesRegex(ValueError, "registration.json"):
                records.check(self.root)
        path.write_bytes(original)
        change = "line\nbreak\r\x1b\x7f\x85\u2028\u2029\u202e\u2066\u061c\u200f"
        self.register(change=change)
        output = command("tree", self.root, "--json")
        self.assertEqual(json.loads(output.stdout)["experiments"][1]["registration"]["change"], change)
        text = command("tree", self.root)
        self.assertIn(b"line\\nbreak", text.stdout)
        wrong = self.root / ("wrong" + change)
        wrong.touch()
        error = command("check", self.root)
        self.assertEqual(error.returncode, 1)
        self.assertIn(b"wrong", error.stderr)
        usage = command("check", self.root, change)
        self.assertEqual(usage.returncode, 2)
        for stream in (text.stdout, output.stdout, error.stderr, usage.stderr):
            for character in change.split("break")[1]:
                self.assertNotIn(character.encode(), stream)

    def test_files_and_order(self):
        folder = self.root / "E0001"
        self.publish(result=self.result(), files=FILES)
        stage = folder / "stages/screen"
        for path in (folder / "source.tar", folder / "strategy.wasm", stage / "rules.json",
                     stage / "runs/r1/summary.json", stage / "runs/r1/session.jsonl"):
            original = path.read_bytes()
            path.write_bytes(b"broken")
            with self.assertRaisesRegex(ValueError, path.name):
                records.check(self.root)
            self.assertEqual(records.state(self.root, "E0001"), "screen_passed")
            path.write_bytes(original)
        path = folder / "registration.json"
        path.write_bytes(b" " + path.read_bytes())
        with self.assertRaisesRegex(ValueError, "registration_sha256"):
            records.lineage(self.root)
        path.write_bytes(path.read_bytes()[1:])
        (folder / "source.tar").unlink()
        (self.root / "E0003").mkdir()
        with self.assertRaisesRegex(ValueError, "source.tar"):
            records.check(self.root)
        with self.assertRaisesRegex(ValueError, "E0002"):
            records.lineage(self.root)
        (self.root / "registry.json").write_text("{}\n")
        with self.assertRaisesRegex(ValueError, "registry.json.*schema_version"):
            records.check(self.root)

    def test_operations_open_only_the_installed_records_they_need(self):
        original = os.open

        @contextmanager
        def reads(*allowed):
            installed = {path.stat().st_ino: path for path in self.base.rglob("*") if path.is_file()}
            opened = []

            def observe(*args, **kwargs):
                descriptor = original(*args, **kwargs)
                path = installed.get(os.fstat(descriptor).st_ino)
                if path:
                    opened.append(path)
                return descriptor

            with patch.object(os, "open", observe):
                yield
            self.assertCountEqual(opened, allowed or installed.values())

        self.publish(result=self.result(), files=FILES)
        later = self.result()
        later["started_at"] = later["finished_at"]
        self.publish("E0001", "holdout", later, FILES, private=self.private)
        definition = self.root / "registry.json"
        marker = self.private / "registry.json"
        with reads(definition):
            child = self.register(parent="E0001", relation="control")
        prediction = self.root / child / "registration.json"
        result = self.result(child)
        result["comparison"] = {"scope": [{"child": "r1", "parent": "r1"}],
                                "differences": {"orders": "0"}, "rules_changed": False,
                                "engine_changed": False}
        parent_screen = self.root / "E0001/stages/screen/result.json"
        with reads(definition, prediction, parent_screen):
            self.publish(child, "screen", result, FILES)
        screen = self.root / child / "stages/screen/result.json"
        with reads(definition, screen):
            records.write_conclusion(self.root, child, CONCLUSION)
        result["started_at"] = result["finished_at"]
        parent = self.root / "E0001/registration.json"
        inputs = (definition, marker, prediction, screen, self.root / "E0001/stages/holdout/result.json",
                  self.private / "E0001/stages/holdout/result.json")
        with reads(*inputs, parent):
            self.publish(child, "holdout", result, FILES, private=self.private)
        public = self.root / child / "stages/holdout/result.json"
        private = self.private / child / "stages/holdout/result.json"
        with reads(definition, marker, public, private):
            self.assertEqual(self.publish(child, "holdout", private=self.private)[0], "already_public")
        self.register()
        with reads(definition, marker):
            self.assertIsNone(records.pending_publication(self.root, private=self.private))
        with reads(definition, prediction, screen, parent_screen):
            records.read_stage(self.root, child, "screen")
        with reads(definition, marker, prediction, screen, parent_screen):
            records.read_stage(self.root, child, "screen", private=self.private)
        with reads(definition, prediction, screen, public):
            records.read_stage(self.root, child, "holdout")
        with reads(*inputs, public, private):
            records.read_stage(self.root, child, "holdout", private=self.private)
        with reads(definition, prediction, screen, public, parent_screen, parent, self.root / child / "conclusion.json"):
            records.read_experiment(self.root, child)
        with reads(definition, prediction, screen, public, parent_screen):
            self.assertEqual(records.state(self.root, child), "confirmed")
        shutil.rmtree(public.parent)
        with reads(*inputs, private):
            self.assertEqual(records.pending_publication(self.root, private=self.private), (child, "holdout"))
        with reads(*inputs, parent, private):
            self.assertEqual(self.publish(child, "holdout", private=self.private)[0], "recovered")
        with reads():
            records.check(self.root, private=self.private)

    def test_limits_and_unsafe_entries(self):
        folder = self.root / "E0001"
        for name, kind in (("source.tar", "source.tar"), ("strategy.wasm", "strategy.wasm"),
                           ("registration.json", "Registration")):
            path = folder / name
            data = path.read_bytes()
            os.truncate(path, records.LIMITS[kind] + 1)
            with self.assertRaisesRegex(ValueError, f"{name}.*large"):
                records.check(self.root)
            path.write_bytes(data)
        with self.assertRaisesRegex(ValueError, "engine.log.*large"):
            self.publish(result=self.result(), files=FILES | {"runs/r1/engine.log": io.BytesIO(b"x" * (1024**2 + 1))})
        for name in ("registration.json", "source.tar", "stages"):
            path = folder / name
            moved = self.base / name
            path.rename(moved)
            path.symlink_to(moved)
            with self.assertRaisesRegex(ValueError, name):
                records.check(self.root)
            path.unlink()
            moved.rename(path)
        (folder / "source.tar").unlink()
        os.mkfifo(folder / "source.tar")
        with self.assertRaisesRegex(ValueError, "source.tar"):
            records.check(self.root)

    def test_registration_and_stage_order(self):
        for changes, field in (
            ({"parent": "E0001"}, "parent"), ({"relation": "control"}, "relation"),
            ({"relation": "improvement", "parent": "E0002"}, "parent"),
            ({"references": ["E0001", "E0001"]}, "references"), ({"references": ["E0003"]}, "references"),
            ({"parameters": {}}, "parameters"), ({"origin": {"client": "toy"}}, "session_id"),
            ({"targets": {"idle": PREDICTION["targets"]["idle"] | {"metric": "unknown"}}}, "metric"),
            ({"origin": PREDICTION["origin"] | {"date": 0}}, "date"),
        ):
            with self.subTest(changes=changes), self.assertRaisesRegex(ValueError, field):
                self.register(**changes)
        with self.assertRaisesRegex(ValueError, "written_at"):
            records.write_conclusion(self.root, "E0001", CONCLUSION)
        self.assert_private_error(self.publish, stage="holdout", result=self.result(failed=True),
                                  files=FAILED_FILES, private=self.private)
        with self.assertRaisesRegex(ValueError, "registry_id"):
            records.publish_stage(self.root, "0" * 32, "E0001", "screen", self.result(), FILES)
        self.publish(result=self.result(failed=True), files=FAILED_FILES)
        self.assert_private_error(self.publish, stage="holdout", result=self.result(failed=True),
                                  files=FAILED_FILES, private=self.private)
        for changes in ({}, {"references": ["E0001"]}):
            with self.assertRaisesRegex(ValueError, "written_at|references"):
                records.write_conclusion(self.root, "E0001", CONCLUSION | changes)
        self.assertEqual(self.publish(result={"invalid": True})[0], "already_public")

    def test_result_invariants(self):
        result = self.result()
        run, = result["runs"]
        criterion, = result["criteria"]
        for changes, field in (
            ({"reason": "unexpected"}, "reason"), ({"verdict": "fail"}, "reason"),
            ({"test_number": 1}, "test_number"), ({"started_at": "2000-01-03T09:00:00Z"}, "started_at"),
            ({"finished_at": "2000-01-03T10:00:59Z"}, "finished_at"),
            ({"period": result["period"] | {"last_day": "1999-01-01"}}, "last_day"),
            ({"units": {"orders": "other"}}, "units"), ({"metrics": {"other": "0"}}, "metrics"),
            ({"target_outcomes": {"idle": "missed"}}, "target_outcomes"),
            ({"criteria": [criterion | {"outcome": "fail"}]}, "outcome"),
            ({"criteria": [criterion | {"value": "1"}]}, "value"),
            ({"runs": []}, "runs"), ({"runs": [run, run]}, "id"),
            ({"runs": [run, run | {"id": "r3"}]}, "duplicate coin"),
        ):
            with self.subTest(changes=changes), self.assertRaisesRegex(ValueError, field):
                self.publish(result=result | changes, files=FILES)
        for field, value in (
            ("day", "2000-01-02"), ("coin", "unknown"), ("id", "../run"),
            ("order_latency_ms", 9223372036855), ("exit_status", 4), ("stop_reason", "time_limit"),
            ("recordings", []), ("recordings", run["recordings"] * 2), ("diagnostic", "extra"),
            ("account_interval_ms", 0), ("account_interval_ms", 7), ("metrics", {"other": "0"}),
        ):
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "result.json"):
                self.publish(result=result | {"runs": [run | {field: value}]}, files=FILES)
        for field, value in (("maker_fee_bps", "-10000.0001"), ("maker_fee_bps", "0.00001"),
                             ("min_notional", "92233720368.54775808"), ("min_notional", "-0.1"),
                             ("min_notional", "0.000000001"), ("fill_model", "l2_queue"),
                             ("jump_share", "0.5")):
            settings = result["settings"] | {field: value}
            with self.subTest(settings=settings), self.assertRaisesRegex(ValueError, "settings"):
                self.publish(result=result | {"settings": settings}, files=FILES)
        self.assertEqual(records.state(self.root, "E0001"), "registered")

    def test_encoded_evaluator_limit(self):
        self.publish(result=self.result(), files=FILES)
        path = self.root / "E0001/stages/screen/result.json"
        data = path.read_bytes().replace(b'"evaluator":{}', b'"eval\\u0075ator":{' + b" " * 65534 + b"}")
        path.write_bytes(data)
        records.check(self.root)
        path.write_bytes(data.replace(b"   ", b"    ", 1))
        with self.assertRaisesRegex(ValueError, "evaluator"):
            records.lineage(self.root)

    def test_queue_and_canonical_parameters(self):
        result = self.result()
        result["settings"].update(fill_model="l2_queue", jump_share="0.200")
        queue = {"jump_share": "0.2", "cancel_placement": "back"}
        summary = json.loads(SUMMARY) | queue | {"fill_model": "l2_queue", "strategy": {"tag": "X"}}
        start, end = map(json.loads, SESSION.splitlines())
        start["sim"].update(model="l2_queue", cancel_placement="back", jump_share="0.2")
        start["strategy"] = summary["strategy"]
        files = FILES | {"runs/r1/summary.json": encode(summary),
                         "runs/r1/session.jsonl": encode(start) + encode(end)}
        for bad in ("-0.1", "1.1", "0.000000001"):
            invalid = result | {"settings": result["settings"] | {"jump_share": bad}}
            with self.assertRaisesRegex(ValueError, "jump_share"):
                self.publish(result=invalid, files=files)
        self.publish(result=result, files=files)
        records.check(self.root)

    def test_engine_evidence(self):
        for path, data in (
            ("summary.json", SUMMARY.replace(b'"files":1', b'"files":2')),
            ("summary.json", SUMMARY.replace(b'"10.00"', b'"10"')),
            ("summary.json", SUMMARY.replace(b'"toy"', b'"another"')),
            ("summary.json", SUMMARY.replace(b'"tag":"x"', b'"tag":"z"')),
            ("session.jsonl", SESSION.splitlines(keepends=True)[0]),
            ("session.jsonl", SESSION.replace(b'"order_latency_ns":"0"', b'"order_latency_ns":"1"')),
            ("session.jsonl", SESSION.replace(b'"module_sha256":"2', b'"module_sha256":"3')),
            ("session.jsonl", SESSION.replace(b'"one.hlrec', b'"two.hlrec')),
            ("account.csv", ACCOUNT.replace(b"4800000", b"4800001")),
            ("engine.log", b"\xff"), ("extra", b""),
        ):
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.publish(result=self.result(), files=FILES | {f"runs/r1/{path}": data})
        rules = RULES.replace(b"SYNTH", b"OTHER")
        with self.assertRaisesRegex(ValueError, "rules.json"):
            self.publish(result=self.result() | {"rules_sha256": digest(rules)}, files=FILES | {"rules.json": rules})
        with self.assertRaisesRegex(ValueError, "diagnostic"):
            self.publish(result=self.result(failed=True), files={"runs/r2/engine.log": LOG})
        for key in FILES.keys() - {"runs/r1/session.jsonl"}:
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, Path(key).name):
                self.publish(result=self.result(), files={name: data for name, data in FILES.items() if name != key})

    def test_stopped_and_mixed_runs(self):
        failed = self.result(failed=True)
        bad_run = failed["runs"][0]
        for changes in ({"verdict": "pass"}, {"metrics": {"orders": "0"}},
                        {"criteria": self.result()["criteria"]}, {"target_outcomes": {"idle": "met"}},
                        {"runs": [bad_run | {"metrics": {"orders": "0"}}]}):
            with self.assertRaises(ValueError):
                self.publish(result=failed | changes, files=FAILED_FILES)
        stopped = deepcopy(failed)
        del stopped["runs"][0]["exit_status"]
        with self.assertRaises(ValueError):
            self.publish(result=stopped)
        stopped["runs"][0]["stop_reason"] = "output_limit"
        with self.assertRaisesRegex(ValueError, "engine.log"):
            self.publish(result=stopped, files=FAILED_FILES)
        self.publish(result=stopped)
        self.assertEqual(os.listdir(self.root / "E0001/stages/screen"), ["result.json"])
        number = self.register(parent="E0001", relation="control")
        mixed = self.result(number, failed=True)
        mixed["period"]["first_day"] = "2000-01-01"
        mixed["runs"].insert(0, self.result()["runs"][0])
        mixed["rules_sha256"] = digest(RULES)
        self.publish(number, result=mixed, files=FILES | FAILED_FILES)
        self.assertEqual(records.read_run(self.root, number, "screen", "r1")["metrics"], {"orders": "0"})
        records.check(self.root)

    def test_comparison_scope_and_outcomes(self):
        parent = self.result()
        first = parent["runs"][0]
        parent["runs"].append(first | {"id": "slow", "order_latency_ms": 5})
        slow = {"runs/slow/engine.log": LOG, "runs/slow/account.csv": ACCOUNT,
                "runs/slow/summary.json": encode(json.loads(SUMMARY) | {"order_latency_ms": 5})}
        self.publish(result=parent, files=FILES | slow)
        bound = "0." + "0" * 50 + "1"
        target = {"metric": "orders", "basis": "difference", "comparator": "ge", "threshold": bound}
        child = self.register(parent="E0001", relation="improvement", targets={"gain": target})
        result = self.result(child)
        result["engine"]["sha256"] = "b" * 64
        result["rules_sha256"] = digest(RULES + b"\n")
        result["settings"]["maker_fee_bps"] = "0.00"
        result["target_outcomes"] = {"gain": "met"}
        result["runs"] = [parent["runs"][1], first | {"id": "fast"}]
        comparison = {
            "scope": [{"child": "slow", "parent": "slow"}, {"child": "fast", "parent": "r1"}],
            "differences": {"orders": bound}, "engine_changed": True, "rules_changed": True,
        }
        for changes in (None, {"engine_changed": False}, {"rules_changed": False}, {"scope": []},
                        {"scope": comparison["scope"][::-1]}, {"differences": {}},
                        {"differences": {"orders": "0"}}, {"differences": {"unknown": "0"}}):
            result["comparison"] = comparison | changes if changes is not None else None
            with self.assertRaisesRegex(ValueError, "comparison|target_outcomes"):
                self.publish(child, result=result)
        result["comparison"] = comparison
        files = {path.replace("/r1/", "/fast/"): data.replace(b'"maker_fee_bps":"0"', b'"maker_fee_bps":"0.00"')
                 if path.endswith("summary.json") else data for path, data in (FILES | slow).items()}
        files["rules.json"] += b"\n"
        self.publish(child, result=result, files=files)
        self.assertEqual(records.read_experiment(self.root, child)["difference"], bound)
        sibling = self.register(parent="E0001", relation="control", targets={"gain": target})
        result = self.result(sibling)
        result["runs"][0]["recordings"][0]["sha256"] = "f" * 64
        result["target_outcomes"] = {"gain": "unmeasured"}
        result["comparison"] = {"scope": [], "differences": {"orders": "0"},
                                "engine_changed": False, "rules_changed": False}
        with self.assertRaisesRegex(ValueError, "differences"):
            self.publish(sibling, result=result)
        result["comparison"]["differences"] = {}
        self.publish(sibling, result=result, files={key: value for key, value in FILES.items()
                                                  if not key.endswith("session.jsonl")})
        entry = records.read_experiment(self.root, sibling)
        self.assertEqual((entry["headline"], entry["difference"]), ("0", None))

    def test_late_parent_does_not_change_comparison(self):
        child = self.register(parent="E0001", relation="control")
        self.publish(child, result=self.result(child), files=FILES)
        self.publish(result=self.result(), files=FILES)
        records.check(self.root)
        (self.root / "E0001/stages/screen/result.json").write_bytes(b"broken")
        self.assertIsNone(records.read_stage(self.root, child, "screen")["comparison"])
        self.assertIsNone(records.read_experiment(self.root, child)["difference"])

    def test_single_stage_checks_its_bindings(self):
        self.publish(result=self.result(), files=FILES)
        self.publish("E0001", "holdout", self.result(failed=True), FAILED_FILES, private=self.private)
        key = self.root, "E0001", "holdout"
        path = self.private / "E0001/stages/holdout/result.json"
        full = json.loads(path.read_bytes())
        for change in ({"registration_sha256": "0" * 64}, {"started_at": "2000-01-03T10:01:00Z"},
                       {"test_number": 2}, {"finished_at": "2000-01-11T10:00:00Z"}):
            with self.subTest(change=change):
                path.write_bytes(encode(full | change))
                self.assert_private_error(records.read_stage, *key, private=self.private)
        public = self.root / "E0001/stages/holdout/result.json"
        projection = json.loads(public.read_bytes())
        for change in ({"test_number": 0}, {"finished_at": "2000-01-03T10:01:00Z"}):
            public.write_bytes(encode(projection | change))
            with self.assertRaises(ValueError):
                records.read_stage(*key)
        shutil.rmtree(public.parent)
        for change in ({"registration_sha256": "0" * 64}, {"test_number": 2}):
            path.write_bytes(encode(full | change))
            self.assert_private_error(records.pending_publication, self.root, private=self.private)
        path.write_bytes(encode(full))
        self.assertEqual(records.read_stage(*key, private=self.private), full)
        self.assertEqual(records.state(self.root, "E0001"), "screen_passed")

    def test_pending_rejects_mismatched_trees(self):
        second = self.register()
        for name in ("E0001", second):
            self.publish(name, "screen", self.result(name), FILES)
            self.publish(name, "holdout", self.result(name, failed=True), FAILED_FILES, private=self.private)

        def reject():
            for read in (records.check, records.pending_publication):
                self.assert_private_error(read, self.root, private=self.private)

        for extra in ("E0003", "E0001/extra", "E0001/stages/screen"):
            path = self.private / extra
            path.mkdir()
            reject()
            path.rmdir()
        stage = self.private / "E0001/stages/holdout"
        stage.rename(self.base / "saved")
        reject()
        stage.symlink_to(self.base / "saved")
        reject()
        stage.unlink()
        (self.base / "saved").rename(stage)
        for name in ("E0001", second):
            shutil.rmtree(self.root / name / "stages/holdout")
        reject()

    def test_hidden_ordinals_and_pending_recovery(self):
        root, private = self.base / "second", self.base / "secret"
        stages = [{"name": name, "hidden": True} for name in ("red", "blue")]
        records.create_registry(root, DEFINITION | {"stages": stages}, private=private)
        parent = records.register_experiment(root, PREDICTION, SOURCE, MODULE)
        child = records.register_experiment(root, PREDICTION | {"parent": parent, "relation": "control"},
                                            SOURCE, MODULE)
        other = records.register_experiment(root, PREDICTION | {"references": [child]}, SOURCE, MODULE)

        def publish(number, name, **changes):
            result = self.result() | changes
            result["registration_sha256"] = digest((root / number / "registration.json").read_bytes())
            result["started_at"] = result["finished_at"]
            return records.publish_stage(root, REGISTRY_ID, number, name, result, FILES, private=private)

        self.assertEqual(publish(child, "red")[1]["test_number"], 1)
        shutil.rmtree(root / child / "stages/red")
        before = snapshot(root), snapshot(private)
        self.assertEqual(records.check(root, private=private), [(child, "red")])
        self.assertEqual(records.state(root, child), "registered")
        self.assertEqual((snapshot(root), snapshot(private)), before)
        self.assertEqual(publish(parent, "red")[1]["test_number"], 2)
        self.assertEqual(records.state(root, child), "red_passed")
        self.assertEqual(publish(child, "blue", verdict="fail", reason="No gain.")[1]["test_number"], 3)
        self.assertEqual(publish(other, "red")[1]["test_number"], 1)
        new_period = {"first_day": "2000-01-01", "last_day": "2000-01-02"}
        self.assertEqual(publish(parent, "blue", period=new_period)[1]["test_number"], 1)
        self.assertEqual(records.state(root, parent), "confirmed")
        self.assertIsNone(records.read_experiment(root, child)["headline_stage"])
        path = root / child / "stages/blue/result.json"
        projection = json.loads(path.read_bytes())
        for data in (b" " + encode(projection), encode(projection | {"test_number": 2}),
                     encode(projection | {"test_number": 4}), encode(projection | {"reason": "extra"})):
            path.write_bytes(data)
            with self.assertRaisesRegex(ValueError, "result.json"):
                records.check(root)
        path.write_bytes(encode(projection | {"verdict": "pass"}))
        self.assert_private_error(records.check, root, private=private)
        shutil.rmtree(path.parent)
        status, recovered = publish(child, "blue", verdict="pass", invalid=True)
        self.assertEqual((status, recovered), ("recovered", projection))
        shutil.rmtree(private / child / "stages/blue")
        self.assert_private_error(records.check, root, private=private)
        self.assert_private_error(publish, child, "blue")
        records.check(root)

    def test_pair_identity_and_paths(self):
        link = self.base / "link"
        link.symlink_to(self.private)
        for directory in (self.root, self.root / "E0001", self.base, link, self.private / "missing"):
            self.assert_private_error(records.check, self.root, private=directory)
        self.assert_private_error(records.create_registry, self.private / "nested", DEFINITION,
                                  private=self.private)
        self.assert_private_error(records.create_registry, self.base / "shared", DEFINITION,
                                  private=self.base / "shared")
        self.private.chmod(0o755)
        self.assert_private_error(records.check, self.root, private=self.private)
        self.private.chmod(0o700)
        marker = self.private / "registry.json"
        marker.write_bytes(encode({"schema_version": 1, "registry_id": "a" * 32}))
        self.assert_private_error(records.check, self.root, private=self.private)
        self.assert_private_error(self.publish, result=self.result(), files=FILES, private=self.private)
        shutil.rmtree(self.private)
        self.assert_private_error(records.check, self.root, private=self.private)
        with self.assertRaises(ValueError):
            records.create_registry(self.root, DEFINITION, private=self.private)
        self.assertFalse(self.private.exists())
        records.check(self.root)

    def test_private_values_and_paths(self):
        self.publish(result=self.result(), files=FILES)
        result = self.result()
        other = self.base / "other"
        shutil.copytree(self.root, other / "registry")
        shutil.copytree(self.private, other / "private")
        mark = "51973"
        metric = "m" + mark
        for directory, tag in ((self.base, mark), (other, "862")):
            root, secret = directory / "registry", directory / "private"
            rules = RULES.replace(b'"17"', encode(tag).strip())
            summary = SUMMARY.replace(b'"17"', encode(tag).strip()).replace(b'"x"', encode(tag).strip())
            session = SESSION.replace(b'"17"', encode(tag).strip()).replace(b'"x"', encode(tag).strip())
            session = session.replace(b"one.hlrec", f"r{tag}.hlrec".encode())
            session = session.replace(b"2" * 40, tag.ljust(40, "2").encode())
            run = deepcopy(result["runs"][0])
            run["recordings"][0]["name"] = f"r{tag}.hlrec.zst"
            run["recordings"][0]["sha256"] = tag.ljust(64, "0")
            session = session.replace(result["runs"][0]["recordings"][0]["sha256"].encode(),
                                      run["recordings"][0]["sha256"].encode())
            key = "m" + tag
            run.update(id=key, metrics={key: tag}, order_latency_ms=int(tag))
            start, end = map(json.loads, session.splitlines())
            start["sim"]["order_latency_ns"] = str(int(tag) * 1_000_000)
            hidden = self.result() | {
                "verdict": "fail", "reason": key, "started_at": "2000-01-03T10:01:01Z",
                "finished_at": "2000-01-03T10:02:00Z", "metrics": {key: tag},
                "units": {key: key}, "runs": [run], "target_outcomes": {"idle": "unmeasured"},
                "criteria": [{"metric": key, "value": tag, "threshold": tag,
                              "comparator": "lt", "outcome": "fail"}],
                "engine": {"commit": start["commit"], "dirty": False, "sha256": tag.ljust(64, "0")},
                "rules_sha256": digest(rules), "evaluator": {key: [key, int(tag), {tag: True}]},
            }
            files = {"rules.json": rules, f"runs/{key}/engine.log": tag.encode(),
                     f"runs/{key}/account.csv": ACCOUNT.replace(b",99,", f",{tag},".encode()),
                     f"runs/{key}/summary.json": encode(json.loads(summary) | {"order_latency_ms": int(tag)}),
                     f"runs/{key}/session.jsonl": encode(start) + encode(end)}
            status, projection = records.publish_stage(root, REGISTRY_ID, "E0001", "holdout", hidden,
                                                       files, private=secret)
            self.assertEqual(status, "new")
            self.assertEqual(list(projection), list(records.FIELDS["Public result"]))
            self.assertNotIn(tag, str(projection))
            self.assertEqual(records.check(root, private=secret), [])
        self.assertEqual(snapshot(self.root), snapshot(other / "registry"))
        self.assertNotIn(mark, repr(snapshot(self.root)))
        self.assertNotIn(mark, repr(records.lineage(self.root)))
        self.assert_private_error(records.read_run, self.root, "E0001", "holdout", "missing",
                                  private=self.private)
        with self.assertRaisesRegex(ValueError, "no such public run"):
            records.read_run(self.root, "E0001", "holdout", metric)
        stage = self.private / "E0001/stages/holdout"
        self.assertIn(mark, repr(snapshot(stage)))
        value = json.loads((stage / "result.json").read_bytes())
        self.assertEqual(records.read_stage(self.root, "E0001", "holdout", private=self.private), value)
        (stage / "result.json").write_bytes(b"{" + mark.encode())
        for args in (("check", self.root), ("tree", self.root), ("tree", self.root, "--json")):
            output = command(*args)
            self.assertEqual(output.returncode, 0)
            self.assertNotIn(mark.encode(), output.stdout + output.stderr)
        self.assert_private_error(records.check, self.root, private=self.private)
        (stage / "result.json").write_bytes(encode(value))
        for path in list(stage.rglob("*")):
            changed = path.with_name(mark + path.name)
            path.rename(changed)
            self.assert_private_error(records.check, self.root, private=self.private)
            changed.rename(path)

    def test_private_errors_mask_every_field(self):
        self.publish(result=self.result(), files=FILES)
        number = self.register(relation="control", parent="E0001")
        parent = self.result()
        parent["started_at"] = parent["finished_at"]
        self.publish("E0001", "holdout", parent, FILES, private=self.private)
        result = self.result(number)
        result["started_at"] = result["finished_at"]
        result["comparison"] = {"scope": [{"child": "r1", "parent": "r1"}],
                                "differences": {"orders": "0"}, "rules_changed": False,
                                "engine_changed": False}
        self.publish(number, result=result, files=FILES)
        mark = "private_marker"
        seen = set()

        def corrupt(value):
            if isinstance(value, dict):
                for key, item in value.items():
                    seen.add(key)
                    value[key] = {mark: [mark, 2**53]}
                    yield key
                    value[key] = item
                    yield from corrupt(item)
            if isinstance(value, list):
                for item in value:
                    yield from corrupt(item)

        failed = self.result(number, failed=True)
        stopped = deepcopy(failed)
        del stopped["runs"][0]["exit_status"]
        stopped["runs"][0]["stop_reason"] = "memory_limit"
        queued = deepcopy(result)
        queued["settings"].update(fill_model="l2_queue", jump_share="1")
        for data, files in ((failed, FAILED_FILES), (stopped, {}), (queued, FILES), (result, FILES)):
            for field in corrupt(data):
                with self.subTest(field=field):
                    self.assert_private_error(self.publish, number, "holdout", data, files, private=self.private)
        for kind in ("Result", "Period", "Criterion", "Comparison", "Pair", "Engine",
                     "Settings", "Run", "Recording"):
            self.assertFalse(records.FIELDS[kind].keys() - {"test_number"} - seen, kind)
        self.assertNotIn(mark, repr(snapshot(self.root)))
        self.assertNotIn(mark, repr(records.lineage(self.root)))
        self.assertFalse((self.private / number / "stages/holdout").exists())

    def test_round_trip(self):
        self.assertEqual(records.state(self.root, "E0001"), "registered")
        self.assertEqual(self.publish(result=self.result(), files=FILES), ("new", self.result()))
        self.assertEqual(records.state(self.root, "E0001"), "screen_passed")
        records.write_conclusion(self.root, "E0001", CONCLUSION)
        status, projection = self.publish("E0001", "holdout", self.result(failed=True),
                                          FAILED_FILES, private=self.private)
        self.assertEqual((status, projection), ("new", json.loads(examples("Public result")[0])))
        self.assertEqual(self.publish(stage="holdout", private=self.private),
                         ("already_public", projection))
        self.assertEqual(records.check(self.root, private=self.private), [])
        entry = records.read_experiment(self.root, "E0001")
        self.assertEqual(entry["stages"]["holdout"], projection)
        self.assertEqual(entry["conclusion"], CONCLUSION)
        self.assertEqual(entry["state"], "holdout_failed")
        self.assertEqual((entry["headline_stage"], entry["headline"], entry["difference"]),
                         ("screen", "0", None))
        self.assertEqual(records.read_run(self.root, "E0001", "holdout", "r2",
                                          private=self.private)["exit_status"], 3)
        output = subprocess.check_output([sys.executable, "-I", "-B", COMMAND, "tree", self.root, "--json"])
        self.assertEqual(json.loads(output), {"registry": records.read_registry(self.root),
                                             "experiments": [entry]})

    def test_concurrent_registrations_and_publishers(self):
        ids = race(lambda index: self.register(hypothesis=f"Prediction {index}"))
        self.assertEqual(sorted(ids), ["E0002", "E0003"])
        self.assertEqual({records.read_experiment(self.root, number)["registration"]["hypothesis"]
                          for number in ids}, {"Prediction 0", "Prediction 1"})
        answers = dict(race(lambda index: self.publish(
            result=self.result() | {"evaluator": {"batch": index}}, files=FILES)))
        self.assertEqual(answers["new"], answers["already_public"])
        passed = self.result()
        passed["started_at"] = passed["finished_at"]
        answers = dict(race(lambda index: self.publish(
            "E0001", "holdout", self.result(failed=True) if index else passed,
            FAILED_FILES if index else FILES, private=self.private)))
        self.assertEqual(answers["new"], answers["already_public"])
        full = records.read_stage(self.root, "E0001", "holdout", private=self.private)
        self.assertEqual(full["verdict"], answers["new"]["verdict"])
        self.assertEqual(records.check(self.root, private=self.private), [])

    def test_concurrent_siblings_share_an_ordinal_sequence(self):
        second = self.register(parent="E0001", relation="control")
        for number in (second, "E0001"):
            self.publish(number, result=self.result(number), files=FILES)

        def hidden(index):
            number = ("E0001", second)[index]
            result = self.result(number, failed=index)
            result["period"] = {"first_day": "2000-01-01", "last_day": "2000-01-02"}
            result["started_at"] = result["finished_at"]
            files = FAILED_FILES if index else FILES
            return self.publish(number, "holdout", result, files, private=self.private)[1]["test_number"]

        self.assertEqual(sorted(race(hidden)), [1, 2])
        records.check(self.root, private=self.private)

    def test_retry_after_every_publication_step(self):
        result = self.result()
        later = result | {"started_at": result["finished_at"]}
        complete = self.base / "complete"
        shutil.copytree(self.base / "registry", complete / "registry")
        shutil.copytree(self.private, complete / "private")
        records.publish_stage(complete / "registry", REGISTRY_ID, "E0001", "screen", result, FILES)
        pending = self.base / "pending"
        shutil.copytree(complete, pending)
        records.publish_stage(pending / "registry", REGISTRY_ID, "E0001", "holdout", later,
                              FILES, private=pending / "private")
        shutil.rmtree(pending / "registry/E0001/stages/holdout")
        for operation in ("create", "register", "visible", "hidden", "recover", "conclusion"):
            for stop in range(1, 256):
                with self.subTest(operation=operation, step=stop), tempfile.TemporaryDirectory() as directory:
                    parent = Path(directory)
                    root, private = parent / "registry", parent / "private"
                    if operation == "recover":
                        shutil.copytree(pending, parent, dirs_exist_ok=True)
                    elif operation in ("hidden", "conclusion"):
                        shutil.copytree(complete, parent, dirs_exist_ok=True)
                    elif operation != "create":
                        shutil.copytree(self.root, root)
                        shutil.copytree(self.private, private)
                        (root / "E0001/stages").rmdir()
                    key = (root, REGISTRY_ID, "E0001")
                    perform = {
                        "create": lambda: records.create_registry(root, DEFINITION, private=private),
                        "register": lambda: records.register_experiment(root, PREDICTION, SOURCE, MODULE),
                        "visible": lambda: records.publish_stage(*key, "screen", result, FILES),
                        "hidden": lambda: records.publish_stage(*key, "holdout", later, FILES, private=private),
                        "recover": lambda: records.publish_stage(*key, "holdout", private=private),
                        "conclusion": lambda: records.write_conclusion(root, "E0001", CONCLUSION),
                    }[operation]
                    if not killed_at_step(perform, stop):
                        self.assertGreater(stop, 10)
                        print(f"{operation}: retried {stop - 1} interruptions", file=sys.stderr)
                        break
                    if root.exists():
                        waiting = records.check(root, private=private)
                        self.assertEqual(records.pending_publication(root, private=private),
                                         waiting[0] if waiting else None)
                        experiments = records.lineage(root)["experiments"]
                    if operation == "create":
                        if root.exists():
                            self.assertEqual(experiments, [])
                            with self.assertRaises(ValueError):
                                perform()
                        else:
                            self.assertEqual(perform(), REGISTRY_ID)
                        records.register_experiment(root, PREDICTION, SOURCE, MODULE)
                    elif operation == "register":
                        self.assertIn(len(experiments), (1, 2))
                        self.assertEqual(perform(), f"E{len(experiments) + 1:04d}")
                    elif operation == "conclusion":
                        if experiments[0]["conclusion"] is None:
                            perform()
                        else:
                            with self.assertRaises(ValueError):
                                perform()
                        self.assertEqual(records.read_experiment(root, "E0001")["conclusion"], CONCLUSION)
                    elif operation == "visible":
                        if experiments[0]["state"] == "registered":
                            self.assertEqual(perform(), ("new", result))
                        else:
                            self.assertEqual(records.publish_stage(*key, "screen"), ("already_public", result))
                    else:
                        stored = (private / "E0001/stages/holdout").exists()
                        public = experiments[0]["state"] == "confirmed"
                        self.assertEqual(waiting, [("E0001", "holdout")] if stored and not public else [])
                        if not stored:
                            self.assertEqual(perform()[0], "new")
                        else:
                            status, original = records.publish_stage(*key, "holdout", private=private)
                            self.assertEqual(status, "already_public" if public else "recovered")
                            self.assertEqual(original["verdict"], "pass")
                        full = records.read_stage(root, "E0001", "holdout", private=private)
                        self.assertEqual(full, later | {"test_number": 1})
                    self.assertEqual(records.check(root, private=private), [])
                    self.assertEqual(set(os.listdir(parent)), {"registry", "private"})
            else:
                self.fail(f"{operation} did not complete")


if __name__ == "__main__":
    if sys.argv[1:] == ["--benchmark-writes"]:
        benchmark_writes()
    else:
        unittest.main()
