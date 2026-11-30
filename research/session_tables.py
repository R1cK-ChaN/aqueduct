#!/usr/bin/env python3
"""Export a backtest or paper session to flat tables in session order.

actions.csv
  kind, seq, ts_local_ns, variant, instrument, cloid, side, px, qty, tif,
  reduce_only
reports.csv
  kind, seq, ts_local_ns, ts_exch_ns, instrument, cloid, variant, oid, reason,
  tid, side, px, qty, liquidity, fee
other.csv
  kind, seq, ts_local_ns, fields
session.json
  start, end, counts. counts.kind counts all rows by kind. counts.variant
  counts actions and reports separately by variant. An open session has a
  null end.

CSV cells are empty for absent or null fields. In other.csv, ts_local_ns
holds the diagnostic's minute_start_ns or the checkpoint's cutoff_ns for
those two row kinds. fields contains the remaining fields as compact JSON.
"""

import argparse
from collections import Counter
import csv
import json
from pathlib import Path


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
WORK = {"action", "report", "gap", "timer_set", "timer_fired"}
ROW_FIELDS = {
    "start": ("kind", "schema_version", "commit", "dirty", "driver", "network", "source",
              "coin", "instrument", "process_start_wall_ns", "strategy_name", "strategy_tag",
              "strategy", "sim"),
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


def unique_object(pairs):
    obj = {}
    for key, value in pairs:
        if key in obj:
            raise ValueError(f"duplicate field {key}")
        obj[key] = value
    return obj


def reject_constant(token):
    raise ValueError(f"invalid JSON number {token}")


def require_fields(obj, fields):
    if not isinstance(obj, dict):
        raise ValueError("expected a JSON object")
    for name in fields:
        if name not in obj:
            raise ValueError(f"missing field {name}")


def require_array(obj, name):
    values = obj[name]
    if not isinstance(values, list):
        raise ValueError(f"{name} must be an array")
    return values


def variant_fields(row, base, variants):
    require_fields(row, base)
    variant = row["variant"]
    if not isinstance(variant, str) or variant not in variants:
        raise ValueError(f"unknown {row['kind']} variant {variant!r}")
    return variants[variant]


def check_row(row):
    require_fields(row, ("kind",))
    kind = row["kind"]
    if kind == "action":
        require_fields(row, variant_fields(row, ACTION_BASE, ACTION_FIELDS))
    elif kind == "report":
        require_fields(row, variant_fields(row, REPORT_BASE, REPORT_FIELDS))
    elif isinstance(kind, str) and kind in ROW_FIELDS:
        require_fields(row, ROW_FIELDS[kind])
    else:
        raise ValueError(f"unknown kind {kind!r}")

    if kind == "start":
        version = row["schema_version"]
        if type(version) is not int or version not in (1, 2):
            raise ValueError("schema_version must be 1 or 2")
        require_fields(row["sim"], ("model",))
        if version == 1 and "rules" in row:
            raise ValueError("unexpected rules in schema version 1")
        if version == 2:
            require_fields(row, ("rules",))
            if not require_array(row, "rules"):
                raise ValueError("rules must contain at least one version")
            for rule in row["rules"]:
                require_fields(rule, ("effective_from", "sz_decimals", "asset_id"))
    if kind == "gap":
        require_fields(row["raw"], ("file_index", "record_index"))
    if kind in ("checkpoint", "end"):
        if row["last_raw"] is not None:
            require_fields(row["last_raw"], ("file_index", "record_index"))
        for entry in require_array(row, "manifest"):
            require_fields(entry, ("path", "file_seq", "sha256"))
        require_fields(row["late_print_misses"], ("trades", "qty"))
    if kind == "end":
        require_fields(row["pnl"], PNL_FIELDS)
    return kind


class Tables:
    def __init__(self):
        self.start = None
        self.end = None
        self.kinds = Counter()
        self.variants = {"action": Counter(), "report": Counter()}
        self.actions = []
        self.reports = []
        self.other = []

    def add(self, kind, row):
        self.kinds[kind] += 1
        if kind in self.variants:
            self.variants[kind][row["variant"]] += 1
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
        directory.mkdir()
        write_csv(directory / "actions.csv", ACTION_COLUMNS, self.actions)
        write_csv(directory / "reports.csv", REPORT_COLUMNS, self.reports)
        write_csv(directory / "other.csv", OTHER_COLUMNS, self.other)
        metadata = {"start": self.start, "end": self.end,
                    "counts": {"kind": self.kinds, "variant": self.variants}}
        with (directory / "session.json").open("w", encoding="utf-8", newline="\n") as output:
            json.dump(metadata, output, indent=2)
            output.write("\n")


def write_csv(path, columns, rows):
    with path.open("w", encoding="utf-8", newline="") as output:
        writer = csv.writer(output, lineterminator="\n")
        writer.writerow(columns)
        for row in rows:
            values = (row.get(key) for key in columns)
            writer.writerow(str(v).lower() if isinstance(v, bool) else v for v in values)


def read_session(path):
    tables = Tables()
    next_seq = 0
    line_number = 0
    with path.open("rb") as source:
        for line_number, line in enumerate(source, 1):
            try:
                if not line.endswith(b"\n"):
                    raise ValueError("missing terminating newline")
                row = json.loads(line.decode("utf-8"), object_pairs_hook=unique_object,
                                 parse_constant=reject_constant)
                kind = check_row(row)
                if (kind == "start") != (line_number == 1):
                    raise ValueError("start must occur exactly once on the first line")
                if tables.end is not None:
                    raise ValueError("unexpected row after end")
                if kind in WORK:
                    if row["seq"] != str(next_seq):
                        raise ValueError(f"expected seq {next_seq}, got {row['seq']!r}")
                    next_seq += 1
                elif "seq" in row:
                    raise ValueError(f"{kind} has no seq")
                tables.add(kind, row)
            except ValueError as error:
                raise ValueError(f"line {line_number}: {error}") from error
    if tables.start is None:
        raise ValueError("line 1: missing start")
    if tables.end is None and path.suffix != ".part":
        raise ValueError(f"line {line_number + 1}: missing end in sealed session")
    return tables


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("session", metavar="SESSION", type=Path, help="sealed session or open .part file")
    parser.add_argument("--out", required=True, metavar="DIR", type=Path, help="new output directory")
    args = parser.parse_args()
    try:
        read_session(args.session).write(args.out)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{parser.prog}: {error}\n")


if __name__ == "__main__":
    main()
