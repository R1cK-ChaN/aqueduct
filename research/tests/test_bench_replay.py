"""Exercise synthetic recordings and replay measurements through the CLI."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
RESEARCH = ROOT / "research"
SCRIPT = RESEARCH / "bench_replay.py"
RELEASE = ROOT / "target" / "release" / "hl-backtest"
DEBUG = ROOT / "target" / "debug" / "hl-backtest"
BACKTEST = RELEASE if RELEASE.is_file() else DEBUG
FLAGS = [
    "--network", "testnet", "--coin", "SYNTH", "--half-spread", "1", "--qty", "1",
    "--order-latency-ms", "2", "--report-latency-ms", "1", "--maker-fee-bps", "0",
]
sys.path.insert(0, str(RESEARCH))
from feed_timing import iter_records


STAND_IN = """
import json
from pathlib import Path
import sys

log = Path("calls.jsonl")
name = Path(sys.argv[0]).name
calls = log.read_text().splitlines() if log.exists() else []
index = sum(json.loads(line)[0] == name for line in calls)
with log.open("a") as output:
    print(json.dumps([name, *sys.argv[1:]]), file=output)
stdout, stderr, status = responses[index]
sys.stdout.buffer.write(stdout)
sys.stderr.buffer.write(stderr)
sys.exit(status)
"""


def response(read_ms, replay_ms, stdout=b"same\n", status=0):
    stderr = f"diagnostic message\nread_decode_ms={read_ms} replay_ms={replay_ms}\n"
    return stdout, stderr.encode(), status


class BenchReplayTest(unittest.TestCase):
    def setUp(self):
        target = ROOT / "target"
        target.mkdir(exist_ok=True)
        temp = tempfile.TemporaryDirectory(dir=target)
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.recording = self.work / "sample.hlrec.zst"

    def cli(self, *args):
        return subprocess.run([sys.executable, "-I", "-B", SCRIPT, *args],
                              cwd=self.work, capture_output=True, timeout=30)

    def generate(self, path, records=37, seed=17):
        result = self.cli("generate", "--records", str(records), "--seed", str(seed), "--out", path)
        self.assertEqual(result.returncode, 0, result.stderr)

    def stand_in(self, name, *responses):
        binary = self.work / name
        binary.write_text(f"#!{sys.executable} -I\nresponses = {responses!r}\n" + STAND_IN)
        binary.chmod(0o755)
        return binary

    def benchmark(self, binaries, repeat, *flags):
        options = [item for binary in binaries for item in ("--binary", binary.name)]
        return self.cli("run", *options, "--recording", self.recording,
                        "--repeat", str(repeat), "--", *flags)

    def test_seed_reproduces_raw_and_compressed_bytes(self):
        raw = self.work / "sample.hlrec"
        for path in (raw, self.recording):
            with self.subTest(path=path.name):
                self.generate(path)
                original = path.read_bytes()
                self.generate(path, seed=31)
                self.assertNotEqual(path.read_bytes(), original)
                self.generate(path)
                self.assertEqual(path.read_bytes(), original)
        inflated = subprocess.check_output(["zstd", "-qdc", "--", self.recording])
        self.assertEqual(inflated, raw.read_bytes())

    def test_reader_sees_one_header_and_the_requested_frames(self):
        self.generate(self.recording)
        opening, *frames = iter_records(self.recording)
        header = json.loads(opening.payload)
        self.assertEqual(opening.kind, 1)
        self.assertEqual((header["event"], header["format"], header["file_seq"]), ("file_open", 1, 0))
        self.assertEqual(header["source"], "hl")
        self.assertEqual(header["url"], "wss://api.hyperliquid-testnet.xyz/ws")
        self.assertTrue(header["recorder_version"])
        self.assertEqual(header["process_start_wall_ns"], opening.recv_wall_ns - opening.recv_mono_ns)
        self.assertEqual(len(frames), 37)
        previous = opening
        previous_time = -1
        bids = []
        for index, frame in enumerate(frames):
            self.assertEqual(frame.kind, 2)
            self.assertGreater(frame.recv_wall_ns, previous.recv_wall_ns)
            self.assertGreater(frame.recv_mono_ns, previous.recv_mono_ns)
            message = json.loads(frame.payload)
            data = message["data"]
            if index % 2 == 0:
                self.assertEqual(message["channel"], "bbo")
                bid, ask = data["bbo"]
                self.assertGreater(int(bid["px"]), 0)
                self.assertEqual(int(ask["px"]) - int(bid["px"]), 2)
                bids.append(int(bid["px"]))
            else:
                self.assertEqual(message["channel"], "trades")
                trade, = data
                self.assertIn(trade["side"], ("A", "B"))
                self.assertEqual(trade["px"], (ask if trade["side"] == "B" else bid)["px"])
                data = trade
            self.assertEqual(data["coin"], "SYNTH")
            self.assertGreater(data["time"], previous_time)
            self.assertLessEqual(data["time"] * 1_000_000, frame.recv_wall_ns)
            previous, previous_time = frame, data["time"]
        self.assertGreater(len(set(bids)), 1)
        self.assertTrue(all(abs(right - left) <= 1 for left, right in zip(bids, bids[1:])))

    def test_interleaved_runs_report_hashes_rates_and_ratios(self):
        self.generate(self.recording, records=11)
        first = self.stand_in("build A", *(response(*pair) for pair in [
            (12, 40), (1, 10), (3, 20), (8, 4),
        ]))
        second = self.stand_in("build B", *(response(*pair) for pair in [
            (24, 20), (2, 5), (6, 10), (16, 2),
        ]))
        flags = ["--label", "two words", "--offset", "-0.5"]
        result = self.benchmark([first, second], 4, *flags)
        self.assertEqual(result.returncode, 0, result.stderr)
        calls = [json.loads(line) for line in (self.work / "calls.jsonl").read_bytes().splitlines()]
        self.assertEqual(calls, [
            [binary.name, "run", *flags, str(self.recording)] for binary in (first, second)
        ] * 4)
        report = json.loads(result.stdout)
        rows = report["binaries"]
        self.assertEqual(len(rows), 2)
        metrics = ("read_decode_ms", "replay_ms", "total_ms")
        for row, binary, expected in zip(rows, (first, second), [
            [(1, 5.5, 12), (4, 15, 40), (11, 17.5, 52)],
            [(2, 11, 24), (2, 7.5, 20), (7, 17, 44)],
        ]):
            self.assertEqual(row["binary"], binary.name)
            self.assertEqual(row["sha256"], hashlib.sha256(binary.read_bytes()).hexdigest())
            self.assertEqual(row["record_count"], 11)
            for metric, (low, middle, high) in zip(metrics, expected):
                self.assertEqual(row[metric], {
                    "min": low, "median": middle, "max": high,
                    "records_per_second": 11_000 / middle,
                })
        self.assertEqual(report["median_ratio"], {
            "read_decode_ms": 2, "replay_ms": 0.5, "total_ms": 17 / 17.5,
        })

    def test_zero_median_and_raw_record_count(self):
        self.recording = self.work / "plain.hlrec"
        self.generate(self.recording, records=1)
        first = self.stand_in("first", response(0, 9))
        second = self.stand_in("second", response(4, 0))
        result = self.benchmark([first, second], 1)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["binaries"][0]["record_count"], 1)
        self.assertIsNone(report["binaries"][0]["read_decode_ms"]["records_per_second"])
        self.assertIsNone(report["median_ratio"]["read_decode_ms"])
        self.assertEqual(report["median_ratio"]["replay_ms"], 0)

    def test_single_binary_has_no_ratio(self):
        self.generate(self.recording)
        binary = self.stand_in("single", response(4, 5, stdout=b"\xff\x00"))
        result = self.benchmark([binary], 1)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("median_ratio", json.loads(result.stdout))

    def assert_run_failed(self, result, detail):
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertEqual(result.stdout, b"")
        self.assertIn(detail, result.stderr)

    def test_stdout_differs_between_binaries(self):
        self.generate(self.recording)
        first = self.stand_in("first", response(1, 2, stdout=b"{}\n"))
        second = self.stand_in("second", response(1, 2, stdout=b"{}\r\n"))
        self.assert_run_failed(self.benchmark([first, second], 1), b"stdout")

    def test_stdout_differs_between_repetitions(self):
        self.generate(self.recording)
        binary = self.stand_in("changes", response(2, 1, stdout=b""), response(2, 1, stdout=b"\n"))
        self.assert_run_failed(self.benchmark([binary], 2), b"stdout")

    def test_failed_run_or_invalid_timing_suppresses_report(self):
        self.generate(self.recording)
        for name, failure, detail in [
            ("exit", response(1, 2, status=2), b"2"),
            ("missing", (b"replay_ms=5\n", b"read_decode_ms=3\n", 0), b"replay_ms"),
            ("invalid", response(3, "4oops"), b"replay_ms"),
        ]:
            with self.subTest(name=name):
                binary = self.stand_in(name, failure)
                self.assert_run_failed(self.benchmark([binary], 1), detail)

    def test_invalid_counts_are_usage_errors(self):
        result = self.cli("generate", "--records", "-1", "--seed", "0", "--out", self.recording)
        self.assertEqual(result.returncode, 2)
        self.assertFalse(self.recording.exists())
        self.generate(self.recording)
        binary = self.stand_in("unused")
        result = self.benchmark([binary], 0)
        self.assertEqual(result.returncode, 2)
        self.assertFalse((self.work / "calls.jsonl").exists())

    @unittest.skipUnless(BACKTEST.is_file(), "build a debug or release hl-backtest to check real replay")
    def test_backtest_counts_every_generated_event(self):
        self.generate(self.recording, records=13)
        result = subprocess.run([BACKTEST, "run", *FLAGS, self.recording],
                                capture_output=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        summary = json.loads(result.stdout)
        self.assertEqual(summary["events"], {
            "bbo": 7, "l2_snapshots": 0, "l2_diffs": 0, "trades_live": 6, "feed_gaps": 0,
        })
        self.assertEqual(summary["skipped"], {
            "trades_replayed": 0, "decode_errors": 0, "rounded_values": 0, "truncated_files": 0,
        })


if __name__ == "__main__":
    unittest.main()
