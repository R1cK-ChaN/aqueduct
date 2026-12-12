"""Exercise the session table CLI with writer fixtures and synthetic sessions."""

import ast
import csv
import json
import runpy
import re
import subprocess
import sys
import tempfile
import unittest
from collections import Counter
from pathlib import Path
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "research" / "session_tables.py"
FIXTURES = ROOT / "crates" / "hl-backtest" / "tests"


def fixture(name):
    return [json.loads(line) for line in (FIXTURES / name).read_text().splitlines()]


def encode(row):
    return json.dumps(row, separators=(",", ":")) + "\n"


def synthetic_start():
    start = fixture("checkpoint-session.jsonl")[0]
    return {**start, "network": "testnet", "source": "synthetic", "coin": "SYNTH", "instrument": "37"}


def action(variant, order, **fields):
    return {"kind": "action", "variant": variant, "instrument": "37",
            "cloid": f"0x{order:032x}", **fields}


def report(variant, order, **fields):
    return {"kind": "report", "instrument": "37", "cloid": f"0x{order:032x}",
            "variant": variant, **fields}


def place(order, side, px, qty):
    return action("place", order, side=side, px=px, qty=qty, tif="gtc", reduce_only=False)


def fill(order, tid, side, px, qty, liquidity="maker", fee="0"):
    return report("filled", order, tid=str(tid), oid=str(order), side=side, px=px,
                  qty=qty, liquidity=liquidity, fee=fee)


def cells(row, columns):
    values = []
    for key in columns:
        value = row.get(key)
        if value is None:
            value = ""
        elif isinstance(value, bool):
            value = json.dumps(value)
        values.append(value)
    return values


class SessionTablesTests(unittest.TestCase):
    def setUp(self):
        target = ROOT / "target"
        target.mkdir(exist_ok=True)
        work = tempfile.TemporaryDirectory(dir=target)
        self.addCleanup(work.cleanup)
        self.work = Path(work.name)
        self.output = self.work / "tables"

    def run_script(self, *args):
        return subprocess.run(
            [sys.executable, "-I", "-B", SCRIPT, *args], cwd=self.work,
            capture_output=True, text=True,
        )

    def export(self, source, output=None):
        result = self.run_script(source, "--out", output or self.output)
        self.assertEqual(result.returncode, 0, result.stderr)

    def assert_invalid(self, path, output, line):
        result = self.run_script(path, "--out", output)
        self.assertNotEqual(result.returncode, 0)
        self.assertRegex(result.stderr, rf"\bline {line}\b")
        self.assertFalse(output.exists())

    def table(self, name):
        with (self.output / name).open(encoding="utf-8", newline="") as handle:
            return list(csv.DictReader(handle))

    def metadata(self):
        return json.loads((self.output / "session.json").read_text())

    def write_order_session(self, decisions):
        rows = [synthetic_start()]
        for seq, row in enumerate(decisions):
            timed = {"kind": row["kind"], "seq": str(seq), "ts_local_ns": str(100 + seq)}
            if row["kind"] == "report":
                timed["ts_exch_ns"] = str(90 + seq)
            rows.append({**timed, **row})
        path = self.work / "session.jsonl.part"
        path.write_text("".join(map(encode, rows)), encoding="utf-8")
        return path

    def test_session_file_conformance(self):
        read_session = runpy.run_path(str(SCRIPT))["read_session"]
        cases = json.loads((ROOT / "docs/session-file-conformance.json").read_text())
        reference = " ".join((ROOT / "docs/session-file.md").read_text().split())
        path = self.work / "session.jsonl"
        for case in cases:
            with self.subTest(case=case["name"]):
                lines = (FIXTURES / case["fixture"]).read_text().splitlines(keepends=True)
                if "start_fixture" in case:
                    lines[0] = (FIXTURES / case["start_fixture"]).read_text()
                if "replace" in case:
                    before, after = case["replace"]
                    index = case["at"]
                    self.assertEqual(lines[index].count(before), 1)
                    lines[index] = lines[index].replace(before, after)
                elif "insert" in case:
                    lines.insert(case["at"], case["insert"] + "\n")
                path.write_text("".join(lines), encoding="utf-8")
                if case["valid"]:
                    read_session(path)
                else:
                    self.assertIn(case["rule"], reference)
                    with self.assertRaisesRegex(ValueError, rf"^line {case['at'] + 1}:"):
                        read_session(path)

    def test_backtest_fixture_preserves_all_action_and_report_variants(self):
        name = "expected-session.jsonl"
        rows = fixture(name)
        self.export(FIXTURES / name)
        metadata = self.metadata()
        self.assertEqual(metadata["start"], rows[0])
        self.assertEqual(metadata["end"], rows[-1])
        self.assertEqual(Counter(metadata["counts"]["kind"]), Counter(r["kind"] for r in rows))
        for kind in ("action", "report"):
            expected = [r for r in rows if r["kind"] == kind]
            counts = metadata["counts"]["variant"][kind]
            self.assertEqual(Counter(counts), Counter(r["variant"] for r in expected))
            actual = self.table(f"{kind}s.csv")
            all_fields = set().union(*(r.keys() for r in expected))
            self.assertEqual(set(actual[0]), all_fields)
            columns = list(actual[0])
            self.assertEqual([list(r.values()) for r in actual], [cells(r, columns) for r in expected])
        last_fill = self.table("fills.csv")[-1]
        for field in ("position", "cash", "fees"):
            self.assertEqual(last_fill[field], rows[-1]["pnl"][field])

    def test_checkpoint_fixture_preserves_physical_order_and_payloads(self):
        name = "checkpoint-session.jsonl"
        self.export(FIXTURES / name)
        self.assertEqual(self.table("orders.csv"), [])
        self.assertEqual(self.table("fills.csv"), [])
        expected = [r for r in fixture(name) if r["kind"] in ("gap", "checkpoint")]
        actual = self.table("other.csv")
        self.assertEqual(len(actual), len(expected))
        for row, source in zip(actual, expected):
            time_field = "cutoff_ns" if source["kind"] == "checkpoint" else "ts_local_ns"
            self.assertEqual((row["kind"], row["seq"], row["ts_local_ns"]),
                             (source["kind"], source.get("seq", ""), source[time_field]))
            fields = {k: v for k, v in source.items() if k not in ("kind", "seq", time_field)}
            self.assertEqual(json.loads(row["fields"]), fields)
            self.assertEqual(row["fields"], json.dumps(json.loads(row["fields"]), separators=(",", ":")))

    def test_l2_decode_error_exports_the_failed_record_position(self):
        raw = {"file_index": "1", "record_index": "12"}
        gap = {"kind": "gap", "seq": "0", "cause": "l2_decode_error", "instrument": "37",
               "ts_local_ns": "100", "raw": raw}
        path = self.work / "session.jsonl.part"
        path.write_text(encode(synthetic_start()) + encode(gap), encoding="utf-8")
        self.export(path)
        row, = self.table("other.csv")
        self.assertEqual(row["kind"], "gap")
        self.assertEqual(json.loads(row["fields"]),
                         {"cause": "l2_decode_error", "instrument": "37", "raw": raw})

    def test_invalid_rows_report_the_line_and_leave_no_directory(self):
        rows = fixture("expected-session.jsonl")
        start, first = rows[:2]
        prefix = encode(start) + encode(first)
        second = {**first, "seq": "1"}
        filled = {**next(r for r in rows if r.get("variant") == "filled"), "seq": "1"}
        end = dict(rows[-1])
        end["pnl"] = {k: v for k, v in end["pnl"].items() if k != "position"}
        checkpoint_prefix = "".join(map(encode, fixture("checkpoint-session.jsonl")[:5]))
        bad_inputs = {
            "empty session": ("", 1),
            "first row": (encode(first), 1),
            "unsupported version": (encode({**start, "schema_version": 3}), 1),
            "missing rules": (encode({**start, "schema_version": 2}), 1),
            "missing simulator setting": (encode({**start, "sim": {
                k: v for k, v in start["sim"].items() if k != "order_latency_ns"
            }}), 1),
            "missing strategy setting": (encode({**start, "strategy_name": "fixed_spread",
                                                 "strategy": {"qty_base": "1"}}), 1),
            "invalid JSON": (prefix + "{\n", 3),
            "noninteger JSON number": (encode(start).replace('"kind":"start"', '"kind":"start","extra":[1e400]'), 1),
            "unfinished row": (prefix + "{", 3),
            "after checkpoint": (checkpoint_prefix + "{\n", 6),
            "duplicate field": (prefix + encode(second).replace('"seq":"1"', '"seq":"1","seq":"1"'), 3),
            "non-object": (prefix + encode([]), 3),
            "duplicate start": (prefix + encode(start), 3),
            "after end": (prefix + encode(rows[-1]) + encode(second), 4),
            "unknown kind": (prefix + encode({**second, "kind": "price"}), 3),
            "unknown action": (prefix + encode({**second, "variant": "replace"}), 3),
            "unknown report": (prefix + encode({**filled, "variant": "expired"}), 3),
            "missing action quantity": (prefix + encode({k: v for k, v in second.items() if k != "qty"}), 3),
            "missing fill fee": (prefix + encode({k: v for k, v in filled.items() if k != "fee"}), 3),
            "missing final position": (prefix + encode(end), 3),
            "skipped sequence": (prefix + encode({**second, "seq": "3"}), 3),
            "reused sequence": (prefix + encode({**second, "seq": "0"}), 3),
            "nonboolean reduce flag": (prefix + encode({**second, "reduce_only": "false"}), 3),
            "numeric fill fee": (prefix + encode({**filled, "fee": 0}), 3),
            "excess decimal places": (prefix + encode({**filled, "qty": "0.000000001"}), 3),
            "inexact fill notional": (prefix + encode({**filled, "px": "0.00000001", "qty": "0.5"}), 3),
        }
        rule = {"effective_from": "0", "sz_decimals": 2, "asset_id": "18"}
        version_two = {**synthetic_start(), "schema_version": 2}
        for label, history in {
            "empty history": [], "duplicate start time": [rule, rule],
            "unordered history": [rule, {**rule, "effective_from": "-1"}],
            "missing rule field": [{"effective_from": "0", "sz_decimals": 2}],
            "reordered rule fields": [{"asset_id": "18", "sz_decimals": 2, "effective_from": "0"}],
            "wrong start type": [{**rule, "effective_from": 0}],
            "start overflow": [{**rule, "effective_from": str(1 << 63)}],
            "boolean precision": [{**rule, "sz_decimals": False}],
            "excess precision": [{**rule, "sz_decimals": 7}],
            "noncanonical asset": [{**rule, "asset_id": "018"}],
            "asset overflow": [{**rule, "asset_id": str(1 << 64)}],
        }.items():
            bad_inputs[label] = (encode({**version_two, "rules": history}), 1)
        path = self.work / "input.jsonl.part"
        for label, (data, line) in bad_inputs.items():
            with self.subTest(case=label):
                path.write_text(data, encoding="utf-8")
                self.assert_invalid(path, self.work / label, line)
        sealed = self.work / "sealed.jsonl"
        sealed.write_text(checkpoint_prefix, encoding="utf-8")
        self.assert_invalid(sealed, self.output, 6)

    def test_scan_checks_fills_with_and_without_tables(self):
        reader = runpy.run_path(str(SCRIPT))
        for px, qty, error in [
            ("0.00000002", "0.5", None),
            ("0.00000001", "0.5", "fill notional is inexact"),
            ("1", "0", "fill qty must be positive"),
            ("1", "-1", "fill qty must be positive"),
            ("90000000000", "2", "fixed-point amount out of range"),
        ]:
            source = self.write_order_session([fill(1, 1, "buy", px, qty)])
            for consume in (None, reader["Tables"]().add):
                with self.subTest(px=px, qty=qty, with_tables=bool(consume)), source.open("rb") as stream:
                    if error is None:
                        reader["scan_session"](stream, consume, sealed=False)
                    else:
                        with self.assertRaisesRegex(ValueError, f"^line 2: {error}"):
                            reader["scan_session"](stream, consume, sealed=False)

    def test_acceptance_records_the_first_answer_without_reopening_an_order(self):
        self.export(self.write_order_session([
            place(1, "buy", "4", "2"), report("accepted", 1, oid="1"),
            place(2, "buy", "4", "2"), fill(2, 1, "buy", "4", "1"),
            report("accepted", 2, oid="2"),
            place(3, "buy", "4", "2"), fill(3, 2, "buy", "4", "2"),
            report("accepted", 3, oid="3"),
            place(4, "buy", "4", "2"), action("cancel", 4),
            report("canceled", 4, reason="requested"), report("accepted", 4, oid="4"),
        ]))
        columns = ("first_answer_ts_local_ns", "first_answer", "filled_qty", "final_state")
        self.assertEqual([cells(row, columns) for row in self.table("orders.csv")], [
            ["101", "accepted", "0", "open"],
            ["104", "accepted", "1", "open"],
            ["107", "accepted", "2", "filled"],
            ["111", "accepted", "0", "canceled"],
        ])

    def test_delivered_fills_and_confirmed_order_changes(self):
        source = self.write_order_session([
            place(1, "buy", "12", "4"),
            report("accepted", 1, oid="1"),
            fill(1, 1, "buy", "12", "0.5", "maker", "-0.01"),
            action("modify", 1, px="13", qty="1.25"),
            report("modified", 1, px="13", qty="1.25"),
            action("modify", 1, px="12.5", qty="2"),
            report("modify_rejected", 1, reason="invalid_order"),
            fill(1, 2, "buy", "13", "1.25", "taker", "0.02"),
            place(2, "sell", "14", "2"),
            report("accepted", 2, oid="2"),
            fill(2, 3, "sell", "14", "1", "taker", "0.04"),
            action("cancel", 2),
            report("canceled", 2, reason="requested"),
            place(3, "buy", "1", "1"),
            report("rejected", 3, reason="below_min_notional"),
            place(4, "sell", "20", "1"),
            {"kind": "action", "variant": "cancel_all", "instrument": None},
        ])
        self.export(source)
        self.assertIsNone(self.metadata()["end"])
        places = [r for r in self.table("actions.csv") if r["variant"] == "place"]
        self.assertEqual(cells(places[0], ("px", "qty")), ["12", "4"])
        orders = self.table("orders.csv")
        self.assertEqual([{k: o[k] for k in p} for o, p in zip(orders, places)], places)
        columns = ("first_answer_ts_local_ns", "first_answer", "modifies", "fills", "rejected_modifies",
                   "filled_qty", "avg_fill_px", "final_state", "first_ts_local_ns", "last_ts_local_ns")
        self.assertEqual([cells(row, columns) for row in orders], [
            ["101", "accepted", "2", "2", "1", "1.75", "12.71428571", "filled", "100", "107"],
            ["109", "accepted", "0", "1", "0", "1", "14", "canceled", "108", "112"],
            ["114", "rejected", "0", "0", "0", "0", "", "rejected", "113", "114"],
            ["", "", "0", "0", "0", "0", "", "open", "115", "115"],
        ])
        fills = self.table("fills.csv")
        reports = [r for r in self.table("reports.csv") if r["variant"] == "filled"]
        self.assertEqual(cells(reports[0], ("px", "qty", "fee")), ["12", "0.5", "-0.01"])
        for actual, original in zip(fills, reports):
            for key, value in original.items():
                if value:
                    self.assertEqual(actual[key], value)
        self.assertEqual([cells(r, ("seq", "position", "cash", "fees")) for r in fills], [
            ["2", "0.5", "-6", "-0.01"],
            ["7", "1.75", "-22.25", "0.01"],
            ["10", "0.75", "-8.25", "0.05"],
        ])

    def test_unknown_order_and_pending_cancel_keep_observed_state(self):
        self.export(self.write_order_session([
            action("cancel", 9),
            report("cancel_rejected", 9, reason="unknown_order"),
            place(2, "sell", "5", "2"),
            report("accepted", 2, oid="2"),
            fill(2, 1, "sell", "5", "1"),
            action("cancel", 2),
            action("modify", 9, px="3", qty="1"),
            report("modify_rejected", 9, reason="unknown_order"),
        ]))
        unknown, resting = self.table("orders.csv")
        self.assertEqual(unknown["cloid"], f"0x{9:032x}")
        first_place = next(r for r in self.table("actions.csv") if r["variant"] == "place")
        for field in first_place:
            if field != "cloid":
                self.assertEqual(unknown[field], "", field)
        self.assertEqual(cells(unknown, ("first_ts_local_ns", "last_ts_local_ns", "first_answer",
                                        "modifies", "rejected_modifies", "final_state")),
                         ["100", "107", "", "1", "1", ""])
        self.assertEqual(cells(resting, ("cloid", "final_state", "filled_qty")),
                         [first_place["cloid"], "open", "1"])
        self.assertEqual(cells(self.table("fills.csv")[0], ("position", "cash", "fees")), ["-1", "5", "0"])

    def test_duplicate_placement_preserves_the_first_place_and_answer(self):
        self.export(self.write_order_session([
            place(1, "buy", "3", "2"), report("accepted", 1, oid="1"),
            place(1, "buy", "4", "1"), report("rejected", 1, reason="duplicate_client_order_id"),
        ]))
        order, = self.table("orders.csv")
        fields = ("px", "qty", "first_answer", "first_answer_ts_local_ns", "last_ts_local_ns")
        self.assertEqual(cells(order, fields), ["3", "2", "accepted", "101", "103"])

    def test_weighted_prices_round_half_to_even_in_both_directions(self):
        prices = ["90071992.54740992", "90071992.54740993", "90071992.54740994"]
        decisions = []
        for order, (lower, upper) in enumerate(zip(prices, prices[1:]), 1):
            decisions.extend([
                place(order, "buy", upper, "2"), report("accepted", order, oid=str(order)),
                fill(order, 2 * order - 1, "buy", lower, "1"), fill(order, 2 * order, "buy", upper, "1"),
            ])
        self.export(self.write_order_session(decisions))
        self.assertEqual([r["avg_fill_px"] for r in self.table("orders.csv")], [prices[0], prices[2]])

    def test_version_two_paper_diagnostic_between_timer_rows(self):
        start = {**synthetic_start(), "schema_version": 2, "rules": [
            {"effective_from": "-100", "sz_decimals": 2, "asset_id": "18"},
            {"effective_from": "100", "sz_decimals": 3, "asset_id": "19"},
        ]}
        observation = {"callbacks": 2, "first_input": "0", "last_input": "1",
                       "max_lag_ns": "4", "max_lag_input": "1", "max_duration_ns": "3",
                       "max_duration_input": "0", "resident_memory_bytes": None}
        rows = [start,
                {"kind": "timer_set", "seq": "0", "timer_id": "3", "ts_local_ns": "1",
                 "deadline_ns": "2", "registration_order": "0"},
                {"kind": "diagnostic", "minute_start_ns": "0", **observation},
                {"kind": "timer_fired", "seq": "1", "timer_id": "3", "ts_local_ns": "2"}]
        path = self.work / "paper.jsonl.part"
        path.write_text("".join(map(encode, rows)), encoding="utf-8")
        self.export(path)
        self.assertEqual(self.metadata()["start"], start)
        other = self.table("other.csv")
        self.assertEqual([cells(r, ("kind", "seq", "ts_local_ns")) for r in other],
                         [["timer_set", "0", "1"], ["diagnostic", "", "0"], ["timer_fired", "1", "2"]])
        self.assertEqual([json.loads(r["fields"]) for r in other], [
            {"timer_id": "3", "deadline_ns": "2", "registration_order": "0"},
            observation, {"timer_id": "3"},
        ])

    def test_exports_are_byte_identical_and_use_lf(self):
        source = FIXTURES / "expected-session.jsonl"
        other = self.work / "again"
        self.export(source)
        self.export(source, other)
        expected = {"actions.csv", "reports.csv", "orders.csv", "fills.csv", "other.csv", "session.json"}
        self.assertEqual({p.name for p in self.output.iterdir()}, expected)
        self.assertEqual({p.name for p in other.iterdir()}, expected)
        for name in sorted(expected):
            contents = (self.output / name).read_bytes()
            self.assertEqual(contents, (other / name).read_bytes())
            self.assertNotIn(b"\r", contents)
            self.assertTrue(contents.endswith(b"\n"))

    def test_help_and_docstring_list_each_file_and_column(self):
        self.export(FIXTURES / "expected-session.jsonl")
        help_result = self.run_script("--help")
        self.assertEqual(help_result.returncode, 0, help_result.stderr)
        module_doc = ast.get_docstring(ast.parse(SCRIPT.read_text()))
        for path in self.output.iterdir():
            with path.open(encoding="utf-8", newline="") as handle:
                columns = next(csv.reader(handle)) if path.suffix == ".csv" else json.load(handle).keys()
            for text in (help_result.stdout, module_doc):
                _, heading, section = text.partition(f"\n{path.name}\n")
                self.assertTrue(heading, path.name)
                self.assertRegex(" ".join(section.split()), "^" + re.escape(", ".join(columns)) + r"(?![,\w])")

    def test_existing_empty_directory_is_rejected(self):
        existing = self.work / "existing"
        existing.mkdir()
        result = self.run_script(FIXTURES / "expected-session.jsonl", "--out", existing)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(list(existing.iterdir()), [])

    def test_a_write_failure_allows_retry_in_the_same_directory(self):
        source = FIXTURES / "expected-session.jsonl"
        tables = runpy.run_path(str(SCRIPT))["read_session"](source)
        open_file = Path.open

        def fail_on_second_table(path, *args, **kwargs):
            if path.name == "reports.csv":
                raise OSError("simulated write failure")
            return open_file(path, *args, **kwargs)

        with patch.object(Path, "open", fail_on_second_table):
            with self.assertRaisesRegex(OSError, "simulated write failure"):
                tables.write(self.output)
        self.assertFalse(self.output.exists())
        self.export(source)


if __name__ == "__main__":
    unittest.main()
