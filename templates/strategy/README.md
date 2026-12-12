# Two-sided strategy example

Copy this library to start a Rust strategy. The [strategy author guide](https://github.com/R1cK-ChaN/aqueduct/blob/main/docs/strategy-guide.md)
covers the callback, order lifecycle, simulator time, session fields and error diagnostics.

Place your project next to a checkout named `aqueduct`, pinned to the engine
revision. From their parent directory:

```bash
cp -R aqueduct/templates/strategy my-strategy
cd my-strategy
cargo test --locked -- --nocapture
rustup target add wasm32-unknown-unknown
cargo build --locked --release --target wasm32-unknown-unknown
(cd ../aqueduct && cargo build --locked --release -p hl-backtest -p hl-live)
```

Edit `src/lib.rs` and exercise the callbacks in native tests. The macro
`hl_wasm_guest::export_strategy!(TouchQuoteFactory);` exports the factory to
both engines. Changing the Cargo package name changes the Wasm filename.
Changing the factory's `NAME` changes the `strategy_name` in `paper.toml`.

## What the example trades

On a two-sided BBO with a positive bid below the ask, the strategy schedules
one timer for the current callback time. When it fires, the strategy quotes the
latest bid and ask with post-only orders. A gap or unusable BBO withdraws the
orders until a fresh two-sided BBO arrives.

Each buy fill adds to inventory and each sell fill subtracts from it.
The strategy keeps one outstanding order per side and leaves its unfilled
quantity in place after a partial fill. To move a price it waits for pending
requests, cancels the old quote, then waits for a BBO after the terminal report.

| Factory parameter | Meaning |
| --- | --- |
| `qty_base` | Required positive decimal, in base units per order. |
| `position_limit_base` | Maximum absolute position after a full fill. Defaults to `qty_base` and must be at least that large. |

## Replay the public fixture

Run from the copied project with fresh output paths:

```bash
module=target/wasm32-unknown-unknown/release/touch_quote.wasm
engine=../aqueduct/target/release
zstd -q ../aqueduct/crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec -o target/sample.hlrec.zst
"$engine/hl-backtest" run --strategy-module "$module" --coin PONS --param.qty_base 500.00 \
  --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps 1.5 \
  --session-out target/sample.jsonl target/sample.hlrec.zst
"$engine/hl-backtest" run --check-session target/sample.jsonl --strategy-module "$module"
"$engine/hl-backtest" analyze --session target/sample.jsonl --out target/analysis
"$engine/hl-live" check --config paper.toml
```

The summary records both parameters as `"500"`. A successful replay prints
`session matches` and the row count. The last command validates the example
BTC paper config, its module and dated rules offline. The sample rules start at
the UTC instant the public metadata was checked. For earlier BTC recordings,
supply rules dated for that period. [HL-153](https://github.com/R1cK-ChaN/aqueduct/blob/main/docs/venues/hyperliquid.md#hl-153)

Run `"$engine/hl-live" paper --config paper.toml` to simulate orders on the
public feed. Stop with Ctrl-C. Pass the printed session path and the same
module to `hl-backtest run --check-session`. Keep the recording, module and
engine build for replay.
