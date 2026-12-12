"""Check the registry page answers and the owner's files with invented records."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import redirect_stderr, redirect_stdout
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import signal
import stat
import statistics
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unittest
from unittest.mock import patch


RESEARCH = Path(__file__).resolve().parents[1]
COMMAND = RESEARCH / "registry_pages.py"
SPEC = importlib.util.spec_from_file_location("registry_pages", COMMAND)
pages = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pages)


def snapshot(root):
    return {path.relative_to(root): path.read_bytes() if path.is_file() else None
            for path in root.rglob("*")}


def write_json(path, value):
    path.write_bytes(pages.records._encode(value))


def archive(*items):
    data = io.BytesIO()
    with tarfile.open(fileobj=data, mode="w") as bundle:
        for name, content, *kind in items:
            member = tarfile.TarInfo(name)
            if kind:
                member.type, = kind
            member.size = len(content)
            bundle.addfile(member, io.BytesIO(content))
    return data.getvalue()


def interrupted(action, directory):
    sync = os.fsync

    def stop(descriptor):
        sync(descriptor)
        if stat.S_ISDIR(os.fstat(descriptor).st_mode) == directory:
            os.kill(os.getpid(), signal.SIGKILL)

    child = os.fork()
    if child == 0:
        try:
            with patch.object(os, "fsync", stop):
                action()
        finally:
            os._exit(1)
    return os.waitstatus_to_exitcode(os.waitpid(child, 0)[1])


class PagesTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.base = Path(directory.name)
        self.root = shutil.copytree(RESEARCH / "example/registry", self.base / "registry")
        self.private = shutil.copytree(RESEARCH / "example/private", self.base / "private")
        self.private.chmod(0o700)
        self.owner = self.base / ("owner-" + pages.records.read_registry(self.root)["registry_id"])

    def require_audit(self):
        definition = pages.records.read_registry(self.root)
        write_json(self.root / "registry.json", dict(definition, synthetic=False))

    def check_action(self, action, *args):
        before = snapshot(self.root), snapshot(self.private)
        answer = action(self.root, *args, private=self.private)
        self.assertEqual((snapshot(self.root), snapshot(self.private)), before)
        return answer

    def test_example(self):
        tree = json.loads(subprocess.check_output(
            [sys.executable, "-I", "-B", RESEARCH / "experiments.py", "tree", self.root, "--json"]))
        entries = tree["experiments"]
        for entry in entries:
            entry["children"] = [child["id"] for child in entries
                                 if child["registration"]["parent"] == entry["id"]]
            entry["review"] = None
        for private in (None, self.private):
            self.assertEqual(pages.registry(self.root, private=private),
                             dict(tree, private=private is not None, demo=False))
            self.assertEqual(pages.status(self.root, private=private), {"evaluator": None, "paused": None})
            for entry in entries:
                with self.subTest(experiment=entry["id"], private=bool(private)):
                    detail = pages.experiment(self.root, entry["id"], private=private)
                    self.assertEqual(set(detail), {"entry", "stages", "source", "parent_source", "reviews"})
                    self.assertEqual(detail["entry"], entry)
                    self.assertEqual(detail["reviews"], [] if private else None)
                    for stage, actual in zip(tree["registry"]["stages"], detail["stages"], strict=True):
                        public = entry["stages"].get(stage["name"])
                        self.assertEqual(actual, dict(stage, public=public, opened=False,
                                                      full=None if stage["hidden"] else public))
                    for key, item in (("source", entry["id"]), ("parent_source", entry["registration"]["parent"])):
                        expected = []
                        if item:
                            text = entries[int(item[1:]) - 1]["registration"]["change"] + "\n"
                            expected = [{"path": "toy.txt", "size": len(text.encode()), "text": text}]
                        self.assertEqual(detail[key], expected)
        opened = pages.open_stage(self.root, "E0001", "holdout", private=self.private)
        self.assertEqual(opened, {"name": "holdout", "hidden": True, "opened": True,
                                  "public": entries[0]["stages"]["holdout"],
                                  "full": pages.records.read_stage(self.root, "E0001", "holdout",
                                                                   private=self.private)})
        self.assertFalse(self.owner.exists())

    def test_pages_open_only_the_files_they_need(self):
        pages.review(self.root, "E0001", "ok", "First", private=self.private)
        pages.review(self.root, "E0001", "invalid", "Second", private=self.private)
        installed = {path.stat().st_ino: path for path in self.base.rglob("*") if path.is_file()}
        original = os.open
        opened = set()

        def observe(*args, **kwargs):
            descriptor = original(*args, **kwargs)
            path = installed.get(os.fstat(descriptor).st_ino)
            if path:
                opened.add(path)
            return descriptor

        def reads(action, *args):
            opened.clear()
            with patch.object(os, "open", observe):
                answer = action(self.root, *args, private=self.private)
            self.assertNotIn("error", answer)
            return opened - {self.root / "registry.json", self.private / "registry.json"}

        registration = self.root / "E0002/registration.json"
        self.assertEqual(reads(pages.open_stage, "E0002", "holdout"), {
            registration, self.root / "E0002/stages/validation/result.json",
            self.root / "E0002/stages/holdout/result.json", self.private / "E0002/stages/holdout/result.json",
            self.root / "E0001/stages/holdout/result.json", self.private / "E0001/stages/holdout/result.json",
        })
        public = {path for path in installed.values() if path.is_relative_to(self.root)
                  and path.name in ("registration.json", "result.json", "conclusion.json")}
        self.assertEqual(reads(pages.registry), public | {self.owner / "reviews/E0001/0002.json"})
        self.assertEqual(reads(pages.experiment, "E0002") - public,
                         {self.root / "E0002/source.tar", self.root / "E0001/source.tar"})
        self.assertFalse(any(path.name == "result.json" for path in reads(pages.experiment, "E0007")))
        self.assertEqual(reads(pages.review, "E0002", "ok", ""), {registration})
        for action in (pages.status, pages.pause, pages.resume):
            self.assertFalse(reads(action))

    def test_open_rejects_mismatched_records_before_logging(self):
        self.require_audit()
        path = self.private / "E0001/stages/holdout/result.json"
        full = json.loads(path.read_bytes())
        for change in ({"test_number": 2}, {"registration_sha256": "0" * 64},
                       {"started_at": "2000-02-01T10:00:00Z"}):
            with self.subTest(change=change):
                write_json(path, full | change)
                answer = pages.open_stage(self.root, "E0001", "holdout", private=self.private)
                self.assertEqual(set(answer), {"error", "message"})
                self.assertFalse((self.owner / "views.jsonl").exists())

    def test_read_only(self):
        before = snapshot(self.base)
        for action, args in ((pages.open_stage, ("E0001", "holdout")),
                             (pages.review, ("E0001", "ok", "")), (pages.pause, ()), (pages.resume, ())):
            answer = action(self.root, *args)
            self.assertEqual(set(answer), {"error", "message"})
            self.assertIn("private directory", answer["message"])
        self.assertEqual(snapshot(self.base), before)

    def test_hidden_fields_and_errors(self):
        self.require_audit()
        name, stage = "E0002", "holdout"
        path = self.private / name / "stages" / stage / "result.json"
        full = json.loads(path.read_bytes())
        public = pages.records.read_stage(self.root, name, stage)
        marker = "hidden_827451"

        def mark(value):
            if isinstance(value, dict):
                return {key: mark(item) for key, item in value.items()} or {marker: marker}
            if isinstance(value, list):
                return [mark(item) for item in value] or [marker]
            return marker

        write_json(path, mark(full) | public)
        output = io.StringIO()
        with redirect_stdout(output), redirect_stderr(output), self.assertNoLogs():
            index = pages.registry(self.root, private=self.private)
            detail = pages.experiment(self.root, name, private=self.private)
            self.assertEqual(detail["stages"][-1], dict(name=stage, public=public, full=None,
                                                        hidden=True, opened=False))
            self.assertEqual(index["experiments"][1], detail["entry"])
            answers = [index, detail, pages.status(self.root, private=self.private),
                       self.check_action(pages.review, name, "ok", ""),
                       self.check_action(pages.pause), self.check_action(pages.resume)]
            for invalid in ((name, stage), (name, marker), (marker, stage), ("E0999", stage),
                            (name, "screen"), ("E0007", stage)):
                error = self.check_action(pages.open_stage, *invalid)
                self.assertEqual(set(error), {"error", "message"})
                answers.append(error)
            full.update(reason=marker, units={marker: marker}, evaluator={marker: [marker]})
            full["metrics"][marker] = "827451"
            full["criteria"].append({"metric": marker, "value": "827451", "threshold": "827451",
                                     "comparator": "lt", "outcome": "fail"})
            full["engine"]["commit"] = "827451".ljust(40, "0")
            full["comparison"]["differences"]["net"] = "-827451"
            full["runs"][0]["metrics"][marker] = "827451"
            write_json(path, full)
            answers.append(pages.experiment(self.root, name, private=self.private))
            with patch.object(os, "fsync", side_effect=OSError(marker)):
                failure = self.check_action(pages.open_stage, name, stage)
                self.assertIn("error", failure)
                answers.append(failure)
            log = self.owner / "views.jsonl"
            self.assertFalse(log.exists())
            opened = self.check_action(pages.open_stage, name, stage)
            self.assertEqual(opened, dict(name=stage, public=public, hidden=True, opened=True, full=full))
            answers.append(pages.experiment(self.root, name, private=self.private))
        line, = log.read_bytes().splitlines()
        view = json.loads(line)
        self.assertEqual(view, {"experiment": name, "stage": stage, "time": view["time"]})
        self.assertTrue(log.read_bytes().endswith(b"\n"))
        observed = json.dumps(answers) + output.getvalue() + line.decode()
        self.assertNotIn("827451", observed)
        self.assertNotIn(str(self.base), observed)
        self.assertIn(marker, json.dumps(opened["full"]))
        self.assertEqual(pages.records.check(self.root, private=self.private), [])

    def test_reviews(self):
        before = snapshot(self.root), snapshot(self.private)
        barrier = threading.Barrier(2, timeout=5)

        def submit(mark):
            barrier.wait()
            return pages.review(self.root, "E0001", mark, "<toy>\n\u202e", private=self.private)

        with ThreadPoolExecutor(2) as pool:
            first, both = sorted(pool.map(submit, ["suspicious", "ok"]), key=len)
        self.assertEqual(first, both[:1])
        self.assertCountEqual([item["mark"] for item in both], ["ok", "suspicious"])
        self.assertEqual((snapshot(self.root), snapshot(self.private)), before)
        folder = self.owner / "reviews/E0001"
        saved = snapshot(folder)
        self.assertEqual(saved, {Path(f"{number:04d}.json"): pages.records._encode(item)
                                 for number, item in enumerate(both, 1)})
        for item in both:
            self.assertEqual(item, {"mark": item["mark"], "note": "<toy>\n\u202e", "time": item["time"]})
        latest = self.check_action(pages.review, "E0001", "invalid", "Check the prediction.")
        self.assertEqual(latest[:2], both)
        for path, content in saved.items():
            self.assertEqual((folder / path).read_bytes(), content)
        detail = pages.experiment(self.root, "E0001", private=self.private)
        self.assertEqual(detail["reviews"], latest)
        self.assertEqual(detail["entry"]["review"], "invalid")
        self.assertEqual(pages.registry(self.root, private=self.private)["experiments"][0], detail["entry"])
        self.assertIsNone(pages.registry(self.root)["experiments"][0]["review"])
        for path in [self.owner, *self.owner.rglob("*")]:
            self.assertFalse(path.stat().st_mode & 0o077)
        before = snapshot(self.owner)
        for args in (("E0001", "other", ""), ("E0001", "ok", "\0"), ("E0001", "ok", "é" * 8193),
                     ("E0001", "ok", None), ("E1000", "ok", ""), ("../other", "ok", "")):
            self.assertIn("error", self.check_action(pages.review, *args))
        self.assertEqual(snapshot(self.owner), before)

    def test_evaluator_and_pause(self):
        self.owner.mkdir(0o700)
        path = self.owner / "status.json"
        evaluator = {"state": "running", "time": "2000-01-02T03:04:05Z",
                     "experiment": "E0001", "finished": 3, "total": 4}
        write_json(path, evaluator)
        paused = self.check_action(pages.pause)
        self.assertEqual(paused, {"paused": paused["paused"], "evaluator": evaluator})
        self.assertEqual(json.loads((self.owner / "pause.json").read_bytes()), {"time": paused["paused"]})
        self.assertEqual(self.check_action(pages.pause), paused)
        evaluator["state"] = "paused"
        write_json(path, evaluator)
        self.assertEqual(pages.status(self.root, private=self.private),
                         {"evaluator": evaluator, "paused": paused["paused"]})
        for _ in range(2):
            self.assertEqual(self.check_action(pages.resume), {"evaluator": evaluator, "paused": None})
        self.assertFalse((self.owner / "pause.json").exists())
        for change in ({"state": "other"}, {"extra": "private"}, {"finished": True},
                       {"time": "never"}, {"experiment": "other"}, {"total": 2}):
            write_json(path, evaluator | change)
            self.assertIn("error", pages.status(self.root, private=self.private))
        self.assertEqual(pages.status(self.root), {"evaluator": None, "paused": None})

    def test_interrupted_publication(self):
        self.require_audit()
        before = snapshot(self.root), snapshot(self.private)
        self.check_action(pages.review, "E0001", "ok", "First")
        self.check_action(pages.open_stage, "E0001", "holdout")
        log = self.owner / "views.jsonl"
        original = log.read_bytes()
        for action, args, target in (
            (pages.review, ("E0001", "invalid", "Second"), "reviews/E0001/0002.json"),
            (pages.open_stage, ("E0001", "holdout"), "views.jsonl"),
            (pages.pause, (), "pause.json"),
        ):
            for installed in (False, True):
                with self.subTest(action=action.__name__, installed=installed):
                    self.assertEqual(interrupted(lambda: action(self.root, *args, private=self.private),
                                                 installed), -signal.SIGKILL)
                    path = self.owner / target
                    if action == pages.open_stage:
                        self.assertTrue(path.read_bytes().startswith(original))
                        self.assertEqual(len(path.read_bytes().splitlines()), 1 + installed)
                    else:
                        self.assertEqual(path.exists(), installed)
                    if installed:
                        for line in path.read_bytes().splitlines():
                            self.assertIn("time", json.loads(line))
        self.assertEqual((snapshot(self.root), snapshot(self.private)), before)
        self.assertEqual(len(self.check_action(pages.review, "E0001", "ok", "Third")), 3)
        self.assertIsNone(self.check_action(pages.resume)["paused"])

    def test_directories_and_links(self):
        self.require_audit()
        self.private.chmod(0o755)
        self.assertIn("error", pages.registry(self.root, private=self.private))
        self.private.chmod(0o700)
        self.owner.symlink_to(self.root)
        self.assertIn("error", self.check_action(pages.pause))
        self.owner.unlink()
        self.owner.mkdir()
        self.owner.chmod(0o755)
        self.assertIn("error", self.check_action(pages.pause))
        self.owner.chmod(0o700)
        for name, action, args in (("reviews", pages.review, ("E0001", "ok", "")),
                                   ("views.jsonl", pages.open_stage, ("E0001", "holdout")),
                                   ("pause.json", pages.resume, ()), ("status.json", pages.status, ())):
            link = self.owner / name
            link.symlink_to(self.root)
            self.assertIn("error", self.check_action(action, *args))
            link.unlink()
        self.root.rename(self.owner / "registry")
        self.root = self.owner / "registry"
        self.assertIn("error", self.check_action(pages.pause))
        self.assertFalse((self.owner / "pause.json").exists())

    def test_git_and_wrong_pair(self):
        self.require_audit()
        marker = self.base / ".git"
        marker.write_text("gitdir: metadata\n")
        self.assertIn("error", pages.registry(self.root))
        self.assertIn("error", self.check_action(pages.pause))
        marker.unlink()
        marker = self.private / ".git"
        marker.mkdir()
        (marker / "HEAD").touch()
        self.assertIn("error", self.check_action(pages.pause))
        shutil.rmtree(marker)
        write_json(self.private / "registry.json", {"schema_version": 1, "registry_id": "f" * 32})
        self.assertIn("error", self.check_action(pages.pause))
        self.assertFalse(self.owner.exists())

    def test_source(self):
        folder = self.root / "E0007"
        registration = pages.records.read_experiment(self.root, "E0007")["registration"]

        def read(data):
            (folder / "source.tar").write_bytes(data)
            registration["source_sha256"] = hashlib.sha256(data).hexdigest()
            write_json(folder / "registration.json", registration)
            before = snapshot(self.base)
            detail = pages.experiment(self.root, "E0007", private=self.private)
            self.assertEqual(snapshot(self.base), before)
            return detail

        long_name = "src/" + "a" * 110
        large = b"a" * (256 * 1024 + 1)
        detail = read(archive(("src/", b"", tarfile.DIRTYPE), (long_name, b"<toy>\n"),
                              ("binary", b"a\0b"), ("bad", b"\xff"), ("large", large)))
        self.assertEqual(detail["source"], [
            {"path": long_name, "size": 6, "text": "<toy>\n"},
            {"path": "binary", "size": 3, "text": None},
            {"path": "bad", "size": 1, "text": None},
            {"path": "large", "size": len(large), "text": None},
        ])
        for name in ("/absolute", "../outside", "src/../outside", "src//toy", "C:/toy", "src\\toy",
                     "../" + "x" * 110, "toy"):
            with self.subTest(name=name):
                self.assertIn("error", read(archive(("toy", b"ok"), (name, b"bad"))))
        for kind in (tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.CHRTYPE, tarfile.BLKTYPE,
                     tarfile.FIFOTYPE, tarfile.GNUTYPE_SPARSE):
            self.assertIn("error", read(archive(("toy", b"", kind))))
        for kind in (tarfile.REGTYPE, tarfile.XHDTYPE, tarfile.XGLTYPE, tarfile.GNUTYPE_LONGNAME):
            huge = tarfile.TarInfo("toy")
            huge.type, huge.size = kind, 2**60
            self.assertIn("error", read(huge.tobuf(tarfile.GNU_FORMAT)))
        with patch.multiple(pages, MAX_HEADERS=3, MAX_FILE=5, MAX_TOTAL=8):
            self.assertIn("error", read(archive(("toy", b"123456"))))
            self.assertIn("error", read(archive(("toy", b"12345"), ("more", b"1234"))))
            self.assertIn("error", read(archive(*[(str(index), b"") for index in range(4)])))
        self.assertIn("error", read(archive(("toy", b"ok"))[:513]))
        (folder / "source.tar").write_bytes(archive(("changed", b"")))
        self.assertIn("error", pages.experiment(self.root, "E0007"))

    def test_demo(self):
        def export(directory):
            return subprocess.run([sys.executable, "-I", "-B", COMMAND, self.root, "--private",
                                   self.private, "--out", directory], capture_output=True)

        self.check_action(pages.review, "E0001", "ok", "local note")
        self.check_action(pages.pause)
        before = snapshot(self.base)
        for path in (self.root, self.root / "out", self.private / "out"):
            self.assertNotEqual(export(path).returncode, 0)
        self.assertEqual(snapshot(self.base), before)
        output = self.base / "demo"
        result = export(output)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads((output / "registry.json").read_bytes()),
                         dict(pages.registry(self.root), demo=True))
        self.assertEqual(json.loads((output / "status.json").read_bytes()), pages.status(self.root))
        for entry in pages.registry(self.root)["experiments"]:
            name = entry["id"]
            expected = pages.experiment(self.root, name)
            if "holdout" in entry["stages"]:
                expected["stages"][-1] = pages.open_stage(self.root, name, "holdout", private=self.private)
            self.assertEqual(json.loads((output / "experiment" / (name + ".json")).read_bytes()), expected)
        shutil.rmtree(output)
        self.assertEqual(snapshot(self.base), before)
        self.require_audit()
        failure = export(output)
        self.assertNotEqual(failure.returncode, 0)
        self.assertNotIn(os.fsencode(self.base), failure.stderr)
        self.assertFalse(output.exists())

    def test_empty(self):
        empty = self.base / "empty"
        definition = pages.records.read_registry(self.root)
        empty.mkdir()
        write_json(empty / "registry.json", definition)
        self.assertEqual(pages.registry(empty), {"registry": definition, "private": False,
                                                "demo": False, "experiments": []})
        self.assertEqual(pages.experiment(empty, "E0001")["error"], "missing")

    def test_500_experiments(self):
        root, private = self.base / "many", self.base / "many-private"
        definition = pages.records.read_registry(self.root)
        del definition["schema_version"]
        definition.update(stages=[{"name": "trial", "hidden": False}, {"name": "sealed", "hidden": True}],
                          headline_metric="fills", registry_id="1" * 32)
        pages.records.create_registry(root, definition, private=private)
        template = self.root / "E0001"
        original = pages.records.read_experiment(self.root, "E0001")

        def write_entry(index, child):
            folder = root / f"E{index + 1:04d}"
            registration = original["registration"].copy()
            result = original["stages"]["screen"].copy()
            if child:
                registration.update(parent=f"E{index:04d}", relation="improvement")
                result["comparison"] = {
                    "scope": [{"child": run["id"], "parent": run["id"]} for run in result["runs"]],
                    "differences": {"net": "0", "fills": "0"}, "engine_changed": False, "rules_changed": False,
                }
            data = pages.records._encode(registration)
            (folder / "registration.json").write_bytes(data)
            result["registration_sha256"] = hashlib.sha256(data).hexdigest()
            write_json(folder / "stages/trial/result.json", result)

        for index in range(500):
            folder = root / f"E{index + 1:04d}"
            shutil.copytree(template / "stages/screen/runs", folder / "stages/trial/runs", copy_function=os.link)
            for name in ("source.tar", "strategy.wasm"):
                os.link(template / name, folder / name)
            write_entry(index, index % 20 != 0)

        def measure(function, *args):
            times = []
            for _ in range(5):
                start = time.perf_counter()
                answer = function(root, *args, private=private)
                pages.records._encode(answer)
                times.append(time.perf_counter() - start)
            return answer, statistics.median(times)

        index, listing = measure(pages.registry)
        detail, single = measure(pages.experiment, "E0001")
        print("500 experiments, 25 lines, median of five including JSON. "
              f"Registry {listing:.4f} s, experiment {single:.4f} s.", file=sys.stderr)
        self.assertEqual(pages.records.check(root, private=private), [])
        self.assertEqual(len(index["experiments"]), 500)
        self.assertEqual(index["experiments"][0], detail["entry"])
        self.assertEqual(detail["entry"]["children"], ["E0002"])
        self.assertEqual(detail["entry"]["headline"], "80")
        self.assertEqual([stage["name"] for stage in detail["stages"]], ["trial", "sealed"])
        self.assertLess(listing, 0.5)
        self.assertLess(single, 0.1)
        for index in range(20, 500, 20):
            write_entry(index, True)
        last, elapsed = measure(pages.experiment, "E0500")
        self.assertEqual(last["entry"]["root"], "E0001")
        print(f"Last of 500 generations {elapsed:.4f} s.", file=sys.stderr)
        self.assertLess(elapsed, 0.1)


if __name__ == "__main__":
    unittest.main()
