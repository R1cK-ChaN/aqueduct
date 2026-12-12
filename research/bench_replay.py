#!/usr/bin/env python3
"""Generate a synthetic SYNTH recording and benchmark testnet replay builds."""

import argparse
import base64
from contextlib import ExitStack, contextmanager
import hashlib
from itertools import cycle
import json
import os
from pathlib import Path
import random
import re
from statistics import median
import subprocess
import sys
import tempfile
import zlib

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from feed_timing import HEADER, MAX_PAYLOAD_LEN, NS_PER_MS, iter_records


START_MS = 1_000_000
START_MID = 100
COIN = "SYNTH"
COINS = (COIN, "SYNTH1", "SYNTH2", "SYNTH3", "SYNTH4", "SYNTH5")
DEPTH = 14
USERS = ["0x" + digit * 40 for digit in ("1", "2")]
TIMES = ("read_decode_ms", "replay_ms", "total_ms", "cpu_ms")
METRICS = (*TIMES, "peak_rss_bytes")
REPORT_HELP = """\
Compare two release builds on one recording. Runs alternate in --binary order.

  python3 -I research/bench_replay.py generate --profile market \\
    --records 2000000 --seed 1 --out tape.hlrec.zst
  python3 -I research/bench_replay.py run --binary old --binary new \\
    --recording tape.hlrec.zst --repeat 5 -- \\
    --network testnet --coin SYNTH --half-spread 1 --qty 1 --order-latency-ms 2 \\
    --report-latency-ms 1 --maker-fee-bps 0

The report identifies each input and binary by SHA-256. Every run must match
the first run's stdout and any --session-out or --account-out files byte for
byte, except for the top-level commit and dirty values in the session's first
row (start). Output sizes count all bytes from each build's first run. Only
the first run keeps its files. record_count excludes every file_open header.

Compare min, median and max for engine read_decode_ms, replay_ms, their sum
total_ms, whole-process cpu_ms (user + system) and peak_rss_bytes. Each rate
is records per second at the median time. For two builds median_ratio is new
divided by old, so 0.8 means 20% less time or memory. Zero divisors give null.
If the difference is small relative to the run-to-run spread, repeat on a
quiet machine before attributing it to the build."""


def encode(message):
    return json.dumps(message, separators=(",", ":")).encode("ascii")


def write_record(stream, kind, index, message):
    payload = encode(message)
    stream.write(HEADER.pack(len(payload), kind, (START_MS + index) * NS_PER_MS, index * NS_PER_MS))
    stream.write(payload)


def write_recording(stream, sequence, start, end, frames):
    write_record(stream, 1, start, {
        "event": "file_open", "format": 1, "source": "hl",
        "url": "wss://api.hyperliquid-testnet.xyz/ws", "recorder_version": "synthetic",
        "process_start_wall_ns": START_MS * NS_PER_MS, "file_seq": sequence,
    })
    for index in range(start + 1, end + 1):
        kind, message = next(frames)
        write_record(stream, kind, index, message)


def level(price, size="3"):
    return {"px": str(price), "sz": size, "n": 1}


def quote(coin, stamp, mid, size="3"):
    levels = [level(mid - 1, size), level(mid + 1, size)]
    return {"channel": "bbo", "data": {"coin": coin, "time": stamp, "bbo": levels}}


def trade(coin, stamp, side, price, tid):
    return {
        "coin": coin, "time": stamp, "side": side, "sz": "1", "px": str(price),
        "tid": tid, "hash": f"0x{tid:064x}", "users": USERS,
    }


def quote_records(records, seed):
    rng = random.Random(seed)
    mid = START_MID
    for index in range(1, records + 1):
        stamp = START_MS + index
        if index % 2:
            mid = max(50, min(150, mid + rng.choice((-1, 1))))
            yield 2, quote(COIN, stamp, mid)
        else:
            side = rng.choice(("A", "B"))
            price = mid + 1 if side == "B" else mid - 1
            yield 2, {"channel": "trades", "data": [trade(COIN, stamp, side, price, index)]}


def book_update(coin, stamp, mids, rng):
    """Shift each contiguous side one tick, removing its old edge first (HL-71 to HL-73)."""
    offsets = range(1, DEPTH + 1)
    if coin not in mids:
        mids[coin] = START_MID
        levels = [[level(START_MID + sign * offset) for offset in offsets] for sign in (-1, 1)]
        return {"s": {"coin": coin, "time": stamp, "levels": levels}}

    step = rng.choice((-1, 1))
    if not 50 <= mids[coin] + step <= 150:
        step = -step
    mids[coin] += step
    removals = [[DEPTH - 1], [0]] if step > 0 else [[0], [DEPTH - 1]]
    sets = [
        [{"p": str(mids[coin] + sign * offset), "s": f"1.{rng.randrange(1_000_000):06d}"}
         for offset in offsets]
        for sign in (-1, 1)
    ]
    diff = {"c": coin, "t": stamp, "l": sets, "r": removals}
    packed = zlib.compress(encode(diff), level=1, wbits=-15)
    return {"c": base64.b64encode(packed).decode("ascii")}


def market_records(records, seed):
    rng = random.Random(seed)
    coins = cycle(COINS)
    mids = {}
    gaps = {records * part // 4 for part in (1, 2, 3)} if records >= 100 else set()
    for index in range(1, records + 1):
        if index in gaps:
            mids.clear()
            yield 1, {"event": "disconnected", "reason": "synthetic"}
            continue
        if index - 1 in gaps:
            yield 1, {"event": "connected"}
            continue
        stamp = START_MS + index
        channel = rng.randrange(100) if index > 1 else 0
        if channel >= 90:
            yield 2, {"channel": "other", "data": {"time": stamp}}
            continue
        coin = next(coins)
        mid = mids.get(coin, START_MID)
        if channel < 63:
            yield 2, quote(coin, stamp, mid, str(rng.randint(1, 5)))
        elif channel < 80:
            yield 2, {"channel": "l2", "data": book_update(coin, stamp, mids, rng)}
        else:
            side = rng.choice(("A", "B"))
            direction = 1 if side == "B" else -1
            count = 5 if rng.randrange(5) < 2 else 4
            trades = [
                trade(coin, stamp, side, mid + direction * (1 + offset // 3), index * 5 + offset)
                for offset in range(count)
            ]
            yield 2, {"channel": "trades", "data": trades}


@contextmanager
def output_stream(path):
    with path.open("wb") as output:
        if not path.name.endswith(".zst"):
            yield output
            return
        with subprocess.Popen(["zstd", "-q", "-3", "-T1", "--check", "-c"],
                              stdin=subprocess.PIPE, stdout=output) as compressor:
            with compressor.stdin as stream:
                yield stream
            if compressor.wait():
                raise ValueError("zstd compression failed")


def generate(path, records, seed, profile, files):
    frames = market_records(records, seed) if profile == "market" else quote_records(records, seed)
    with tempfile.TemporaryDirectory(dir=path.parent) as staging:
        for sequence in range(files):
            name = path.name
            if files > 1:
                suffix = "".join(path.suffixes)
                name = f"{name.removesuffix(suffix)}-{sequence:0{len(str(files))}d}{suffix}"
            start = records * sequence // files
            end = records * (sequence + 1) // files
            with output_stream(Path(staging) / name) as stream:
                write_recording(stream, sequence, start, end, frames)
        for staged in Path(staging).iterdir():
            staged.replace(path.parent / staged.name)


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


def comparable_start(line):
    """Skip top-level build values without reformatting any other JSON."""
    decoder = json.JSONDecoder()
    try:
        text = line.decode()
        row = decoder.decode(text)
    except ValueError:
        return line
    if not isinstance(row, dict) or row.get("kind") != "start":
        return line

    member = re.compile(r"\s*[{,]\s*")
    colon = re.compile(r"\s*:\s*")
    position = kept = 0
    parts = []
    while match := member.match(text, position):
        key, position = decoder.raw_decode(text, match.end())
        start = colon.match(text, position).end()
        _, position = decoder.raw_decode(text, start)
        if key in ("commit", "dirty"):
            parts.append(text[kept:start] + "null")
            kept = position
    parts.append(text[kept:])
    return "".join(parts).encode()


def sha256(path, *, session=False):
    with path.open("rb") as source:
        digest = hashlib.sha256()
        if session:
            digest.update(comparable_start(source.readline()))
        return hashlib.file_digest(source, lambda: digest).hexdigest()


def measure(command, label):
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        with subprocess.Popen(command, stdout=stdout, stderr=stderr) as child:
            _, status, usage = os.wait4(child.pid, 0)
            child.returncode = os.waitstatus_to_exitcode(status)
        stderr.seek(0)
        diagnostics = stderr.read()
        if child.returncode:
            detail = diagnostics.decode(errors="replace").strip()
            raise ValueError(f"{label} exited {child.returncode}: {detail}")
        read = milliseconds(diagnostics, "read_decode_ms", label)
        replay = milliseconds(diagnostics, "replay_ms", label)
        metrics = {
            "read_decode_ms": read, "replay_ms": replay, "total_ms": read + replay,
            "cpu_ms": round(1000 * (usage.ru_utime + usage.ru_stime), 3),
            "peak_rss_bytes": usage.ru_maxrss * (1 if sys.platform == "darwin" else 1024),
        }
        size = os.fstat(stdout.fileno()).st_size
        stdout.seek(0)
        return metrics, (size, hashlib.file_digest(stdout, "sha256").hexdigest())


def run_once(binary, flags, recordings, label, first):
    options = flags[::2]
    flags = flags.copy()
    paths = {}
    with ExitStack() as stack:
        for name in ("session", "account"):
            option = f"--{name}-out"
            if option not in options:
                continue
            index = 2 * options.index(option) + 1
            path = Path(flags[index])
            if not first:
                directory = stack.enter_context(tempfile.TemporaryDirectory(dir=path.parent))
                path = Path(directory) / path.name
                flags[index] = path
            paths[name] = path

        metrics, stdout = measure([binary.resolve(), "run", *flags, *recordings], label)
        outputs = {"stdout": stdout}
        for name, path in paths.items():
            outputs[name] = (path.stat().st_size, sha256(path, session=name == "session"))
        return metrics, outputs


def benchmark(binaries, recordings, repeat, flags):
    count = sum(record_count(path) for path in recordings)
    inputs = [{"path": str(path), "sha256": sha256(path)} for path in recordings]
    paths = [path.resolve() for path in recordings]
    rows = [{"binary": str(binary), "sha256": sha256(binary), "record_count": count}
            for binary in binaries]

    samples = [{metric: [] for metric in METRICS} for _ in binaries]
    reference = {}
    for repetition in range(1, repeat + 1):
        for binary, timings, row in zip(binaries, samples, rows):
            label = f"{binary} run {repetition}"
            metrics, outputs = run_once(binary, flags, paths, label, not reference)
            for name, (size, digest) in outputs.items():
                if digest != reference.setdefault(name, digest):
                    raise ValueError(f"{label}: {name} differs from {binaries[0]} run 1")
                if repetition == 1:
                    row[f"{name}_bytes"] = size
            for metric, value in metrics.items():
                timings[metric].append(value)

    for row, timings in zip(rows, samples):
        for metric, values in timings.items():
            middle = median(values)
            row[metric] = {"min": min(values), "median": middle, "max": max(values)}
            if metric in TIMES:
                row[metric]["records_per_second"] = ratio(1000 * count, middle)
            else:
                row[metric]["samples"] = values
    report = {"recordings": inputs, "binaries": rows}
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
    generate_cmd.add_argument("--profile", choices=("quotes", "market"), default="quotes",
                              help="alternate SYNTH quotes and trades (default), or mix six coins, "
                                   "compressed book updates, trade batches, other channels and gaps")
    generate_cmd.add_argument("--files", type=positive_int, default=1,
                              help="split one stream into N files, e.g. tape-00.hlrec.zst through "
                                   "tape-09.hlrec.zst for --files 10 --out tape.hlrec.zst")
    generate_cmd.add_argument("--records", type=positive_int, required=True,
                              help="total records across all files, excluding file_open headers")
    generate_cmd.add_argument("--seed", type=int, required=True, help="integer random-walk seed")
    generate_cmd.add_argument("--out", type=Path, required=True,
                              help="write raw bytes, or use a .zst name for hl-backtest")
    run_cmd = commands.add_parser("run", help="measure repeated, interleaved hl-backtest runs",
                                  description="Check outputs and compare replay time and peak memory.",
                                  epilog=REPORT_HELP,
                                  formatter_class=argparse.RawDescriptionHelpFormatter)
    run_cmd.add_argument("--binary", type=Path, action="append", required=True,
                         help="hl-backtest executable path (repeat for more builds)")
    run_cmd.add_argument("--recording", type=Path, action="extend", nargs="+", required=True,
                         help="one or more input files for every build (repeatable)")
    run_cmd.add_argument("--repeat", type=positive_int, required=True, help="runs per build")
    run_cmd.add_argument("flags", nargs=argparse.REMAINDER, metavar="-- FLAGS",
                         help="pass hl-backtest run options as --option value pairs after --")
    args = parser.parse_args()
    try:
        if args.command == "generate":
            if args.files > args.records:
                parser.error("--files cannot exceed --records")
            generate(args.out, args.records, args.seed, args.profile, args.files)
        else:
            if args.flags and args.flags[0] != "--":
                parser.error("put hl-backtest flags after --")
            flags = args.flags[1:]
            if len(flags) % 2 or any(
                option == "--" or not option.startswith("--") for option in flags[::2]
            ):
                parser.error("pass recordings with --recording and only --option value pairs after --")
            report = benchmark(args.binary, args.recording, args.repeat, flags)
            print(json.dumps(report, allow_nan=False))
    except (OSError, ValueError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
