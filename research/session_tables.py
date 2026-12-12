#!/usr/bin/env -S python3 -I -B
"""Export a backtest or paper session to flat tables in session order.

actions.csv
  kind, seq, ts_local_ns, variant, instrument, cloid, side, px, qty, tif,
  reduce_only
reports.csv
  kind, seq, ts_local_ns, ts_exch_ns, instrument, cloid, variant, oid, reason,
  tid, side, px, qty, liquidity, fee
orders.csv
  kind, seq, ts_local_ns, variant, instrument, cloid, side, px, qty, tif,
  reduce_only, first_answer_ts_local_ns, first_answer, modifies, fills,
  rejected_modifies, filled_qty, avg_fill_px, final_state, first_ts_local_ns,
  last_ts_local_ns
fills.csv
  kind, seq, ts_local_ns, ts_exch_ns, instrument, cloid, variant, tid, oid,
  side, px, qty, liquidity, fee, position, cash, fees
other.csv
  kind, seq, ts_local_ns, fields
session.json
  start, end, counts. counts.kind counts all rows by kind. counts.variant
  counts actions and reports separately by variant. An open session has a
  null end.

CSV cells are empty for absent or null fields. In other.csv, ts_local_ns
holds the diagnostic's minute_start_ns or the checkpoint's cutoff_ns for
those two row kinds. fields contains the remaining fields as compact JSON.

Orders appear in order of first mention. The place columns describe the
original request. first_answer is the first accepted or rejected report.
modifies counts requests and rejected_modifies counts modify_rejected reports.
avg_fill_px is the quantity-weighted mean, rounded half to even at eight
decimal places, or empty before the first fill. A confirmed modification
replaces the remaining quantity. final_state is open, filled, canceled or
rejected. A reference to an unknown order alone leaves its state empty.

After each fill, position is bought size minus sold size, cash is sale
proceeds minus purchase costs before fees, and fees sums the reported fees.
"""

import argparse
from collections import Counter
from contextlib import ExitStack
import csv
from dataclasses import dataclass
from fractions import Fraction
import json
from pathlib import Path
import re


ACTION_BASE = ("kind", "seq", "ts_local_ns", "variant")
ACTION_FIELDS = {
    "place": ("instrument", "cloid", "side", "px", "qty", "tif", "reduce_only"),
    "modify": ("instrument", "cloid", "px", "qty"),
    "cancel": ("instrument", "cloid"),
    "cancel_all": ("instrument",),
}
ACTION_COLUMNS = ACTION_BASE + ACTION_FIELDS["place"]
REPORT_BASE = ("kind", "seq", "ts_local_ns", "ts_exch_ns", "instrument", "cloid", "variant")
REPORT_FIELDS = {
    "accepted": ("oid",),
    "rejected": ("reason",),
    "filled": ("tid", "oid", "side", "px", "qty", "liquidity", "fee"),
    "modified": ("px", "qty"),
    "modify_rejected": ("reason",),
    "canceled": ("reason",),
    "cancel_rejected": ("reason",),
}
REPORT_COLUMNS = REPORT_BASE + ("oid", "reason", "tid", "side", "px", "qty", "liquidity", "fee")
OTHER_COLUMNS = ("kind", "seq", "ts_local_ns", "fields")
ORDER_COLUMNS = ACTION_COLUMNS + (
    "first_answer_ts_local_ns", "first_answer", "modifies", "fills", "rejected_modifies",
    "filled_qty", "avg_fill_px", "final_state", "first_ts_local_ns", "last_ts_local_ns",
)
FILL_COLUMNS = REPORT_BASE + REPORT_FIELDS["filled"] + ("position", "cash", "fees")
WORK = {"action", "report", "gap", "timer_set", "timer_fired"}
START_IDENTITY = ("kind", "schema_version", "commit", "dirty")
START_SETTINGS = ("driver", "network", "source", "coin", "instrument", "process_start_wall_ns",
                  "strategy_name", "strategy_tag", "strategy", "sim")
MODULE_IDENTITY = ("module_sha256", "module_abi", "wasm_profile", "wasmtime_version",
                   "runtime_target", "build_fuel", "event_fuel", "memory_bytes")
CORE_V1 = {
    "module_abi": 1, "wasm_profile": "core-v1", "wasmtime_version": "51.0.1",
    "build_fuel": 1_000_000_000, "event_fuel": 100_000_000, "memory_bytes": 268_435_456,
}
START_FIELDS = {
    1: START_IDENTITY + START_SETTINGS,
    2: START_IDENTITY + START_SETTINGS + ("rules",),
    4: START_IDENTITY + ("binary_sha256",) + START_SETTINGS + ("rules",),
    5: START_IDENTITY + MODULE_IDENTITY + START_SETTINGS + ("rules",),
}
ROW_FIELDS = {
    "gap": ("kind", "seq", "cause", "instrument", "ts_local_ns", "raw"),
    "timer_set": ("kind", "seq", "timer_id", "ts_local_ns", "deadline_ns", "registration_order"),
    "timer_fired": ("kind", "seq", "timer_id", "ts_local_ns"),
    "diagnostic": ("kind", "minute_start_ns", "callbacks", "first_input", "last_input",
                   "max_lag_ns", "max_lag_input", "max_duration_ns", "max_duration_input",
                   "resident_memory_bytes"),
    "checkpoint": ("kind", "cutoff_ns", "last_seq", "last_raw", "manifest", "late_print_misses"),
    "end": ("kind", "stop_ns", "last_raw", "manifest", "pnl", "open_orders", "pending_actions",
            "undelivered_reports", "outstanding_timers", "late_print_misses"),
}
PNL_FIELDS = ("excluded", "cash", "position", "mark_px", "mark_ts_exch_ns", "notional", "fees",
              "gross", "net", "max_abs_position", "min_net", "min_net_ts_exch_ns")
SCALE = 100_000_000


def checked_e8(units):
    if not -(2**63) <= units < 2**63:
        raise ValueError("fixed-point amount out of range")
    return units


def parse_e8(value):
    """Parse an exact number of 1e-8 units, including signed fees and cash."""
    if not isinstance(value, str):
        raise ValueError("expected a decimal string")
    match = re.fullmatch(r"(-?)(0|[1-9][0-9]*)(?:\.([0-9]*[1-9]))?", value)
    if not match or value == "-0":
        raise ValueError(f"invalid decimal {value!r}")
    sign, whole, fraction = match.groups()
    fraction = fraction or ""
    if len(fraction) > 8:
        raise ValueError(f"decimal exceeds eight places: {value!r}")
    units = int(whole) * SCALE + int(fraction.ljust(8, "0"))
    return checked_e8(-units if sign else units)


def format_e8(units):
    whole, fraction = divmod(abs(units), SCALE)
    sign = "-" if units < 0 else ""
    return f"{sign}{whole}.{fraction:08d}".rstrip("0").rstrip(".")


def check_json_numbers(value):
    # The session's only JSON numbers are integers. Nested objects have
    # already passed through unique_object when the decoder delivers them.
    if isinstance(value, list):
        for item in value:
            check_json_numbers(item)
    elif value is not None and not isinstance(value, (int, str, dict)):
        raise ValueError("expected an integer JSON number or a decimal string")


def unique_object(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError(f"duplicate field {key}")
        check_json_numbers(value)
        obj[key] = value
    return obj


def reject_constant(token):
    raise ValueError(f"invalid JSON number {token}")


ENUM_VALUES = {
    "driver": ("backtest", "paper"),
    "network": ("mainnet", "testnet"),
    "side": ("buy", "sell"),
    "tif": ("alo", "gtc", "ioc"),
    "liquidity": ("maker", "taker"),
    "cause": ("disconnected", "shutdown", "dropped", "process_change", "truncated", "l2_decode_error"),
}
REJECT_REASONS = ("would_cross", "below_min_notional", "invalid_order",
                  "duplicate_client_order_id", "unknown_order", "unsupported")
SIGNED_FIELDS = {"ts_local_ns", "ts_exch_ns", "deadline_ns", "process_start_wall_ns",
                 "effective_from", "minute_start_ns", "cutoff_ns", "stop_ns", "mark_ts_exch_ns",
                 "min_net_ts_exch_ns"}
UNSIGNED_FIELDS = {"seq", "instrument", "strategy_tag", "asset_id", "oid", "tid", "timer_id",
                   "registration_order", "first_input", "last_input", "max_lag_ns", "max_lag_input",
                   "max_duration_ns", "max_duration_input", "last_seq", "file_index",
                   "record_index", "file_seq"}
COUNT_FIELDS = {"callbacks", "resident_memory_bytes", "trades", "open_orders", "pending_actions",
                "undelivered_reports", "outstanding_timers", "sz_decimals"}
DECIMAL_FIELDS = {"px", "qty", "fee", "cash", "position", "mark_px", "notional", "fees",
                  "gross", "net", "max_abs_position", "min_net"}
NULLABLE_FIELDS = {"source", "process_start_wall_ns", "resident_memory_bytes", "last_seq",
                   "file_seq", "mark_px", "mark_ts_exch_ns", "min_net_ts_exch_ns"}


def check_field_order(obj, fields):
    if tuple(obj) != fields:
        raise ValueError(f"expected fields {', '.join(fields)} in order")


def check_fields(obj, fields, *, decode_amounts=False, exact=False):
    """Validate fields and decode action and report amounts to integer units."""
    if not isinstance(obj, dict):
        raise ValueError("expected a JSON object")
    for name in fields:
        if name not in obj:
            raise ValueError(f"missing field {name}")
        value = obj[name]
        if value is None and (name in NULLABLE_FIELDS or
                              (name == "instrument" and obj.get("kind") == "action"
                               and obj.get("variant") == "cancel_all")):
            continue
        if name in SIGNED_FIELDS or name in UNSIGNED_FIELDS:
            pattern = r"0|-?[1-9][0-9]*" if name in SIGNED_FIELDS else r"0|[1-9][0-9]*"
            if not isinstance(value, str) or not re.fullmatch(pattern, value):
                raise ValueError(f"{name} must be a canonical integer string")
        elif name in DECIMAL_FIELDS:
            units = parse_e8(value)
            if decode_amounts:
                obj[name] = units
        elif name in COUNT_FIELDS:
            if type(value) is not int or value < 0:
                raise ValueError(f"{name} must be a nonnegative integer")
        elif name in ENUM_VALUES and value not in ENUM_VALUES[name]:
            raise ValueError(f"unknown {name} {value!r}")
        elif name == "reason":
            allowed = ("requested", "venue") if obj["variant"] == "canceled" else REJECT_REASONS
            if value not in allowed:
                raise ValueError(f"unknown {obj['variant']} reason {value!r}")
        elif name == "cloid":
            if not isinstance(value, str) or not re.fullmatch(r"0x[0-9a-f]{32}", value):
                raise ValueError("invalid cloid")
        elif name in ("binary_sha256", "module_sha256"):
            if not isinstance(value, str) or not re.fullmatch(r"[0-9a-f]{64}", value):
                raise ValueError(f"{name} must be a string of 64 lowercase hexadecimal digits")
        elif name in ("dirty", "reduce_only") and type(value) is not bool:
            raise ValueError(f"{name} must be a boolean")
        elif name in ("commit", "coin", "strategy_name", "source", "model", "path", "sha256"):
            if not isinstance(value, str):
                raise ValueError(f"{name} must be a string")
    if exact:
        check_field_order(obj, fields)


def require_array(obj, name):
    values = obj[name]
    if not isinstance(values, list):
        raise ValueError(f"{name} must be an array")
    return values


def check_variant(row, base, variants):
    check_fields(row, base)
    variant = row["variant"]
    if not isinstance(variant, str) or variant not in variants:
        raise ValueError(f"unknown {row['kind']} variant {variant!r}")
    fields = variants[variant]
    check_fields(row, fields, decode_amounts=True)
    for name in row:
        if name not in base and name not in fields:
            raise ValueError(f"unexpected {row['kind']} {variant} field {name}")
    check_field_order(row, base + fields)


def check_start(row):
    check_fields(row, ("schema_version",))
    version = row["schema_version"]
    if type(version) is not int or version not in START_FIELDS:
        raise ValueError("schema_version must be 1, 2, 4 or 5")
    check_fields(row, START_FIELDS[version], exact=True)
    if version == 5:
        if not isinstance(row["runtime_target"], str) or not row["runtime_target"]:
            raise ValueError("runtime_target must be a nonempty string")
        for name, expected in CORE_V1.items():
            if type(row[name]) is not type(expected) or row[name] != expected:
                raise ValueError(f"{name} must be {expected!r}")
    if int(row["strategy_tag"]) > 255:
        raise ValueError("strategy_tag must be from 0 through 255")
    sim = row["sim"]
    check_fields(sim, ("model",))
    for name in ("strategy", "sim"):
        params = row[name]
        if not isinstance(params, dict) or not all(isinstance(v, str) for v in params.values()):
            raise ValueError(f"{name} must be an object with string values")
    base = ("model", "order_latency_ns", "report_latency_ns", "maker_fee_bps", "min_order_notional_usd")
    if sim["model"] == "strict_trade_through":
        check_fields(sim, base, exact=True)
    elif sim["model"] == "l2_queue":
        check_fields(sim, base + ("cancel_placement", "jump_share"), exact=True)
        if sim["cancel_placement"] != "back":
            raise ValueError("cancel_placement must be back")
        if not 0 <= parse_e8(sim["jump_share"]) <= SCALE:
            raise ValueError("jump_share must be from 0 through 1")
    elif next(iter(sim)) != "model":
        raise ValueError("sim must start with model")
    if version in (1, 2) and row["strategy_name"] == "fixed_spread":
        check_fields(row["strategy"], ("half_spread_quote_per_base", "qty_base"), exact=True)
    if version == 1:
        return
    rules = require_array(row, "rules")
    if version == 2 and not rules:
        raise ValueError("rules must contain at least one version")
    previous_start = None
    fields = ("effective_from", "sz_decimals", "asset_id")
    for rule in rules:
        check_fields(rule, fields)
        if tuple(rule) != fields:
            raise ValueError("expected rule fields effective_from, sz_decimals, asset_id in order")
        start = int(rule["effective_from"])
        if not -(1 << 63) <= start < (1 << 63) or int(rule["asset_id"]) >= 1 << 64:
            raise ValueError("rule effective_from or asset_id is outside its 64-bit range")
        if rule["sz_decimals"] > 6:
            raise ValueError("sz_decimals must be from 0 through 6")
        if previous_start is not None and start <= previous_start:
            raise ValueError("rule effective_from values must strictly increase")
        previous_start = start


def check_row(row):
    check_fields(row, ("kind",))
    kind = row["kind"]
    if kind == "start":
        check_start(row)
    elif kind == "action":
        check_variant(row, ACTION_BASE, ACTION_FIELDS)
    elif kind == "report":
        check_variant(row, REPORT_BASE, REPORT_FIELDS)
        if row["variant"] == "filled":
            if row["qty"] <= 0:
                raise ValueError("fill qty must be positive")
            notional, remainder = divmod(row["px"] * row["qty"], SCALE)
            if remainder:
                raise ValueError("fill notional is inexact at eight decimal places")
            checked_e8(notional)
    elif isinstance(kind, str) and kind in ROW_FIELDS:
        check_fields(row, ROW_FIELDS[kind])
    else:
        raise ValueError(f"unknown kind {kind!r}")

    if kind == "gap":
        check_fields(row["raw"], ("file_index", "record_index"), exact=True)
    if kind in ("checkpoint", "end"):
        if row["last_raw"] is not None:
            check_fields(row["last_raw"], ("file_index", "record_index"), exact=True)
        for entry in require_array(row, "manifest"):
            check_fields(entry, ("path", "file_seq", "sha256"), exact=True)
        check_fields(row["late_print_misses"], ("trades", "qty"), exact=True)
    if kind == "end":
        check_fields(row["pnl"], PNL_FIELDS, exact=True)
        if row["pnl"]["excluded"] != ["funding"]:
            raise ValueError("pnl.excluded must contain funding")
    return kind


@dataclass
class Order:
    cloid: str
    first_ts_local_ns: str
    last_ts_local_ns: str = ""
    place: dict | None = None
    first_answer: str | None = None
    first_answer_ts_local_ns: str | None = None
    open_qty: int | None = None
    final_state: str | None = None
    modifies: int = 0
    rejected_modifies: int = 0
    fills: int = 0
    filled_qty: int = 0
    notional: int = 0

    def observe(self, row):
        self.last_ts_local_ns = row["ts_local_ns"]
        variant = row["variant"]
        if variant == "place" and self.place is None:
            self.place = row
            self.open_qty = row["qty"]
            self.final_state = "open"
        elif variant in ("accepted", "rejected") and self.first_answer is None:
            self.first_answer = variant
            self.first_answer_ts_local_ns = row["ts_local_ns"]
            if variant == "rejected":
                self.final_state = "rejected"
            elif self.final_state is None:
                self.final_state = "open"
        elif variant == "modify":
            self.modifies += 1
        elif variant == "modified":
            self.open_qty = row["qty"]
            self.final_state = "open"
        elif variant == "modify_rejected":
            self.rejected_modifies += 1
        elif variant == "canceled":
            self.final_state = "canceled"

    def fill(self, qty, notional):
        self.fills += 1
        self.filled_qty += qty
        self.notional += notional
        if self.open_qty is not None:
            self.open_qty -= qty
            if self.open_qty <= 0:
                self.final_state = "filled"

    def row(self):
        average = None
        if self.filled_qty:
            price_e8 = Fraction(self.notional * SCALE, self.filled_qty)
            average = round(price_e8)
        return {
            **(self.place or {"cloid": self.cloid}),
            "first_answer_ts_local_ns": self.first_answer_ts_local_ns,
            "first_answer": self.first_answer, "modifies": self.modifies, "fills": self.fills,
            "rejected_modifies": self.rejected_modifies, "filled_qty": self.filled_qty,
            "avg_fill_px": average, "final_state": self.final_state,
            "first_ts_local_ns": self.first_ts_local_ns, "last_ts_local_ns": self.last_ts_local_ns,
        }


class Tables:
    def __init__(self):
        self.start = None
        self.end = None
        self.kinds = Counter()
        self.variants = {"action": Counter(), "report": Counter()}
        self.actions = []
        self.reports = []
        self.other = []
        self.orders = {}
        self.fills = []
        self.position = 0
        self.cash = 0
        self.fees = 0

    def note_order(self, row):
        cloid = row["cloid"]
        if cloid not in self.orders:
            self.orders[cloid] = Order(cloid, row["ts_local_ns"])
        order = self.orders[cloid]
        order.observe(row)
        if row["variant"] == "filled":
            qty = row["qty"]
            notional = row["px"] * qty // SCALE
            order.fill(qty, notional)
            side = 1 if row["side"] == "buy" else -1
            self.position = checked_e8(self.position + side * qty)
            self.cash = checked_e8(self.cash - side * notional)
            self.fees = checked_e8(self.fees + row["fee"])
            self.fills.append({
                **row, "position": self.position, "cash": self.cash, "fees": self.fees,
            })

    def add(self, kind, row):
        self.kinds[kind] += 1
        if kind in self.variants:
            self.variants[kind][row["variant"]] += 1
            if "cloid" in row:
                self.note_order(row)
        if kind == "start":
            self.start = row
        elif kind == "end":
            self.end = row
        elif kind == "action":
            self.actions.append(row)
        elif kind == "report":
            self.reports.append(row)
        else:
            time_field = {"diagnostic": "minute_start_ns", "checkpoint": "cutoff_ns"}.get(
                kind, "ts_local_ns"
            )
            fields = {k: v for k, v in row.items() if k not in ("kind", "seq", time_field)}
            self.other.append({
                "kind": kind, "seq": row.get("seq"), "ts_local_ns": row[time_field],
                "fields": json.dumps(fields, separators=(",", ":")),
            })

    def write(self, directory):
        metadata = {"start": self.start, "end": self.end,
                    "counts": {"kind": self.kinds, "variant": self.variants}}
        csv_tables = (
            ("actions.csv", ACTION_COLUMNS, self.actions),
            ("reports.csv", REPORT_COLUMNS, self.reports),
            ("orders.csv", ORDER_COLUMNS, (order.row() for order in self.orders.values())),
            ("fills.csv", FILL_COLUMNS, self.fills),
            ("other.csv", OTHER_COLUMNS, self.other),
        )
        with ExitStack() as rollback:
            directory.mkdir(parents=True)
            rollback.callback(directory.rmdir)

            def create_file(name):
                path = directory / name
                stream = path.open("x", encoding="utf-8", newline="")
                rollback.callback(path.unlink, missing_ok=True)
                return stream

            for name, columns, rows in csv_tables:
                with create_file(name) as output:
                    writer = csv.writer(output, lineterminator="\n")
                    writer.writerow(columns)
                    for row in rows:
                        writer.writerow(csv_cell(key, row.get(key)) for key in columns)
            with create_file("session.json") as output:
                json.dump(metadata, output, indent=2)
                output.write("\n")
            rollback.pop_all()


def csv_cell(key, value):
    if value is not None and (key in DECIMAL_FIELDS or key in ("avg_fill_px", "filled_qty")):
        return format_e8(value)
    if isinstance(value, bool):
        return "true" if value else "false"
    return value


def scan_session(source, consume=None, *, sealed=True):
    """Validate rows as they arrive and return the two boundary records."""
    start = end = None
    next_seq = 0
    line_number = 0
    for line_number, line in enumerate(source, 1):
        try:
            if not line.endswith(b"\n"):
                raise ValueError("missing terminating newline")
            text = line[:-1].decode("utf-8")
            row = json.loads(text, object_pairs_hook=unique_object,
                             parse_constant=reject_constant)
            if json.dumps(row, ensure_ascii=False, separators=(",", ":")) != text:
                raise ValueError("expected canonical compact JSON")
            kind = check_row(row)
            if (kind == "start") != (line_number == 1):
                raise ValueError("start must occur exactly once on the first line")
            if end is not None:
                raise ValueError("unexpected row after end")
            if kind in WORK:
                if row["seq"] != str(next_seq):
                    raise ValueError(f"expected seq {next_seq}, got {row['seq']!r}")
                next_seq += 1
            elif "seq" in row:
                raise ValueError(f"{kind} has no seq")
            if kind in ROW_FIELDS:
                check_field_order(row, ROW_FIELDS[kind])
            if kind == "start":
                start = row
            if kind == "end":
                end = row
            if consume:
                consume(kind, row)
        except (ValueError, RecursionError) as error:
            raise ValueError(f"line {line_number}: {error}") from error
    if start is None:
        raise ValueError("line 1: missing start")
    if end is None and sealed:
        raise ValueError(f"line {line_number + 1}: missing end in sealed session")
    return start, end


def read_session(path):
    tables = Tables()
    with path.open("rb") as source:
        scan_session(source, tables.add, sealed=path.suffix != ".part")
    return tables


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("session", metavar="SESSION", type=Path, help="sealed session or open .part file")
    parser.add_argument("--out", required=True, metavar="DIR", type=Path,
                        help="output directory, which must not already exist")
    args = parser.parse_args()
    try:
        read_session(args.session).write(args.out)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
