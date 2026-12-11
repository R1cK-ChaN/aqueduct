# Usage

## Build and test

The Rust toolchain version is pinned in `rust-toolchain.toml`. With
[rustup](https://rustup.rs) installed, cargo downloads that version on first
use. Run these locally from the repository root.

```bash
cargo fmt --all --check
```

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

```bash
cargo test --workspace
```

The end-to-end example is `crates/hl-run/tests/minimal_chain.rs`. It
drives a fixed-spread quoter with hand-written market events against the
simulator, then runs the same strategy against a second gateway.

## Run a recording backtest

Run `FixedSpreadQuoter` against the simulator with one or more Hyperliquid
recordings. Replace the example paths with the files to replay and choose
the half spread and order size for the recorded coin.

```bash
cargo run --release -p hl-backtest -- run \
  --coin BTC --half-spread 10 --qty 0.001 \
  --order-latency-ms 400 --report-latency-ms 250 \
  --maker-fee-bps 1.5 \
  /path/to/first.hlrec.zst /path/to/next.hlrec.zst
```

`--network mainnet|testnet` is optional and defaults to `mainnet`.
`--min-notional <usd>` is optional and defaults to `10`, using the registered
minimum-order rule. [HL-27](venues/hyperliquid.md#hl-27)

`--fill-model strict_trade_through|l2_queue` is optional and defaults to
`strict_trade_through`, which fills only on a trade strictly through the
order's price. `l2_queue` also fills at the order's price once trades have
consumed the displayed quantity ahead of it, using the recording's `l2`
depth. `--jump-share <0..1>` sets the share of young additions that joins
ahead under `l2_queue` and defaults to `1`, the conservative F0 setting.
Without `l2` depth, `l2_queue` fills only on trade-throughs.
[RFC 0007 D13](rfc/0007-fill-models.md#d13-run-the-queue-model-on-the-receipt-order-timing-until-blocks-arrive)

Every flag shown in the command is required. Prices, sizes, notionals and
fee rates are parsed as fixed-point decimals. Latencies are whole
milliseconds. The example's `--maker-fee-bps 1.5` follows the base rate
entry. [HL-141](venues/hyperliquid.md#hl-141)

The reader traverses each numbered recorder process by `file_seq` and
repeatedly takes the chain whose next file has the smallest `file_open`
wall time, breaking ties by path. Each legacy file without `file_seq`
forms its own chain. Missing or duplicate sequence numbers fail the run.
The reader holds the selected coin's BBO, L2, live-trade and feed-gap
events in memory. Both the simulator and the strategy process them in receipt
order. A BBO or trade proves an earlier action when its exchange time
exceeds the action's effect time. [RFC 0008 D2, D3 and D5](rfc/0008-paper-trading.md)

Local delivery time is the maximum of the raw receive wall stamp, the
anchored monotonic stamp, the event's exchange time and the preceding
event's local time. Gaps omit exchange time. The inclusive stop is the
latest of the final complete record's wall time, its anchored monotonic
time and the last event's local time.
[RFC 0008 D4 and D7](rfc/0008-paper-trading.md)

Stdout contains one JSON summary followed by a newline. Repeating the same
inputs and arguments produces byte-identical stdout. Stderr reports
`read_decode_ms` and `replay_ms` on one line. The exit status is 0 for a
completed run, 1 for a rules file, recording, replay or accounting error,
and 2 for invalid arguments.

Add `--session-out session.jsonl` to the recording command to keep the
settings, decisions, fills and final account. The writer seals a new file
through `session.jsonl.part` and preserves an existing destination. The
session tools use GNU Coreutils `sha256sum` and `mv` on Linux. To verify a
session, run the following command with the same build and the recordings
listed in the file.

```bash
cargo run --release -p hl-backtest -- run --check-session session.jsonl
```

The check verifies the build identity and raw hashes, then recomputes the
decisions from the recorded settings. A match prints one line. A field
difference reports the first sequence or boundary row, the field and both
values, and exits 1. [Session file reference](session-file.md)

`skipped.decode_errors` counts text frames that failed to decode.
`skipped.rounded_values` counts individual prices and sizes rounded in
successfully decoded frames, across all coins in the input. Values already
on the eight-decimal grid contribute zero.
[RFC 0003 D4](rfc/0003-hyperliquid-market-data-decoding.md#d4-strict-where-it-protects-correctness-lenient-where-it-protects-uptime)

The summary's `time.process_clock_raised` counts events whose anchored
monotonic time exceeds the maximum of raw wall and exchange time.
`time.process_clock_max_raise_ns` gives the largest such raise in integer
nanoseconds, or zero. For gaps the comparison uses raw wall time alone.
`time.local_time_raised` counts subsequent raises to the preceding event's
local time. `time.negative_latency` compares raw wall and exchange time.
`time.exchange_time_out_of_order` counts each BBO, L2 snapshot, L2 diff
or live trade whose exchange time is below the greatest exchange time
seen on earlier market events. Feed gaps are excluded from both the
count and the maximum.

`events` counts the selected coin's converted inputs: `bbo`, `l2_snapshots`
and `l2_diffs` from the `l2` channel, `trades_live` and `feed_gaps`.
`first_ts_local_ms` is the local time of the first of them. The simulator
rebuilds each instrument's visible book from the snapshots and diffs, and
`book` counts the outcomes: `snapshots` that brought the book into sync,
`snapshots_rejected` as inconsistent, and diffs that were applied
(`diffs_applied`), skipped as already contained in the snapshot
(`diffs_stale`, [HL-75](venues/hyperliquid.md#hl-75)), received out of sync
(`diffs_unsynced`) or refused as inconsistent (`diffs_rejected`).
`gap_desyncs` counts feed gaps that took a synced book out of sync until
the next snapshot. A recording without the `l2` channel gives zero counts.
Under the default model the book does not affect validation or fills.

The summary names the model in `fill_model` after `min_notional`. With
`l2_queue` it adds `cancel_placement` and `jump_share` there and a `queue`
object after `book`. `through_fills` and `at_price_fills` count fills by
kind. `prints_already_observed` counts at-price prints that the order's
depth observation already included. `prints_without_estimate` counts
at-price prints that reached an order whose depth was unknown, out of view
or not yet observed after a gap.

`late_print_misses` counts late trades and their total size that could have
filled a superseded order version. `pending_at_end` counts actions awaiting
proof, undelivered reports and outstanding timers. `report_wait_ns` measures
the extra delay beyond the configured report latency for delivered action and
fill reports. Each group gives its size, the number delayed, nearest-rank
percentiles and maximum. An empty group has null percentiles and maximum.

The summary's final member, `pnl`, reports one instrument's account with
`excluded` set to `["funding"]`. Accounting starts with zero position and
cash. Monetary amounts use the instrument's settlement token, and fixed-point
values are decimal strings. `position` is bought size minus sold size,
`notional` is the sum of fill price times size, and `fees` is the sum of the
reported fill fees, with a negative fee representing a rebate.
[HL-28](venues/hyperliquid.md#hl-28) · [HL-29](venues/hyperliquid.md#hl-29)

`mark_px` is the midpoint of the most recent BBO with both sides present and
bid below ask. `mark_ts_exch_ms` is that quote's exchange time in milliseconds.
Both are `null` until a usable quote is applied. `gross` is trading cash plus
position valued at the mid, and `net` is gross profit minus fees. A nonzero
position requires a mark to report profit. An inexact midpoint, an inexact
product or a fixed-point overflow stops the run. The backtest independently
checks final net profit from the fills before emitting the summary.

`max_abs_position` is the largest absolute inventory after any fill or mark.
`min_net` is the lowest defined net profit, starting at zero, and
`min_net_ts_exch_ms` records when that minimum first occurred. The time is
`null` if net profit never falls below the initial zero. Accounting applies
fills and marks by exchange time, with marks before fills at equal times and
input order preserved otherwise.

## Run your own strategy

Pin one Aqueduct checkout for both the strategy and its executable. The
strategy library depends on `hl-strategy` and `hl-types`. The executable
depends on your strategy library, `hl-backtest` and `hl-live`. Use Aqueduct's
pinned Rust toolchain. In a new application, run `cargo generate-lockfile`
and commit `Cargo.lock`. Set `overflow-checks = true` under `[profile.release]`
in the application's workspace-root `Cargo.toml`.

Implement `hl_strategy::Strategy::on_event` to read events and submit requests
through `Actions`. For example, on the first `Event::Market(_)`, a timer
strategy can take its stored `TimerId` and call `actions.set_timer(ctx.now(), id)`.
The strategy checks its own price arithmetic. The drivers own IO.

Implement `hl_strategy::StrategyFactory` with a stable, case-sensitive
`NAME` and your concrete strategy as the associated `Strategy` type.
Its `build` method receives the resolved `InstrumentId` and a slice of UTF-8
`(String, String)` pairs. Accept the pairs in any order. Return an error
naming the offending setting for duplicate or unknown keys, malformed values
or missing required settings. On success return `BuiltStrategy { strategy,
parameters }` with fresh initial state and every effective setting, including
defaults, in a fixed order and canonical spelling. Replay calls the factory
with those recorded parameters.

This `main` links a factory named `pulse::PulseFactory` to both drivers.

```rust
use std::{env, process::ExitCode};

use hl_backtest::LinkedStrategy;
use pulse::PulseFactory;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let program = LinkedStrategy::external(PulseFactory);
    match args.first().and_then(|arg| arg.to_str()) {
        Some("run") => hl_backtest::run_cli(&args, program),
        Some("paper" | "check") => hl_live::paper_cli(&args, program),
        _ => {
            eprintln!("usage: pulse-run <run|paper|check> ...");
            ExitCode::from(2)
        }
    }
}
```

Suppose your executable is `pulse-run`, the factory's name is `pulse` and it
takes one integer setting, `timer_id`. From the application's Cargo root,
with Aqueduct pinned at `../aqueduct`, build and check the first run using
fresh output paths.

```bash
cargo build --locked --release
zstd -q ../aqueduct/crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec -o target/sample.hlrec.zst
target/release/pulse-run run --strategy pulse --param.timer_id 007 \
  --coin PONS --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps 1.5 \
  --session-out target/pulse.jsonl target/sample.hlrec.zst
target/release/pulse-run run --check-session target/pulse.jsonl
```

`--strategy NAME` defaults to the linked factory's name. Supply each setting
once as `--param.KEY VALUE`. The key must be nonempty. The next argument is
the UTF-8 value, even when it starts with `--`. Pass `''` for an empty string
if your factory accepts one. After all flags and values, use `--` before
a recording path that starts with a dash. The simulator, recording, optional
rules file and output flags are the same as in [Run a recording backtest](#run-a-recording-backtest).
For a grid, point `binary` at your executable and use a literal parameter
flag on an axis, for example `{"flag":"--param.timer_id","values":["7","8"]}`.

The external summary and the session start record `strategy_name` and the
factory's canonical `strategy` object. The timer factory records `007` as
`"timer_id":"7"`. For the built-in quoter, `--half-spread` and `--qty` are
aliases for `--param.half_spread_quote_per_base` and `--param.qty_base`.
Supply each positive decimal once. Its `half_spread` and `qty` summary
fields keep the supplied spellings.

For paper, copy `../aqueduct/crates/hl-live/example.toml` to `paper.toml`.
Set the top-level `strategy_name = "pulse"` and replace the entire
`[strategy]` table. TOML values in this table and in `[sim]` are strings.

```toml
[strategy]
timer_id = "7"
```

Keep the example's top-level `network`, `coin`, `queue_capacity` and
`zstd_level`, or set them for your run. A relative `out_dir` starts in the
working directory. A relative `rules_file` starts beside the config file.
The single `[source]` table sets `name` and the WebSocket `url`. The driver
sends `subscribe_once` messages once per connection. For each entry in
`symbols`, it substitutes that entry for `{symbol}` in each `subscribe_each`
message. The `[sim]` table sets `order_latency_ns`, `report_latency_ns`,
`maker_fee_bps` and `min_order_notional_usd`. Latencies here are nanoseconds.
Validate the configuration offline, then start paper.

```bash
target/release/pulse-run check --config paper.toml
target/release/pulse-run paper --config paper.toml
```

A valid config prints `paper config OK`. Stop paper with Ctrl-C, then pass
the printed session path to `target/release/pulse-run run --check-session`.
After the first published UTC midnight checkpoint, pass the `.jsonl.part`
path to verify through the latest checkpoint. Session checking takes only
the path and reads all settings from the session. Keep the raw recordings
at their recorded paths.

**Keep the executable that wrote the session.** External sessions use v4.
On Linux, the driver hashes `/proc/self/exe` before writing or checking a
session. Copying or renaming the executable preserves its digest. A rebuild
that changes any byte produces a different `binary_sha256`, even with the
same strategy settings and Aqueduct checkout.

| Diagnostic | How to act |
| --- | --- |
| Unknown strategy name | Use the factory's exact `NAME` with `--strategy` or the top-level `strategy_name`. The driver checks the name before invoking the factory. |
| Empty key, missing value or duplicate parameter | Give each `--param.KEY` one value. A built-in alias and its long spelling count as one key. |
| Invalid parameter or TOML value | Use the factory's allowed keys and values. Quote all strategy and simulator values in TOML, including numbers. The driver reports the factory's error. |
| Invalid rules, source or simulator settings | Fix the named file, table or setting and rerun the offline config check. Paper validates these before creating a run directory or connecting. |
| `binary_sha256` unavailable | Run on Linux with readable `/proc/self/exe`. The backtest command also uses `sha256sum` on the path. |
| `start.commit`, `start.dirty` or `start.binary_sha256` mismatch | Use the saved executable. The checker compares all three fields before invoking the factory and reports the first mismatch with the recorded and local values. |
| Wrong `schema_version` | Check a v4 session with the author executable and a built-in v1/v2 session with its matching shipped checker. |
| Manifest hash or replay difference | Restore the original session and recorded input bytes. Replay compares the canonical start, including parameter order and spelling, then the work and boundary rows. |

A matching sealed session prints `session matches (N rows)` and exits 0.
A failed session check or invalid paper configuration exits 1. Invalid
command syntax, backtest strategy selection or backtest parameter values
exit 2. The [worked example](rfc/0012-outside-strategy.md#worked-example)
includes the timer strategy, its factory and both Cargo manifests.

## Paper session

Build both binaries from the same checkout. The [example configuration](../crates/hl-live/example.toml)
selects BTC, the fixed-spread quoter, simulator parameters, a public feed and
a relative output directory. Set `source.url` and its subscriptions to the
feed you intend to record. The example uses the public endpoint documented
in [HL-41](venues/hyperliquid.md#hl-41).

```bash
cargo build --release -p hl-live -p hl-backtest
target/release/hl-live paper --config crates/hl-live/example.toml
```

Stop with Ctrl-C (SIGINT) or send SIGTERM. The process drains the admitted
input and prints the sealed session path. Each restart gets its own directory
under `out_dir`. Keep its raw tree beside the session file. Use the printed
path for the offline check.

```bash
target/release/hl-backtest run --check-session "paper-runs/<run-directory>/session.jsonl"
```

A complete session includes the final shutdown record, the hashes of the
sealed recordings, the account and remaining work.

Run the daily check with the session and its sealed raw files in the same
relative layout. After each UTC midnight, this command checks the running
session through its latest published checkpoint and prints the UTC cutoff
and row count. It also works on a copy left by an interrupted process.
[Session file reference](session-file.md)

```bash
target/release/hl-backtest run --check-session "paper-runs/<run-directory>/session.jsonl.part"
```

## Dated price and size rules

Backtests and paper sessions can read the same local UTF-8 JSON file. Save
this example as `rules.json`. The coin, times and asset ids are synthetic.

```json
{
  "instruments": [
    {
      "network": "testnet",
      "coin": "SYNTH",
      "versions": [
        {"effective_from": "100", "sz_decimals": 2, "asset_id": "17"},
        {"effective_from": "200", "sz_decimals": 3, "asset_id": "21"}
      ]
    }
  ]
}
```

Use one history per pair of network (`mainnet` or `testnet`) and exact coin
name, including any dex prefix. Each array needs at least one entry. Use
exactly the fields shown and list versions in increasing start-time order.

- Set `effective_from` to the first exchange time covered by the version,
  using your dated records. Write it as a signed 64-bit decimal string in
  UTC Unix epoch nanoseconds.
- Set `sz_decimals` to the version's `szDecimals` from perpetual `meta`, as
  a JSON integer from 0 through 6. The simulator uses this precision for its
  size and price checks. [HL-26](venues/hyperliquid.md#hl-26) ·
  [HL-23](venues/hyperliquid.md#hl-23) · [HL-24](venues/hyperliquid.md#hl-24) ·
  [HL-25](venues/hyperliquid.md#hl-25)
- For `asset_id`, use the main-dex index in `meta` or the builder-dex
  calculation for the selected market, encoded as an unsigned 64-bit
  decimal string. [HL-53](venues/hyperliquid.md#hl-53) ·
  [HL-54](venues/hyperliquid.md#hl-54)

Write integer strings with unpadded decimal digits and a minus sign only for
negative starts. To replay a recording of the example instrument, pass
`--rules-file` once. A relative path starts at the working directory.

```bash
target/release/hl-backtest run --network testnet --coin SYNTH \
  --half-spread 1 --qty 1.001 --order-latency-ms 0 --report-latency-ms 0 \
  --maker-fee-bps 0 --rules-file rules.json --session-out session.jsonl \
  recording.hlrec.zst
```

For paper, copy `crates/hl-live/example.toml` to `paper.toml` beside
`rules.json`. Set these top-level keys before `[source]`. Set the source URL
to a feed for the selected market and its `symbols` to `["SYNTH"]`.

```toml
network = "testnet"
coin = "SYNTH"
rules_file = "rules.json"
```

Paper resolves a relative `rules_file` from the config file's directory.
Both drivers also accept absolute paths. The first command below checks
both files before the second opens the feed.

```bash
target/release/hl-live check --config paper.toml
target/release/hl-live paper --config paper.toml
```

Each driver reads the file once at startup and selects the run's network
and coin. An unreadable or invalid file, or a missing pair, stops the run
before backtest opens a recording or paper creates a run directory or
connects.

`FixedSpreadQuoter` uses the rules in force at the callback's local time.
It rounds the bid down and the ask up. For example, with `sz_decimals` 2,
a best bid of `1.2345`, a best ask of `1.2346` and a half spread of
`0.0002`, the raw targets are `1.23435` and `1.23475`. The quoter submits
`1.2343` and `1.2348`. It compares resting prices with those rounded
targets. When there is no version, or rounding yields no price for a side,
that side uses its raw target. Order size stays as configured.
[RFC 0009 D8](rfc/0009-instrument-identity.md#d8-let-a-strategy-read-the-rules-in-force)

The simulator checks the submitted price and size when the order takes
effect. A grid change during order latency can therefore invalidate an
earlier quote. A new or modified order that fails the rules at its effect
time gets an `invalid_order` rejection. An effect time before the first
version stops the run.

With a file, the backtest summary includes the selected `rules` array
immediately after `min_notional`, even without `--session-out`. Both drivers
write the same array in the built-in version 2 session's `start` row.
`--check-session` uses those embedded versions after the rules file is
deleted, for both sealed sessions and open paper checkpoints.
Without a file, each driver prints `no grid check applied` once on stderr,
built-in sessions use version 1 and the backtest summary omits `rules`.
External sessions always include `rules` in the v4 start, empty when no
file was supplied.

## Research tools

The grid runner replays the same recordings with each combination of settings.
This example compares the quickstart's 400 ms order latency with zero latency.
From the repository root, build the binary with cached Cargo dependencies and
compress the bundled recording.

```bash
cargo build --release --offline -p hl-backtest
zstd -q -o target/sample.hlrec.zst crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec
```

Save this grid as `target/grid.json`. The binary and recording paths are
relative to the grid file.

```json
{
  "binary": "release/hl-backtest",
  "recordings": ["sample.hlrec.zst"],
  "fixed": {
    "--coin": "PONS", "--half-spread": "0.00002", "--qty": "500",
    "--report-latency-ms": "250", "--maker-fee-bps": "1.5"
  },
  "axes": [{"flag": "--order-latency-ms", "values": ["400", "0"]}]
}
```

Run the grid in a new output directory and keep both sessions.

```bash
python3 -I -B research/grid_run.py target/grid.json --out target/grid-results --keep-sessions
```

`target/grid-results/runs.jsonl` lists the two summaries in grid order. In the
same directory, `runs/0/session.jsonl` holds the 400 ms session and
`runs/1/session.jsonl` holds the zero-latency session. For the full grid format
and options, run [`python3 -I -B research/grid_run.py --help`](../research/grid_run.py).

The table exporter turns a backtest or paper session into CSV files. This
command exports the 400 ms session to a new directory.

```bash
python3 -I -B research/session_tables.py target/grid-results/runs/0/session.jsonl --out target/session-tables
```

`target/session-tables/` contains five CSV files, including `orders.csv` and
`fills.csv`, plus `session.json` with the start row, end row and counts. For
the column definitions, run [`python3 -I -B research/session_tables.py --help`](../research/session_tables.py).

## Open a session in the viewer

Open the [session viewer](https://r1ck-chan.github.io/aqueduct/viewer/) or open
[`site/viewer/index.html`](../site/viewer/index.html) in a browser from your
checkout. Drop `target/grid-results/runs/0/session.jsonl` onto the page or use
**Choose file** to inspect its orders and fills. The browser reads the file on
your device. You can also open a paper session's `.jsonl.part` file.

## Layout

```text
crates/
  hl-types      fixed-point prices and sizes, instruments, orders, events
  hl-rules      dated perpetual price and size checks, next valid price
  hl-strategy   Strategy trait, its IO-free host, the example quoter
  hl-gateway    OrderGateway trait (the live client will sit behind a feature)
  hl-sim        simulated venue implementing OrderGateway (minimal)
  hl-run        record conversion, in-memory replay driver and accounting summary
  hl-backtest   recording file reader, JSON summary and command line
  hl-codec      recorder file format; decoding of Hyperliquid frames and official archives
  hl-book       L2 order book from snapshots and diffs (L4 planned)
  hl-ledger     one-instrument position, cash, fill fees and marked profit (v1, funding deferred)
  hl-recorder   raw market data recorder (v0) and example.toml
  hl-publish    offline disclosure checks and daily manifests for staged public recordings
  hl-loader     schema migrations; loads archives and recordings into ClickHouse; quality checks
  hl-risk       limits and staged shutdown                       (empty)
  hl-live       single-coin paper session capture and scheduling
  hl-watchdog   independent cancel-all process                   (empty)
docs/           documentation map, architecture, RFCs
research/       Python tools for feed timing and weekly roster churn, tests and a feed-timing report
schema/         ClickHouse migrations, applied by hl-loader
schema/local/   local ClickHouse setup, loading files and checking data quality
scripts/probes/ one-off exploration scripts and what they measured
.github/        CI workflow
```

## Conventions in one paragraph

Prices, sizes and money are `i64` fixed-point values with eight decimals;
accounting never uses floating point. Every event carries `ts_exch` (block
time) and `ts_local` (when the strategy sees it). [HL-95](venues/hyperliquid.md#hl-95)
A strategy depends only on
`hl-strategy` and `hl-types`, so the same strategy can run in backtests, paper
sessions and a future live client. Raw files are the source of truth for
data. ClickHouse can always be rebuilt from them.
