"""Exercise synthetic recordings and replay measurements through the CLI."""

import base64
from collections import Counter
from dataclasses import replace
import hashlib
import json
from pathlib import Path
from statistics import mean, median
import subprocess
import sys
import tempfile
import unittest
import zlib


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
stdout, stderr, status, files = responses[index]
for name, content in files.items():
    path = Path(sys.argv[sys.argv.index(f"--{name}-out") + 1])
    with path.open("xb") as output:
        output.write(content)
sys.stdout.buffer.write(stdout)
sys.stderr.buffer.write(stderr)
sys.exit(status)
"""


def response(read_ms, replay_ms, stdout=b"same\n", status=0, **files):
    stderr = f"diagnostic message\nread_decode_ms={read_ms} replay_ms={replay_ms}\n"
    return stdout, stderr.encode(), status, files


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

    def generate(self, path, *options, records=37, seed=17):
        result = self.cli("generate", *options, "--records", str(records), "--seed", str(seed),
                          "--out", path)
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
                self.generate(path, "--profile", "quotes")
                self.assertEqual(path.read_bytes(), original)
        self.assertEqual(hashlib.sha256(raw.read_bytes()).hexdigest(),
                         "35fb0aa0721b27952c1def3e793cb866e6211b839dfd2b91fa4e0589bef15278")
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

    def test_market_mix_and_compressed_diffs(self):
        self.generate(self.recording, "--profile", "market", records=10_003)
        channels, coins = Counter(), Counter()
        batches, packed_sizes, inflated_sizes = [], [], []
        for record in iter_records(self.recording):
            if record.kind != 2:
                continue
            message = json.loads(record.payload)
            channel, data = message["channel"], message["data"]
            channels[channel] += 1
            if channel == "l2" and "c" in data:
                packed = base64.b64decode(data["c"], validate=True)
                inflated = zlib.decompress(packed, wbits=-15)
                packed_sizes.append(len(packed))
                inflated_sizes.append(len(inflated))
                diff = json.loads(inflated)
                self.assertTrue(all(diff["r"]))
                coin = diff["c"]
            elif channel == "l2":
                coin = data["s"]["coin"]
            elif channel == "trades":
                coin = data[0]["coin"]
                if coin == "SYNTH":
                    batches.append(len(data))
            elif channel == "bbo":
                coin = data["coin"]
            else:
                continue
            coins[coin] += 1

        self.assertGreater(len(coins), 1)
        total = channels.total()
        for channel, share in (("bbo", 0.62), ("l2", 0.17), ("trades", 0.10), ("other", 0.10)):
            self.assertAlmostEqual(channels[channel] / total, share, delta=share / 5)
        self.assertAlmostEqual(coins["SYNTH"] / total, 0.15, delta=0.15 / 5)
        for samples, target in ((batches, 4.4), (packed_sizes, 268), (inflated_sizes, 794)):
            self.assertAlmostEqual(mean(samples), target, delta=target / 5)

    def test_rotation_preserves_every_record(self):
        for profile in ("quotes", "market"):
            path = self.work / f"{profile}.hlrec.zst"
            self.generate(path, "--profile", profile, records=1003)
            self.generate(path, "--profile", profile, "--files", "10", records=1003)
            header, *original = iter_records(path)
            pieces = []
            for sequence in range(10):
                opening, *records = iter_records(self.work / f"{profile}-{sequence:02d}.hlrec.zst")
                self.assertEqual(json.loads(opening.payload),
                                 {**json.loads(header.payload), "file_seq": sequence})
                self.assertEqual(opening.recv_wall_ns - opening.recv_mono_ns, header.recv_wall_ns)
                pieces.extend(records)
            self.assertEqual(len(pieces), 1003)
            for expected, actual in zip(original, pieces, strict=True):
                self.assertEqual(replace(actual, record_index=expected.record_index), expected)

    def test_interleaved_runs_report_hashes_rates_and_ratios(self):
        self.generate(self.recording, records=11)
        first = self.stand_in("build A", *(response(*pair) for pair in [
            (12, 40), (1, 10), (3, 20), (8, 4),
        ]))
        second = self.stand_in("build B", *(response(*pair) for pair in [
            (24, 20), (2, 5), (6, 10), (16, 2),
        ]))
        flags = ["--label", "two words", "--offset", "-0.5",
                 "--param.key", "--session-out", "--strategy-module", "my strategy.wasm"]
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
            rss = row["peak_rss_bytes"]
            samples = rss["samples"]
            self.assertEqual(len(samples), 4)
            self.assertGreater(min(samples), 0)
            self.assertEqual((rss["min"], rss["median"], rss["max"]),
                             (min(samples), median(samples), max(samples)))
            self.assertGreater(row["cpu_ms"]["median"], 0)
        for metric in (*metrics, "cpu_ms", "peak_rss_bytes"):
            self.assertEqual(report["median_ratio"][metric],
                             rows[1][metric]["median"] / rows[0][metric]["median"])

    def test_multiple_inputs_and_output_sizes(self):
        self.generate(self.recording, "--files", "3", records=31)
        paths = sorted(self.work.glob("sample-*.hlrec.zst"))
        files = {"session": b"\x00session\n", "account": b"account\n"}
        binary = self.stand_in("single", response(1, 2, **files), response(2, 3, **files))
        flags = ["--session-out", "run.jsonl", "--account-out", "balance.jsonl"]
        result = self.cli("run", "--binary", binary, "--recording", paths[0],
                          "--recording", *paths[1:], "--repeat", "2", "--", *flags)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["recordings"], [
            {"path": str(path), "sha256": hashlib.sha256(path.read_bytes()).hexdigest()}
            for path in paths
        ])
        row, = report["binaries"]
        self.assertEqual(row["record_count"], 31)
        self.assertEqual(row["stdout_bytes"], len(b"same\n"))
        for name, path in (("session", "run.jsonl"), ("account", "balance.jsonl")):
            self.assertEqual(row[f"{name}_bytes"], len(files[name]))
            self.assertEqual((self.work / path).read_bytes(), files[name])
        first, second = map(json.loads, (self.work / "calls.jsonl").read_bytes().splitlines())
        self.assertEqual(first, [binary.name, "run", *flags, *map(str, paths)])
        self.assertEqual(second[-3:], list(map(str, paths)))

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

    def test_session_ignores_build_values_and_reports_each_file_size(self):
        self.generate(self.recording)
        sessions = [
            b'{"kind":"start","schema_version":1,"commit":"abc","dirty":false}\n{"kind":"end"}\n',
            b'{"kind":"start","schema_version":1,"commit":"def012","dirty":true}\n{"kind":"end"}\n',
        ]
        builds = [self.stand_in(name, response(1, 2, session=session))
                  for name, session in zip(("first", "second"), sessions)]
        result = self.benchmark(builds, 1, "--session-out", "run.jsonl")
        self.assertEqual(result.returncode, 0, result.stderr)
        rows = json.loads(result.stdout)["binaries"]
        self.assertEqual([row["session_bytes"] for row in rows], list(map(len, sessions)))
        self.assertEqual((self.work / "run.jsonl").read_bytes(), sessions[0])

    def test_session_or_account_differs_between_builds(self):
        self.generate(self.recording)
        original = (b'{"kind":"start","schema_version":1,"commit": "abc","dirty":false,'
                    b'"strategy":{"dirty":true}}\n{"kind":"end","commit":"def"}\n')
        for index, (name, before, after) in enumerate([
            ("session", b'"schema_version":1', b'"schema_version":2'),
            ("session", b' "abc"', b'"abc" '),
            ("session", b'"dirty":true', b'"dirty":false'),
            ("session", b'"def"', b'"abc"'),
            ("account", b'"abc"', b'"def"'),
        ]):
            with self.subTest(name=name, before=before):
                changed = original.replace(before, after, 1)
                first = self.stand_in(f"first-{index}", response(1, 2, **{name: original}))
                second = self.stand_in(f"second-{index}", response(1, 2, **{name: changed}))
                path = self.work / f"{index}.jsonl"
                result = self.benchmark([first, second], 1, f"--{name}-out", path)
                self.assert_run_failed(result, f"{name} differs".encode())
                self.assertEqual(path.read_bytes(), original)

    def test_failed_run_or_invalid_timing_suppresses_report(self):
        self.generate(self.recording)
        for name, failure, detail in [
            ("exit", response(1, 2, status=2), b"2"),
            ("missing", (b"replay_ms=5\n", b"read_decode_ms=3\n", 0, {}), b"replay_ms"),
            ("invalid", response(3, "4oops"), b"replay_ms"),
        ]:
            with self.subTest(name=name):
                binary = self.stand_in(name, failure)
                self.assert_run_failed(self.benchmark([binary], 1), detail)

    def test_invalid_counts_are_usage_errors(self):
        result = self.cli("generate", "--records", "-1", "--seed", "0", "--out", self.recording)
        self.assertEqual(result.returncode, 2)
        result = self.cli("generate", "--records", "1", "--files", "2", "--seed", "0",
                          "--out", self.recording)
        self.assertEqual(result.returncode, 2)
        self.assertFalse(self.recording.exists())
        self.generate(self.recording)
        binary = self.stand_in("unused")
        result = self.benchmark([binary], 0)
        self.assertEqual(result.returncode, 2)
        self.assertFalse((self.work / "calls.jsonl").exists())

    def test_invalid_run_flags_fail_before_starting_the_binary(self):
        self.generate(self.recording)
        binary = self.stand_in("unused")
        extra = "extra.hlrec.zst"
        for flags in [
            [*FLAGS, extra],
            [extra],
            ["--coin", "SYNTH", extra, "--qty", "1"],
            ["--coin", "SYNTH", extra, "another.hlrec.zst"],
            ["--", extra],
            ["--qty"],
        ]:
            with self.subTest(flags=flags):
                result = self.benchmark([binary], 1, *flags)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn(b"--recording", result.stderr)
                self.assertEqual(result.stdout, b"")
                self.assertFalse((self.work / "calls.jsonl").exists())

    @unittest.skipUnless(BACKTEST.is_file(), "build a debug or release hl-backtest to check real replay")
    def test_market_replays_identically_across_ten_files(self):
        self.generate(self.recording, "--profile", "market", records=4003)
        self.generate(self.recording, "--profile", "market", "--files", "10", records=4003)
        pieces = sorted(self.work.glob("sample-*.hlrec.zst"))
        self.assertEqual(len(pieces), 10)
        for model in ("strict_trade_through", "l2_queue"):
            command = [BACKTEST, "run", *FLAGS, "--fill-model", model]
            single = json.loads(subprocess.check_output([*command, self.recording], timeout=30))
            split = json.loads(subprocess.check_output([*command, *pieces], timeout=30))
            self.assertEqual(single.pop("files"), 1)
            self.assertEqual(split.pop("files"), 10)
            self.assertEqual(single, split)
            self.assertGreater(single["fills"]["count"], 0)
            self.assertGreater(single["gaps"]["disconnected"], 0)
            self.assertEqual(single["skipped"]["decode_errors"], 0)
            book = single["book"]
            self.assertGreater(book["diffs_applied"], 0)
            self.assertEqual(book["diffs_applied"], single["events"]["l2_diffs"])
            self.assertEqual(book["snapshots_rejected"], 0)
            self.assertEqual(book["diffs_rejected"], 0)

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
