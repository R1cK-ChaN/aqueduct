# A two-sided strategy example

`touch_quote` demonstrates the callback, inventory accounting and a reproducible
session. It is not a profitable strategy. The pure
strategy and its host tests live in `quoter/`. The `quote-run` executable
links the factory to the recording and paper drivers.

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
at their remaining quantity. To move a price it cancels the old quote and
waits for a later BBO after the terminal report. It places a full quote only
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

The JSON summary records both parameters as `"500"`. A successful replay
prints `session matches` with the row count. The last command validates the
paper configuration offline. To start a paper session, run
`target/release/quote-run paper --config paper.toml`. It consumes a public
feed and simulates all orders. Stop with Ctrl-C and pass the printed session
path to the same executable's `run --check-session`.

[Strategy author guide](https://github.com/R1cK-ChaN/aqueduct/blob/main/docs/strategy-guide.md)
