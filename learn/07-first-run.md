# First run on the recording

By the end of this lesson you can replay a recording, read its summary and
follow a single order from the decision to place it to its last report.

## Run and check the session

Start in the repository root. Build the release binary with the pinned
toolchain and cached dependencies. The build creates `target/`.

```bash
cargo build --release --offline -p hl-backtest
```

Compress the bundled recording. This command replaces the compressed copy.

```bash
zstd -q -f -o target/learn-sample.hlrec.zst crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec
```

A **backtest** runs a strategy against previously recorded market events.
Here `FixedSpreadQuoter` tries to keep a bid and an ask, each a fixed
distance from the observed midpoint. The half-spread is in price units,
the quantity is in units of the coin, and the two delays are in milliseconds.
The maker fee is in **basis points** (bps). One basis point is one
hundredth of a percent, or `0.01 / 100 = 0.0001` of traded notional.
These inputs reproduce the quickstart. [Quickstart](../README.md#try-it) ·
[Example quoter](../crates/hl-strategy/src/fixed_spread.rs) ·
[Run arguments](../docs/usage.md#run-a-recording-backtest)

Keep the one-line JSON summary in one file and the **session**, a record
of the settings, decisions and final account, in another. The session
writer needs a fresh name. For a repeat run, move the previous session
aside first. To keep its summary, move that file too. The shell opens
`target/learn-base.json` for writing before the backtest starts. If the
session already exists, the backtest refuses the run and prints nothing
on stdout, leaving the summary file empty. Keep the compressed recording
for the session check. [Writing and checking](../docs/session-file.md#writing-and-checking) · [Backtest output](../crates/hl-backtest/src/main.rs)

```bash
target/release/hl-backtest run \
  --coin PONS --half-spread 0.00002 --qty 500 \
  --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps 1.5 \
  --session-out target/learn-session.jsonl target/learn-sample.hlrec.zst \
  > target/learn-base.json
```

Check the session with the same binary. It verifies the build and the
recording's hash, then generates the decisions again and compares the rows
in order. [Replay comparison, RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)

```bash
target/release/hl-backtest run --check-session target/learn-session.jsonl
```

```text
session matches (202 rows)
```

## Read the summary

Print one top-level field per line. The backtest also writes diagnostics
to standard error. The values below come from the saved standard output.

```bash
python3 -I - <<'PY'
import json

with open("target/learn-base.json") as summary:
    for name, value in json.load(summary).items():
        print(name, json.dumps(value))
PY
```

```text
coin "PONS"
network "mainnet"
files 1
half_spread "0.00002"
qty "500"
order_latency_ms 400
report_latency_ms 250
maker_fee_bps "1.5"
min_notional "10"
fill_model "strict_trade_through"
first_ts_local_ms 1795489762954
last_ts_local_ms 1795489820613
events {"bbo": 259, "l2_snapshots": 1, "l2_diffs": 107, "trades_live": 12, "feed_gaps": 1}
skipped {"trades_replayed": 30, "decode_errors": 0, "rounded_values": 0, "truncated_files": 0}
gaps {"disconnected": 0, "shutdown": 1, "dropped": 0, "process_change": 0, "truncated": 0, "l2_decode_error": 0}
time {"negative_latency": 0, "local_time_raised": 0, "exchange_time_out_of_order": 3, "process_clock_raised": 380, "process_clock_max_raise_ns": 180}
actions {"cancel": 0, "cancel_all": 1, "modify": 94, "place": 4}
reports {"accepted": 4, "cancel_rejected": 0, "canceled": 0, "filled": 4, "modified": 89, "modify_rejected": 3, "rejected": 0, "rejections_by_reason": {"below_min_notional": 0, "duplicate_client_order_id": 0, "invalid_order": 0, "unknown_order": 1, "unsupported": 0, "would_cross": 2}}
fills {"count": 4, "bought_qty": "810", "sold_qty": "812"}
open_orders_at_end 2
late_print_misses {"trades": 0, "qty": "0"}
book {"snapshots": 1, "snapshots_rejected": 0, "diffs_applied": 107, "diffs_stale": 0, "diffs_unsynced": 0, "diffs_rejected": 0, "gap_desyncs": 1}
pending_at_end {"actions": 3, "reports": 0, "timers": 0}
report_wait_ns {"action": {"count": 96, "delayed": 96, "p50": 232372934, "p90": 562327616, "p99": 964873904, "max": 964873904}, "fill": {"count": 4, "delayed": 4, "p50": 128011639, "p90": 169561578, "p99": 169561578, "max": 169561578}}
pnl {"excluded": ["funding"], "position": "-2", "mark_px": "0.090264", "mark_ts_exch_ms": 1795489820035, "notional": "146.26412", "fees": "0.0219396", "gross": "0.031552", "net": "0.0096124", "max_abs_position": "500", "min_net": "-0.00350441", "min_net_ts_exch_ms": 1795489777576}
```

| Field or group | How to read it |
| --- | --- |
| `coin` through `fill_model` | Identify the input market, network, file count and settings. `min_notional` is the minimum value of a new order. `fill_model` names how the simulator fills orders: by default only on a trade strictly through the order's price. This run supplied no dated rules file, so it skipped the price and size grid checks. [Arguments](../docs/usage.md#run-a-recording-backtest) · [Dated rules, RFC 0009 D7](../docs/rfc/0009-instrument-identity.md#d7-supply-dated-rules-to-backtest-and-paper-runs) |
| `first_ts_local_ms`, `last_ts_local_ms` | The first and last delivered inputs are `1795489820613 − 1795489762954 = 57659` ms apart (57.659 seconds). [Summary fields](../crates/hl-backtest/src/summary.rs) · [Local time, RFC 0008 D4](../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |
| `events`, `skipped`, `gaps` | Count admitted BBOs, L2 snapshots and diffs, live trades and gaps. Read the exclusions alongside them. Here 30 trades belonged to subscription history. `skipped.rounded_values` counts each near-grid price or size rounded during decoding. The one gap marks shutdown. The other gap counts tell a disconnect, a drop, a change of process or a truncated recording apart. `gaps.l2_decode_error` counts undecodable L2 frames that clear the book. [Admission, RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [Gap boundaries, RFC 0008 D7](../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries) · [Captured subscription history, HL-81](../docs/venues/hyperliquid.md#hl-81) · [Rounding counter](../docs/usage.md#run-a-recording-backtest) · [Decode-error gaps](../docs/session-file.md#gap) |
| `time` | A negative latency means the recorded wall clock puts receipt before the exchange time. `exchange_time_out_of_order` counts events whose exchange time is earlier than the latest seen so far for this coin. Read the count and largest raise from the process clock, then the count of further raises to preserve local order. [Recording reader](../crates/hl-run/src/recording.rs) · [Receipt order, RFC 0008 D1](../docs/rfc/0008-paper-trading.md#d1-use-the-same-evidence-in-both-drivers) · [Clock floors, RFC 0008 D4](../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |
| `actions`, `reports`, `fills` | Actions are requests the strategy sent. Reports are outcomes it received. A placement or change can be rejected. `rejections_by_reason` explains those counts. `fills` gives the number of fill reports and the quantity on each side. [Session actions](../docs/session-file.md#action) · [Session reports](../docs/session-file.md#report) · [Order and fill reports, RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| `open_orders_at_end`, `pending_at_end` | Compare the orders in the strategy's local table with the work left at the inclusive stop. Three actions await evidence here. Reports already determined and timers due later have separate counts. [End row](../docs/session-file.md#end) · [Stop rule, RFC 0008 D7](../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries) |
| `late_print_misses` | Count late trades and the quantity that could have filled an earlier order version. These misses add no fill to the ledger. [Late prints, RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| `book` | The simulator rebuilds the visible book from the snapshot and 107 diffs. Every diff applied, and the shutdown gap took the book out of sync. Stale, unsynced or rejected inputs would point to a gap or damage in the depth feed. The book does not yet change validation or fills. [Book counts](../docs/usage.md#run-a-recording-backtest) · [Queue position, RFC 0007 D2](../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price) |
| `report_wait_ns` | For action reports and fill reports separately, read the total count, how many waited longer than the configured delay, and the extra wait in nanoseconds. The percentiles include reports with zero extra wait. The p50 field is the median by nearest rank. An empty group has null percentiles and maximum. [Wait fields](../docs/usage.md#run-a-recording-backtest) · [Percentile calculation](../crates/hl-backtest/src/summary.rs) · [Receipt floor, RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| `pnl` | The account gives the ending position, last usable midpoint and its exchange time, traded notional, fees, gross and net profit. It also gives the largest absolute position and the lowest net value with the first time it was reached below zero. The reported net excludes funding. [Account fields](../docs/usage.md#run-a-recording-backtest) · [Valuation, RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |

For example, the admitted input count is `259 + 1 + 107 + 12 + 1 = 380`. To
reconstruct the final position, subtract units sold from units bought,
`810 − 812 = −2`. This agrees with the position in the account.

## Change one input at a time

Replay the same file four more times. The first two rows change only the
half-spread. The last two each set one delay to zero. The shell writes a
separate JSON summary for each row.

```bash
while read -r name half_spread order_ms report_ms
do
  target/release/hl-backtest run \
    --coin PONS --half-spread "$half_spread" --qty 500 \
    --order-latency-ms "$order_ms" --report-latency-ms "$report_ms" \
    --maker-fee-bps 1.5 target/learn-sample.hlrec.zst > "target/learn-$name.json"
done <<'RUNS'
narrow 0.00001 400 250
wide   0.00004 400 250
order  0.00002   0 250
report 0.00002 400   0
RUNS
```

Read a few counters side by side. A `would_cross` rejection means a
post-only order would have traded on arrival in the model. [Crossing check, RFC 0007 D8](../docs/rfc/0007-fill-models.md#d8-walk-visible-depth-for-our-ioc-and-marketable-gtc-orders) · [Post-only order at the venue, HL-15](../docs/venues/hyperliquid.md#hl-15)

```bash
python3 -I - <<'PY'
import json

print("run half_spread order_ms report_ms modifies would_cross action_p50_ns")
for name in ("base", "narrow", "wide", "order", "report"):
    with open(f"target/learn-{name}.json") as summary:
        run = json.load(summary)
    print(name, run["half_spread"], run["order_latency_ms"], run["report_latency_ms"],
          run["actions"]["modify"], run["reports"]["rejections_by_reason"]["would_cross"],
          run["report_wait_ns"]["action"]["p50"])
PY
```

```text
run half_spread order_ms report_ms modifies would_cross action_p50_ns
base 0.00002 400 250 94 2 232372934
narrow 0.00001 400 250 94 4 232372934
wide 0.00004 400 250 94 0 221062602
order 0.00002 0 250 148 2 240237978
report 0.00002 400 0 94 2 482372934
```

Compare each row with `base`. The `order` row changes when requests can
take effect. In the `report` row the extra wait is measured from an
earlier due time. Even with a configured delay of zero, reports can wait
for evidence. [Timing, RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)

The quickstart uses a 60-second recording of one market to check the replay.
This short sample cannot tell us how a strategy performs. [Quickstart](../README.md#try-it)

## Follow one order

The session uses **JSON Lines**, one object per line. The `start` row has
the settings and `end` has the final account. Pick the client order ID
(`cloid`) of the first placement. Use that ID to follow all its actions
and reports. The `seq` field orders the work across the entire session,
so rows for this particular order need not be consecutive.
[Row order](../docs/session-file.md#encoding-and-ordering) · [Session contents, RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run)

```bash
python3 -I - <<'PY'
import json

with open("target/learn-session.jsonl") as session:
    rows = [json.loads(line) for line in session]
order = next(row["cloid"] for row in rows if row.get("variant") == "place")
print("cloid", order)
print("seq kind variant price size reason")
for row in rows:
    if row.get("cloid") == order:
        print(row["seq"], row["kind"], row["variant"], row.get("px", "-"),
              row.get("qty", "-"), row.get("reason", "-"))
PY
```

```text
cloid 0x0101341401a20b878ee9000000000000
seq kind variant price size reason
0 action place 0.090023 500 -
2 report accepted - - -
4 action modify 0.090053 500 -
6 report modified 0.090053 500 -
8 action modify 0.0900535 500 -
10 report modified 0.0900535 500 -
12 action modify 0.0900655 500 -
14 report modified 0.0900655 500 -
16 action modify 0.0901485 500 -
18 report modified 0.0901485 500 -
20 action modify 0.090156 500 -
22 report filled 0.0901485 500 -
24 report modify_rejected - - unknown_order
```

The buy starts in row 0, then row 2 confirms acceptance. Each
`modify` proposes a new price and `modified` confirms one. Row 18
confirms the bid at 0.0901485. Row 20 requests another price, but row 22
reports a fill of all 500 at the last confirmed price. The last report
for this ID is row 24. By the time the simulator applied the change,
there was no open order left to change. In a full report, `oid` names the
simulated order and `tid` identifies its fill. [Report fields](../docs/session-file.md#report) · [Receipt and proof, RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)

## Check yourself

1. Which counts explain why the 30 old trades are absent from the admitted input count?
2. How much of the row 0 bid remained after row 22? Which report ended the trace?
3. Which two rows in the parameter comparison isolate report latency, and why is extra wait possible with zero report latency?
4. What did the session check establish about this recording?

## Answers

1. `skipped.trades_replayed` counts the 30 history trades separately.
   `events.trades_live` counts the 12 admitted trades. [Admission, RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)
2. The bid had `500 − 500 = 0` units left. Row 24 rejected the outstanding change with `unknown_order`.
3. Compare `base` and `report`. Report delivery also waits for receipt of the event proving the outcome. [Report delivery, RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)
4. The same build, settings and recording reproduced the session's decisions and account through its stop. [Replay comparison, RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)
