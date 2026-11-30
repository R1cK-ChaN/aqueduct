"""Exercise synthetic recordings and replay measurements through the CLI."""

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
FLAGS = [
    "--network", "testnet", "--coin", "SYNTH", "--half-spread", "1", "--qty", "1",
    "--order-latency-ms", "2", "--report-latency-ms", "1", "--maker-fee-bps", "0",
]
sys.path.insert(0, str(RESEARCH))
from feed_timing import iter_records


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

    @unittest.skipUnless(RELEASE.is_file(), "build target/release/hl-backtest to check real replay")
    def test_backtest_counts_every_generated_event(self):
        self.generate(self.recording, records=13)
        result = subprocess.run([RELEASE, "run", *FLAGS, self.recording],
                                capture_output=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        summary = json.loads(result.stdout)
        self.assertEqual(summary["events"], {"bbo": 7, "trades_live": 6, "feed_gaps": 0})
        self.assertEqual(summary["skipped"], {
            "trades_replayed": 0, "decode_errors": 0, "truncated_files": 0,
        })


if __name__ == "__main__":
    unittest.main()
