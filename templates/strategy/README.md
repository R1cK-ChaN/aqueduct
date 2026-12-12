# A two-sided strategy example

`touch_quote` demonstrates the callback, inventory accounting and a reproducible
session. It is not a profitable strategy. The pure
strategy and its host tests live in `quoter/`. The library exports a WebAssembly
module for the shipped backtester. The `quote-run` executable links the same
factory to the recording and paper drivers for runs with saved sessions.

| Factory parameter | Input |
| --- | --- |
| `qty_base` | Required positive decimal, in base units per order. |
| `position_limit_base` | Maximum absolute position in base units. Defaults to `qty_base` and must be at least that large. |

At the first two-sided BBO with a positive bid below the ask, the strategy
sets one timer for the current callback time. When it fires, the strategy
quotes the latest bid and ask with post-only orders. A gap or unusable BBO
withdraws outstanding orders and clears both prices. Quoting resumes on a
fresh two-sided BBO. The strategy consumes the BBO subscription directly.

Each buy fill adds to position and each sell fill subtracts from it. The
strategy keeps at most one outstanding order per side. It leaves partial fills
at their remaining quantity. To move a price it waits until
`order.state.is_pending()` is false, then cancels the old quote and waits
for a later BBO after the terminal report. It places a full quote only
when a complete fill on that side would keep position within the limit.

## Copy and build

Use Linux, rustup, zstd and sha256sum. In your repository, pin Aqueduct as an
`aqueduct/` Git submodule. From the directory containing that checkout:

```bash
cp -R aqueduct/templates/strategy my-strategy
cd my-strategy
cargo test --locked
cargo build --release --locked
```

The two Cargo manifests refer to that sibling checkout. For Git dependencies
instead, replace each Aqueduct `path` entry in both manifests with the same
`git` URL and full commit in `rev`, as in the following example. Keep the
local path to `quoter`. Run `cargo build --release` once to resolve the new
sources and commit the updated `Cargo.lock`.

```toml
hl-types = { git = "https://github.com/R1cK-ChaN/aqueduct.git", rev = "<full Aqueduct commit>" }
```

To rename the project, change the root package `quote-run` (also the binary
name here), its usage message and the commands below. If you rename the
`quoter` library package, update the root dependency and the Rust import
in `src/main.rs`. Change the factory's `NAME`, the `--strategy` argument
and `paper.toml`'s `strategy_name` together. Rebuild to update the lockfile.

## Run the isolated module

The library's `hl_wasm_guest::export_strategy!(TouchQuoteFactory);` exposes
the factory to the engine. From the copied project, build the library for the
module target and pass it to the backtester in the sibling checkout.

```bash
rustup target add wasm32-unknown-unknown
cargo build --locked --release -p quoter --target wasm32-unknown-unknown
(cd ../aqueduct && cargo build --release --locked -p hl-backtest)
zstd -q ../aqueduct/crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec -o target/module.hlrec.zst
../aqueduct/target/release/hl-backtest run \
  --strategy-module target/wasm32-unknown-unknown/release/quoter.wasm \
  --coin PONS --param.qty_base 500 --order-latency-ms 400 --report-latency-ms 250 \
  --maker-fee-bps 1.5 target/module.hlrec.zst
```

The engine loads the recording and prints the JSON summary. The module
receives one callback at a time. Use a native test and
`cargo test --locked -p quoter -- --nocapture` to print diagnostics while
developing. Add `--session-out target/module.jsonl` to save a v5 session.
Check it with `hl-backtest run --check-session target/module.jsonl
--strategy-module target/wasm32-unknown-unknown/release/quoter.wasm` from
the same engine build.

## Backtest, check and run on paper

From the copied project, use fresh output paths. The fixture exercises the
plumbing. Keep the compressed recording and the exact executable that wrote
the session so you can verify it later.

```bash
zstd -q ../aqueduct/crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec -o target/sample.hlrec.zst
target/release/quote-run run --coin PONS --strategy touch_quote --param.qty_base 500.00 \
  --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps 1.5 \
  --session-out target/sample.jsonl target/sample.hlrec.zst
target/release/quote-run run --check-session target/sample.jsonl
target/release/quote-run check --config paper.toml
```

The fixture smoke test omits dated price and size grid checks. Its JSON summary records
both parameters as `"500"`. A successful replay prints `session matches`
with the row count. The last command validates the BTC paper configuration
and its rules file offline.

For a BTC backtest, use the same rules and simulator settings as paper.
Replace the recording path below with your sealed mainnet BTC input.

```bash
target/release/quote-run run --coin BTC --strategy touch_quote --param.qty_base 0.001 \
  --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps 1.5 \
  --min-notional 10 --rules-file btc-rules.json \
  --session-out target/btc.jsonl /path/to/btc.hlrec.zst
```

`btc-rules.json` starts at the UTC instant the public metadata was checked.
For earlier recordings, supply a dated version supported by evidence for
that period. [HL-153](https://github.com/R1cK-ChaN/aqueduct/blob/main/docs/venues/hyperliquid.md#hl-153)

To start a paper session, run
`target/release/quote-run paper --config paper.toml`. It consumes a public
feed and simulates all orders. Stop with Ctrl-C and pass the printed session
path to the same executable's `run --check-session`.

[Strategy author guide](https://github.com/R1cK-ChaN/aqueduct/blob/main/docs/strategy-guide.md)
