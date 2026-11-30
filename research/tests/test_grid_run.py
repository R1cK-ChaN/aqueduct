"""Exercise the grid runner through its isolated command line."""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "research" / "grid_run.py"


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
        self.binary.write_text(
            f"#!{sys.executable} -I\n"
            "from pathlib import Path\n"
            "import sys\n"
            "if sys.argv[1:2] == ['run']:\n"
            "    Path(__file__).with_name('started').touch()\n"
            "    print('{}')\n",
            encoding="utf-8",
        )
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

    def test_one_run_with_no_axes(self):
        self.write_grid(axes=[])
        output = self.work / "out"
        result = self.run_grid(output)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len((output / "runs.jsonl").read_bytes().splitlines()), 1)

    def test_invalid_grids_never_start_a_run(self):
        axis = self.settings["axes"][0]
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
        }
        for flag in ("--session-out", "--rules-file", "--check-session"):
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


if __name__ == "__main__":
    unittest.main()
