#!/usr/bin/env python3
"""Generate a synthetic SYNTH recording for a testnet replay benchmark."""

import argparse
import json
from pathlib import Path
import random
import struct
import subprocess
import tempfile


HEADER = struct.Struct("<IBqQ")
START_MS = 1_000_000
NS_PER_MS = 1_000_000
COIN = "SYNTH"
USERS = ["0x" + digit * 40 for digit in ("1", "2")]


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


def positive_int(value):
    number = int(value)
    if number < 1:
        raise argparse.ArgumentTypeError("expected a positive integer")
    return number


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    generate_cmd = commands.add_parser("generate", help="write a seeded SYNTH recording")
    generate_cmd.add_argument("--records", type=positive_int, required=True,
                              help="number of frames after file_open, alternating BBO and trade")
    generate_cmd.add_argument("--seed", type=int, required=True, help="integer random-walk seed")
    generate_cmd.add_argument("--out", type=Path, required=True,
                              help="write raw bytes, or use a .zst name for hl-backtest")
    args = parser.parse_args()
    try:
        generate(args.out, args.records, args.seed)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
