# Usage

## Build and test

The Rust toolchain version is pinned in `rust-toolchain.toml`. With
[rustup](https://rustup.rs) installed, cargo downloads that version on first
use. The strategy-module tests build a Rust library for WebAssembly.
From the repository root, install its target and run the checks.

```bash
rustup target add wasm32-unknown-unknown
```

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

## List recorded days

Pass a single day directory, a flat directory of recordings or a source
directory with `YYYYMMDD` subdirectories as in
[RFC 0002 D3](rfc/0002-raw-recording-format.md#d3-one-compressed-file-per-source-per-hour).
If several sources share a directory, the source directory name selects
one. The command stops if none matches.

```bash
python3 -I -B research/recording_days.py recordings/synth-feed
python3 -I -B research/recording_days.py recordings/synth-feed --registry research/example/registry --json
```

The table spans the first through the last recorded UTC day. A day with
no files in between reads `missing`, with all 24 hours missing. A `.part`
file for today extends the list through today without adding files, bytes
or hours. Today stays `unfinished` until midnight UTC and only elapsed
hours can be missing.

`hours` counts distinct UTC hours with at least one matching file.
`missing_hours` lists the missing hour numbers. Restarts add files and
bytes. Truncated files count. The command skips symlinks and never reads
recording contents. Use `hl-loader check-day` to check the data.

`--registry` lists stages whose [public periods](experiment-records.md#period)
include the day, even if evaluation stopped before reaching it.
`--json` prints the same inventory as `recordings(directory, now=timestamp,
registry=None)` in `research/recording_days.py`. Pass a timezone-aware
`datetime`.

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

Stdout contains one JSON summary followed by a newline. The
[strategy guide](strategy-guide.md#read-the-backtest-summary) lists each field and its unit. Repeating the same
inputs and arguments produces byte-identical stdout. Stderr reports
`read_decode_ms` and `replay_ms` on one line. The exit status is 0 for a
completed run, 1 for file IO, rules, replay or accounting errors, 2 for
invalid arguments or a first factory rejection, and 3 for a strategy module
failure.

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

To read fills alongside market prices and split profit by source, run
`hl-backtest analyze --session session.jsonl --out analysis` on a backtest
or paper session. [Options and output fields](analysis.md)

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

### Reuse decoded recordings

For repeated runs, decode the recordings once for all the coins you plan
to replay. Pass the same raw paths to `run` along with `--decoded`.

```bash
target/release/hl-backtest decode --network testnet \
  --coin SYNTH --coin OTHER --out replay-cache --jobs 2 \
  first.hlrec.zst next.hlrec.zst
target/release/hl-backtest run --network testnet --coin SYNTH \
  --decoded replay-cache --half-spread 1 --qty 1 \
  --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps 1.5 \
  first.hlrec.zst next.hlrec.zst
```

`decode` defaults to `mainnet` and one worker. `--jobs` limits the number
of recordings decoded concurrently. Each worker decodes a frame once for
all requested coins. Rerunning `decode` keeps valid files with a matching
raw file stamp and replaces stale entries so later runs can skip hashing.
It names truncated recordings on stderr and skips them.

`run` still checks and orders the raw headers. It reuses each match for
the raw content, network, coin and decoder build, and reads the rest from
raw. The timing line on stderr adds `decoded_files=<used>/<total>`.
A damaged match stops the run and names the file. Delete it and rerun
`decode` to rebuild it. Only `decode` writes to the directory, so runs
can share a read-only copy. You can delete the entire directory.

Keep the raw recordings. `run --check-session` always hashes and replays
them independently and does not accept `--decoded`.

### Write the account over time

Add `--account-out account.csv` to a backtest to save the account without
keeping a session. The default interval is 60000 ms. For one-second rows,
add `--account-interval-ms 1000`. This flag requires `--account-out` and
a positive whole number of milliseconds that divides 86400000 evenly.

Intervals start at UTC midnight and include their start but exclude their
end. The same exchange-time steps that produce `pnl` produce the CSV.
Each row ends at the last usable quote or delivered fill in its interval.
Intervals with neither have no row. Only the header remains if there are
no steps. Amounts are fixed-point decimal strings. Funding is excluded.

| Column in file order | Meaning |
| --- | --- |
| `interval_start_ms` | Inclusive start in exchange epoch milliseconds |
| `marks` | Usable BBO midpoints applied in the interval |
| `fills` | Fills applied in the interval |
| `bought_qty`, `sold_qty` | Base units filled on each side in the interval, each positive or zero |
| `mark_px` | Last usable midpoint so far, empty before the first |
| `position` | Signed base units held after the last step |
| `low_position`, `high_position` | Smallest and largest position after any step in the interval |
| `cash` | Cumulative trading cash before fees |
| `fees` | Cumulative fill fees, including rebates |
| `net` | Profit after fees, empty for an open position without a mark |
| `low_net`, `high_net` | Lowest and highest defined net after any step in the interval, both empty if none was defined |

Future columns can only be appended. `--session-out` and `--account-out`
can be used together with different paths. If any requested destination
or its `<path>.part` already exists, the engine stops before replay.
It writes each file through `<path>.part` and renames both before printing
the summary. If a rename or the summary write fails, the engine tries to
remove every file it renamed and reports the original error.
`--check-session` rejects both account flags.

## Export a recording for market replay

Export one coin once and reuse the result with any strategy session over
the same recordings. The command takes one or more compressed files in the
same format as `run` and needs no strategy settings.

```bash
cargo run --release -p hl-backtest -- market --coin SYNTH --out market \
  first.hlrec.zst next.hlrec.zst
```

`--network mainnet|testnet` defaults to `mainnet`. `--chunk-ms` defaults to
`300000` (five minutes). Use a positive whole number of milliseconds that
divides 86400000 evenly so chunks start at multiples of that length from UTC
midnight. The command refuses an existing output directory or its `.part`
path. It stages the expanded rows on disk, so allow space for a temporary
copy of the output. It renames the new `.part` directory only after writing
all chunks and `index.json`. The [market export reference](market-export.md)
explains how to find a time, read a chunk on its own and handle gaps.

One day of data from an active market took about 35 seconds and 600 MB of
memory to export and produced about 530 MB of output.

## Run your own strategy

Build the copied template's library for `wasm32-unknown-unknown` and pass
the resulting artifact to the shipped engine. From the directory containing
your Aqueduct checkout, run these commands on the bundled public fixture.

```bash
cp -R aqueduct/templates/strategy my-strategy
(cd aqueduct && cargo build --locked --release -p hl-backtest -p hl-live)
cd my-strategy
rustup target add wasm32-unknown-unknown
cargo test --locked
cargo build --locked --release --target wasm32-unknown-unknown
module=target/wasm32-unknown-unknown/release/touch_quote.wasm
zstd -q ../aqueduct/crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec -o target/sample.hlrec.zst
../aqueduct/target/release/hl-backtest run --strategy-module "$module" \
  --coin PONS --param.qty_base 500.00 --order-latency-ms 400 --report-latency-ms 250 \
  --maker-fee-bps 1.5 --session-out target/sample.jsonl target/sample.hlrec.zst
../aqueduct/target/release/hl-backtest run --check-session target/sample.jsonl --strategy-module "$module"
```

A relative module path starts in the working directory. `--strategy`
defaults to the module factory's name. Supply its settings with
`--param.KEY VALUE`. Success writes the JSON summary to stdout and
`callbacks`, `read_decode_ms` and `replay_ms` to stderr. A module failure
exits 3 and names the phase and cause. The author guide covers writing and
testing the callback, debugging a failure and reading the results.
[Strategy author guide](strategy-guide.md)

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

In the copied project, the template's `paper.toml` selects `touch_quote`
with `strategy_name`, sets `strategy_module` to the release artifact and
supplies its string parameters in `[strategy]`. The module path is relative
to the config file. Validate the config offline, then run paper.

```bash
../aqueduct/target/release/hl-live check --config paper.toml
../aqueduct/target/release/hl-live paper --config paper.toml
```

The offline check prints `paper config OK` and the module SHA-256. Paper
reads and hashes the module once at startup and reports the digest on
stderr. A later replacement of the file takes effect on a new run. Supply
`--strategy-module PATH` when checking either the sealed or partial v5 file.

If a strategy fails, paper exits 3 and leaves `session.jsonl.part`, sealed
raw files and any open raw part in the run directory. The failure line
names the callback and logical time for an event failure. Check the partial
file through its last published midnight. Before the first checkpoint the
checker reports `nothing to check yet`. On SIGINT or SIGTERM a module gets
one second to drain after the watcher observes the signal (up to 50 ms).
If guest work continues, the watcher requests interruption. At the next
runtime interruption check, the engine keeps the partial session and exits
1. Joining the source and flushing files add their own time.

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
Module sessions always include `rules` in the v5 start, empty when no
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

### Reproduce a recorded run

On Linux, give [the command](../research/reproduce.py) a registry, experiment
ID, stage and successful run ID. Put trusted `hl-backtest` builds together
in one directory. Supply the original compressed recordings by basename,
either together or one directory per day. The command verifies the
[recorded inputs](rfc/0014-experiment-records.md#d3-keep-enough-to-repeat-one-run)
before starting the engine. Keep real data outside Git working trees.

```bash
python3 -I -B research/reproduce.py registry E0001 screen r1 \
  --engines engines --recordings recordings --export-engine target/release/hl-backtest
```

`run` always uses the build matching the recorded SHA-256. For `market`
and `analyze`, point `--export-engine` at a recent trusted build that
can read the recording and session. Omit it to use the recorded build
for all three commands.

Read `state` in the printed job. `equal` means the summaries match byte
for byte. The files are in the directory named by `result.run` in the
cache, which is `.cache/aqueduct` in your home directory unless you pass
`--cache`. It holds `summary.json`, `session.jsonl`, `account.csv` and
`engine.log`. The account uses the recorded interval or one second if
none was recorded.

After a match, `market` writes `market/` and `analyze` writes `analysis/`.
If a command is unavailable or rejects the input, the job stays `equal`
and keeps the session, account and any successful export. Look in
`result.missing.market.message` or `result.missing.analyze.message` for
the reason. Repeating the command retries incomplete exports.

For `different`, compare `stored-summary.json` with `summary.json`.
`result.fields` lists changes, with `bytes` for formatting alone. Both
outcomes exit successfully. When space is tight the cache drops exports
first. If it cannot store the run, `result.run` is null and
`result.missing.cache.message` explains why.
`failed` means the comparison could not finish. It exits with status 1
and gives the reason in `result.message`.

For a hidden stage, add `--private DIR` with the matching owner-only tree.
Its output goes under `private/` in the cache. Use `--cache DIR` to choose
another owner-only cache. The shared `--cache-limit` defaults to 20 GB and
evicts the least recently used idle entries first. `--output-limit` defaults
to 2 GiB for one job. Both size options take bytes. The 600-second
`--time-limit` leaves room for a day of replay, market export and analysis
at low priority while bounding the wait for the next job.

## Registry page data

Generate a fresh synthetic pair and export the demo JSON into a new directory.
The output contains `registry.json`, `experiment/<ID>.json` and `status.json`.
The demo includes the published hidden results and omits all owner files.

```bash
python3 -I -B research/generate_experiments.py target/example
python3 -I -B research/registry_pages.py target/example/registry --private target/example/private --out target/demo
```

The [page module](../research/registry_pages.py) reads [experiment records](experiment-records.md)
on Linux. Keep real data outside Git working trees. Pass `private=` to use
the matching private tree. The module keeps owner files in a sibling named
`owner-<registry_id>`. Both directories must belong to the user and have mode
`0700`. The module creates the owner directory on the first write. Without
`private`, reads show public results and actions return an error.

Source previews read regular files in memory. Each archive allows 2,048
headers, 8 MiB per file and 16 MiB of file contents in total. Binary files,
invalid UTF-8 and files over 256 KiB have `null` text.

Owner files use UTF-8 JSON with a final newline. `time` is UTC in the
[record format](experiment-records.md#encoding). Each row lists all fields.

| Owner file | Fields and meaning |
| --- | --- |
| `reviews/E0001/0001.json` | `mark` is `ok`, `suspicious` or `invalid`. `note` is text up to 16 KiB and may be empty. `time` records the review. Each review takes the next number for that experiment. |
| `views.jsonl` | Each line has `experiment` (ID), `stage` (name) and `time`. Each explicit open of a hidden result syncs one line before returning the numbers. Synthetic results skip this log. |
| `pause.json` | `time` records the pause request. The evaluator finishes its current run and waits while this file exists. Resume removes it. |
| `status.json` | The evaluator may atomically replace this file with `time`, `state` (`idle`, `running`, `paused` or `failed`), `experiment` (ID or `null`), and run counts `finished` and `total`. Absence means no evaluator reports here. |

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
  hl-wasm-wire  IO-free strategy module frame codec
  hl-wasm-guest SDK exporting a strategy factory as a core WebAssembly module
  hl-wasm-host  Wasmtime admission, metering and engine-side action validation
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
Strategy authors use `hl-strategy` and `hl-types` for decisions and
`hl-wasm-guest` to export the module that runs in backtests and paper. Raw files are the source of truth for
data. ClickHouse can always be rebuilt from them.
