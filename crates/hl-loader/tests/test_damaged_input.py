"""Opt-in loader tests for damaged files. Requires zstd and disposable ClickHouse.

    cargo build -p hl-loader
    HLMM_TEST_CLICKHOUSE=1 python3 -I crates/hl-loader/tests/test_damaged_input.py
"""

import json
from pathlib import Path
import runpy
import subprocess
import unittest


rawlog = runpy.run_path(str(Path(__file__).with_name("test_rawlog_carry.py")))
encode = rawlog["encode"]
FIXTURES = Path(__file__).resolve().parents[2] / "hl-codec/tests/fixtures"
FILLS = FIXTURES / "archive_fills_20260601.jsonl"


def numbered_records():
    records, cuts = rawlog["synthetic_records"]()
    kind, wall, mono, payload = records[0]
    header = {**json.loads(payload), "file_seq": 0}
    return [(kind, wall, mono, json.dumps(header).encode()), *records[1:cuts[1]]]


class DamagedInputTest(rawlog["DisposableClickHouseTest"]):
    def setUp(self):
        for table in (*rawlog["WRITTEN_TABLES"], "dq_hourly", "dq_checks"):
            self.sql(f"TRUNCATE TABLE hl.{table}")

    def assert_failed_load(self, kind, path, first, last):
        result = self.cli("load", kind, path, expected_code=2)
        self.assertEqual(result[0]["status"], "failed")
        log = self.sql(
            "SELECT status, rows, toUnixTimestamp64Milli(ts_min), "
            "toUnixTimestamp64Milli(ts_max) FROM hl.ingest_log"
        )
        self.assertEqual(log.split(), ["failed", "0", str(first), str(last)])
        for table in (*rawlog["MARKET_TABLES"], "rawlog_state"):
            self.assertEqual(int(self.sql(f"SELECT count() FROM hl.{table}")), 0, table)

    def test_failed_archive_counts_once_on_its_exchange_day(self):
        line = (FIXTURES / "archive_l2_jup_20260601.jsonl").read_text().splitlines()[0]
        path = self.directory / "bad.jsonl"
        path.write_text(line + "\n{}\n")
        self.assert_failed_load("archive-l2", path, 1_780_304_398_828, 1_780_304_398_828)
        self.run_cli("check", "2026-06-01", expected_code=1)
        checks = self.sql(
            "SELECT compared, violations FROM hl.dq_checks FINAL "
            "WHERE day = '2026-06-01' AND check_name = 'load_problems'"
        )
        self.assertEqual(checks.split(), ["1", "1"])

    def test_failed_fills_keep_the_exchange_range_in_any_order(self):
        lines = FILLS.read_text().splitlines()
        path = self.directory / "bad-fills.jsonl"
        path.write_text(f"{lines[2]}\n{lines[1]}\n{{}}\n")
        self.assert_failed_load("node-fills", path, 1_780_304_842_491, 1_780_305_110_625)

    def test_checksum_failure_discards_rows_and_state_and_allows_retry(self):
        records = numbered_records()
        _, wall, mono, _ = records[-1]
        decoder_buffer_size = 1 << 20
        records.append((3, wall, mono, bytes(decoder_buffer_size)))
        intact = subprocess.check_output(["zstd", "-q", "--check", "-c"], input=encode(records))
        damaged = bytearray(intact)
        damaged[-1] ^= 1
        path = self.directory / "recording.zst"
        path.write_bytes(damaged)
        start = rawlog["START_MS"]
        self.assert_failed_load("rawlog", path, start - 1, start + 10)

        path.write_bytes(intact)
        loaded = self.cli("load", "rawlog", path)[0]
        self.assertEqual(loaded["status"], "loaded")
        self.assertEqual(loaded["rows"], {"ws_trades": 1, "bbo": 1, "l2_snapshot": 1})
        self.assertEqual(int(self.sql("SELECT count() FROM hl.rawlog_state")), 1)

    def test_drop_overflow_fails_only_that_file(self):
        records = numbered_records()
        _, wall, mono, _ = records[-1]
        drops = [
            (1, wall, mono, json.dumps({"event": "dropped", "count": count}).encode())
            for count in (2**64 - 1, 1)
        ]
        bad = self.directory / "overflow.hlrec"
        good = self.directory / "good.hlrec"
        bad.write_bytes(encode(records + drops))
        good.write_bytes(encode(records))
        results = self.cli("load", "rawlog", bad, good, expected_code=2)
        self.assertEqual([row["status"] for row in results], ["failed", "loaded"])
        self.assertEqual(results[1]["rows"]["l2_snapshot"], 1)

    def test_block_after_maximum_is_a_gap_and_the_next_file_loads(self):
        block = json.loads(FILLS.read_text().splitlines()[0])
        path = self.directory / "gap.jsonl"
        path.write_text("\n".join(
            json.dumps({**block, "block_number": height}) for height in (2**64 - 1, 0)
        ))
        gap, good = self.cli("load", "node-fills", path, FILLS)
        self.assertEqual(gap["counters"]["block_gaps"], 1)
        self.assertEqual(good["rows"]["fills"], 16)


if __name__ == "__main__":
    unittest.main(verbosity=2)
