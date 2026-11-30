#!/usr/bin/env python3
"""Generate a synthetic SYNTH recording and benchmark testnet replay builds."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import random
from statistics import median
import subprocess
import sys
import tempfile

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from feed_timing import HEADER, MAX_PAYLOAD_LEN, NS_PER_MS, iter_records


START_MS = 1_000_000
COIN = "SYNTH"
USERS = ["0x" + digit * 40 for digit in ("1", "2")]
METRICS = ("read_decode_ms", "replay_ms", "total_ms")
REPORT_HELP = """\
The JSON binaries array follows --binary order. Each entry contains binary
(the supplied path), sha256 and record_count (physical records after file_open).
read_decode_ms, replay_ms and total_ms (their sum in each run) each contain
min, median, max and records_per_second (1000 * record_count / median).
For exactly two binaries, median_ratio divides the second build's median by
the first build's median for each metric. A zero denominator gives JSON null."""


def write_record(stream, kind, index, message):
    payload = json.dumps(message, separators=(",", ":")).encode("ascii")
    stream.write(HEADER.pack(len(payload), kind, (START_MS + index) * NS_PER_MS, index * NS_PER_MS))
    stream.write(payload)


def write_recording(stream, records, seed):
    write_record(stream, 1, 0, {
        "event": "file_open", "format": 1, "source": "hl",
        "url": "wss://api.hyperliquid-testnet.xyz/ws", "recorder_version": "synthetic",
        "process_start_wall_ns": START_MS * NS_PER_MS, "file_seq": 0,
    })
    rng = random.Random(seed)
    mid = 100
    for index in range(1, records + 1):
        stamp = START_MS + index
        if index % 2:
            mid = max(50, min(150, mid + rng.choice((-1, 1))))
            levels = [{"px": str(price), "sz": "3", "n": 1} for price in (mid - 1, mid + 1)]
            frame = {"channel": "bbo", "data": {"coin": COIN, "time": stamp, "bbo": levels}}
        else:
            side = rng.choice(("A", "B"))
            frame = {"channel": "trades", "data": [{
                "coin": COIN, "time": stamp, "side": side, "sz": "1",
                "px": str(mid + 1 if side == "B" else mid - 1),
                "tid": index, "hash": f"0x{index:064x}", "users": USERS,
            }]}
        write_record(stream, 2, index, frame)


def generate(path, records, seed):
    with tempfile.TemporaryDirectory(dir=path.parent) as staging:
        staged = Path(staging) / "recording"
        with staged.open("wb") as output:
            if path.name.endswith(".zst"):
                with subprocess.Popen(["zstd", "-q", "-3", "-T1", "--check", "-c"],
                                      stdin=subprocess.PIPE, stdout=output) as compressor:
                    with compressor.stdin as stream:
                        write_recording(stream, records, seed)
                    if compressor.wait():
                        raise ValueError("zstd compression failed")
            else:
                write_recording(output, records, seed)
        staged.replace(path)


def record_count(path):
    """Count input records once, outside the timed runs."""
    with path.open("rb") as source:
        if path.suffix == ".zst" or source.peek(4).startswith(b"\x28\xb5\x2f\xfd"):
            total = sum(1 for _ in iter_records(path))
        else:
            end = os.fstat(source.fileno()).st_size
            total = 0
            while header := source.read(HEADER.size):
                if len(header) != HEADER.size:
                    raise ValueError(f"{path}: truncated record header")
                length, kind, _, _ = HEADER.unpack(header)
                if kind not in (1, 2, 3, 4) or length > MAX_PAYLOAD_LEN:
                    raise ValueError(f"{path}: invalid record header")
                if source.seek(length, os.SEEK_CUR) > end:
                    raise ValueError(f"{path}: truncated record payload")
                total += 1
    if total == 0:
        raise ValueError(f"{path}: empty recording")
    return total - 1


def milliseconds(stderr, field, label):
    prefix = field.encode() + b"="
    values = [word[len(prefix):] for word in stderr.split() if word.startswith(prefix)]
    if len(values) != 1 or not values[0].isdigit():
        raise ValueError(f"{label}: expected one integer {field} on stderr")
    return int(values[0])


def ratio(numerator, denominator):
    return numerator / denominator if denominator else None


def benchmark(binaries, recording, repeat, flags):
    count = record_count(recording)
    rows = []
    for binary in binaries:
        with binary.open("rb") as source:
            digest = hashlib.file_digest(source, "sha256").hexdigest()
        rows.append({"binary": str(binary), "sha256": digest, "record_count": count})

    samples = [{metric: [] for metric in METRICS} for _ in binaries]
    reference = None
    for repetition in range(1, repeat + 1):
        for binary, timings in zip(binaries, samples):
            label = f"{binary} run {repetition}"
            result = subprocess.run([binary.resolve(), "run", *flags, recording.resolve()],
                                    capture_output=True)
            if result.returncode:
                detail = result.stderr.decode(errors="replace").strip()
                raise ValueError(f"{label} exited {result.returncode}: {detail}")
            if reference is None:
                reference = result.stdout
            elif result.stdout != reference:
                raise ValueError(f"{label}: stdout differs from {binaries[0]} run 1")
            read = milliseconds(result.stderr, "read_decode_ms", label)
            replay = milliseconds(result.stderr, "replay_ms", label)
            timings["read_decode_ms"].append(read)
            timings["replay_ms"].append(replay)
            timings["total_ms"].append(read + replay)

    for row, timings in zip(rows, samples):
        for metric, values in timings.items():
            middle = median(values)
            row[metric] = {"min": min(values), "median": middle, "max": max(values),
                           "records_per_second": ratio(1000 * count, middle)}
    report = {"binaries": rows}
    if len(rows) == 2:
        first, second = rows
        report["median_ratio"] = {
            metric: ratio(second[metric]["median"], first[metric]["median"]) for metric in METRICS
        }
    return report


def positive_int(value):
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("expected a positive integer")
    return number


def main():
    parser = argparse.ArgumentParser(description=__doc__, epilog=REPORT_HELP,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    generate_cmd = commands.add_parser("generate", help="write a seeded SYNTH recording")
    generate_cmd.add_argument("--records", type=positive_int, required=True,
                              help="number of frames after file_open, alternating BBO and trade")
    generate_cmd.add_argument("--seed", type=int, required=True, help="integer random-walk seed")
    generate_cmd.add_argument("--out", type=Path, required=True,
                              help="write raw bytes, or use a .zst name for hl-backtest")
    run_cmd = commands.add_parser("run", help="measure repeated, interleaved hl-backtest runs",
                                  description="Compare timings after checking every stdout byte.",
                                  epilog=REPORT_HELP,
                                  formatter_class=argparse.RawDescriptionHelpFormatter)
    run_cmd.add_argument("--binary", type=Path, action="append", required=True,
                         help="hl-backtest executable path (repeat for more builds)")
    run_cmd.add_argument("--recording", type=Path, required=True, help="input file for every build")
    run_cmd.add_argument("--repeat", type=positive_int, required=True, help="runs per build")
    run_cmd.add_argument("flags", nargs=argparse.REMAINDER, metavar="-- FLAGS",
                         help="pass hl-backtest run flags after --")
    args = parser.parse_args()
    try:
        if args.command == "generate":
            generate(args.out, args.records, args.seed)
        else:
            if args.flags and args.flags[0] != "--":
                parser.error("put hl-backtest flags after --")
            report = benchmark(args.binary, args.recording, args.repeat, args.flags[1:])
            print(json.dumps(report, allow_nan=False))
    except (OSError, ValueError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
