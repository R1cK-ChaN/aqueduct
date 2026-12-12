# Write and run a strategy

Build a Rust library as a WebAssembly module. The shipped `hl-backtest` and
`hl-live` run the same module in backtest, session verification and paper.
You supply the callback and its settings. The engine owns the recordings,
clock, order IDs, matching, ledger and output.

## Create the project

On Linux, install rustup, zstd and GNU coreutils. Start in the directory
containing a pinned Aqueduct checkout named `aqueduct`. Build the engines
there and copy the [strategy template](../templates/strategy/) beside it.

```bash
(cd aqueduct && cargo build --locked --release -p hl-backtest -p hl-live)
cp -R aqueduct/templates/strategy my-strategy
cd my-strategy
```

Edit `src/lib.rs`. The template quotes at the best bid and ask, waits for
a timer before it starts and counts pending orders toward its position
limit. It includes native tests, a lockfile, a pinned Rust toolchain, a
paper configuration and a dated BTC rules example.

The manifest builds a `touch_quote` library with
`crate-type = ["cdylib", "rlib"]`. Keep the SDK (`hl-wasm-guest`),
`hl-strategy` and `hl-types` on the same Aqueduct revision. If using Git
dependencies, pin all three to the same full `rev` and commit the updated
lockfile. The package name determines the Wasm filename. The factory name
below selects the strategy inside it.

## Write the callback

Implement `hl_strategy::Strategy`. Store the state you need between
callbacks on the strategy, such as the last usable quote, signed inventory
and outstanding timer IDs. Each run starts with a fresh instance.

```rust
use hl_strategy::{Actions, Context, Strategy};
use hl_types::{Event, MarketEventKind};

struct WithdrawOnGap;

impl Strategy for WithdrawOnGap {
    fn on_event(&mut self, ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        if let Event::Market(market) = event
            && market.kind == MarketEventKind::FeedGap
            && ctx.orders().for_instrument(market.instrument).next().is_some()
        {
            actions.cancel_all(Some(market.instrument));
        }
    }
}
```

The host calls `on_event` once per event. There is no startup callback.
Register the first timer from the first event, or wait for the first usable
quote if the timer needs a price. The host first applies any order report
to the local order table, then lends you a read-only `Context` and an empty
`Actions`. Append requests to `actions`. The host marks affected orders
pending after you return, so a second lookup during the same callback
cannot see a placement you just requested. Save the ID returned by `place`
if you need it immediately.

| `Context` method | What the callback can read |
| --- | --- |
| `now` (`ctx.now()`) | The current logical local time. Use it to measure time between decisions and set deadlines. |
| `orders` (`ctx.orders()`) | Locally known pending and resting orders across this host. A delayed report can make this view differ from the simulator's resting orders. |
| `rules` (`ctx.rules(instrument)`) | `Option<RuleVersion>` for this instrument at `ctx.now()`. `None` means no rules were loaded or there is no coverage yet. The context gives no access to future versions. |

### Price and size grid

Use the current rule to validate size and round each quote outward. For
example, a `50000.1` target with the mainnet BTC example rules rounds down
to `50000` on the bid and up to `50001` on the ask.
[Price grid](venues/hyperliquid.md#hl-23) · [BTC example](venues/hyperliquid.md#hl-153)

```rust
use hl_strategy::Context;
use hl_types::{InstrumentId, Px, Qty};

fn quote_prices(ctx: &Context<'_>, instrument: InstrumentId, bid: Px, ask: Px, qty: Qty)
    -> Option<(Px, Px)>
{
    let rules = ctx.rules(instrument)?;
    rules.check_size(qty).ok()?;
    let bid = rules.price_at_or_below(bid).ok().flatten()?;
    let ask = rules.price_at_or_above(ask).ok().flatten()?;
    Some((bid, ask))
}
```

This helper returns no quote if coverage is missing, the size fails, or
either rounded price is unavailable. To validate an existing price, call
`rules.check_price(px)`. The simulator rechecks price and size when a place
or modify takes effect. A grid change during order latency can produce
`InvalidOrder`. Missing coverage at effect time in a loaded history stops the run.

## Events

| `Event` variant | Payload and response |
| --- | --- |
| `Market` | `MarketEvent { instrument, ts_exch, ts_local, kind }`. Select the instrument passed to your factory. Update market state from `kind`. |
| `Order` | `OrderEvent { instrument, cloid, ts_exch, ts_local, kind }`. The client order ID (`cloid`) follows an order through modifications. Account for a fill from the report itself even if the order has already left the table. |
| `Timer` | `TimerEvent { id, ts_local }`. `id: TimerId` is your `u64` label. Run the scheduled work if it is still wanted. A recurring timer must register its next firing. |

The drivers deliver one coin's decoded inputs in receipt order. The source
subscriptions and the frames actually present determine which callbacks
you get. A `bbo` frame supplies a top-of-book quote, `trades` supplies
individual trades, `l2` supplies snapshots and changes, and a decoded
`l2Book` frame supplies a snapshot. Subscribing only to `bbo` and `trades`
gives no depth updates. A depth update does not generate another BBO
callback. Connection acknowledgements and pongs do not call the strategy.
[Incremental depth](venues/hyperliquid.md#hl-66) · [Book snapshots](venues/hyperliquid.md#hl-76) · [BBO](venues/hyperliquid.md#hl-78) · [Trade batches](venues/hyperliquid.md#hl-81)

| `MarketEventKind` variant | Fields and how to use them |
| --- | --- |
| `Bbo` | `bid` and `ask` are each `Option<Level>`. Replace both cached sides on each update, including a side that becomes `None`. Compute a midpoint only with two usable prices and `bid.px < ask.px`. A strategy that requires both sides can withdraw quotes when either is missing. |
| `Trade` | `tid` identifies the public trade, `px` is the execution price, `qty` the positive base size, and `aggressor` (`Side::Buy` or `Side::Sell`) the crossing side. Use it as market information. Only your own fill report changes inventory. [Trade side](venues/hyperliquid.md#hl-83) |
| `L2Snapshot` | Replace the visible book with `bids` (highest first) and `asks` (lowest first). A `Level` has `px`, aggregate `qty` and `orders`, a count with zero used when the source supplies no count. Depth beyond the last level is unknown. [Snapshot levels](venues/hyperliquid.md#hl-76) |
| `L2Diff` | Apply `remove_bids` and `remove_asks` as zero-based positions in the **pre-diff** sides. Then insert or replace each level by price in `set_bids` and `set_asks`. Keep best price first. Ignore diffs until a valid snapshot, and skip diffs whose `ts_exch` is at or before that snapshot. Discard an inconsistent reconstruction and wait for a valid snapshot. [Removal positions](venues/hyperliquid.md#hl-71) · [Updates](venues/hyperliquid.md#hl-72) · [Snapshot time](venues/hyperliquid.md#hl-75) |
| `FeedGap` | No payload. A disconnect, shutdown, dropped record, recorder process change, truncated file or failed `l2` decode for this or an unidentified coin can produce it. Invalidate cached prices and depth, withdraw exposed quotes if appropriate, and suspend decisions until the inputs your rule requires have returned. A depth-based strategy needs a fresh snapshot. A BBO-only strategy can resume on a fresh usable BBO. A gap does not cancel orders or reset your position. |

## Time and visibility

The engine delivers market events in recorder receipt order and derives
the callback time from the recorded receipt clocks. `Timestamp` is signed nanoseconds since the Unix epoch. For a market update
`ts_exch` is the source's exchange time. A gap carries the raw receipt wall
stamp in that field. For an order report it is the simulated time of the
effect or fill. `ts_local` is when the strategy can observe the event.
Market delivery takes the latest of the raw receipt wall stamp, anchored
monotonic receipt stamp, exchange time (when present) and preceding local time.
Exchange times can go backwards in receipt order. Use `ctx.now()` for
decisions and `Timestamp::from_nanos`, `as_nanos` or `std::time::Duration`
for arithmetic within range. [Exchange time](venues/hyperliquid.md#hl-95)

At one local timestamp the drivers use the following order.

1. All market inputs, including gaps, in file, record and payload order.
   The simulator processes each input before the corresponding callback.
2. Due order reports in creation order for a tied deadline. Only now does
   the callback see the changed order table.
3. Due timers in registration order. The scheduler rechecks for due reports
   before firing the next tied timer.

A request sent at local time `T` has simulated effect time
`T + order_latency`. It takes a received BBO or admitted trade with exchange
time **strictly later** than that effect time to prove it. Equality, a
timer, a depth update or a gap leaves the request pending. The simulator applies proven
requests in effect-time order and then submission order **before** applying
the proving quote or matching its trade. The report is due at the later of
its exchange time plus `report_latency` and the proving input's local
receipt time. Reports for the same `cloid` cannot overtake each other.
Already determined reports and timers can arrive during silence. At the
inclusive stop, unproved requests and future deadlines remain outstanding.

Only a qualifying trade strictly after the order takes effect can fill it.
For example, place at local 100 ms with 10 ms order latency and 5 ms report
latency. A BBO stamped 110 ms cannot prove the place. A trade stamped
111 ms and received at 130 ms can. The strategy sees the trade callback
at 130 ms, then the place report at 130 ms, even though its effect time was
110 ms. A timer due at 130 ms fires after both.

A strategy cannot see later data. The module has no imports. It receives
one event and the rule in force at the logical clock, with no access to the
recording, future rule versions, host files, environment, network, stdout
or wall clock.

The regression test compares the complete sequence of session rows before
the end row on a recording cut at several seeded record boundaries. Those
rows must be a byte-identical prefix of runs on the full recording and on
one with different data after the cut. It exercises both fill models, zero
and nonzero latency, order changes, fills and timers. A probe inside the
module checks that the clock never moves backward, the callback time equals
the event's local time and no exchange timestamp is in the future. The
same comparison must catch a test strategy given the recording's final
price at every cut. [Recording-prefix tests](../crates/hl-backtest/tests/sessions/causality.rs)

## Actions and reports

| `Actions` method | Request or result |
| --- | --- |
| `place` (`place(order)`) | Append a place request and return a fresh deterministic `ClientOrderId`. At effect time the simulator either rests the order and reports `Accepted`, or reports `Rejected`. |
| `modify` (`modify(instrument, cloid, px, qty)`) | Set a live order's limit price and **remaining** quantity at effect time. Reuse its ID. `Modified` confirms the new terms. `ModifyRejected` leaves any remaining order on its previous terms. |
| `cancel` (`cancel(instrument, cloid)`) | Remove one live order at effect time. Expect `Canceled` or `CancelRejected`. A fill can win the race. |
| `cancel_all` (`cancel_all(Some(instrument))` or `cancel_all(None)`) | At effect time remove all resting orders on that instrument or all instruments, respectively. Each removed order gets a `Canceled`. An empty match emits no report. |
| `set_timer` (`set_timer(at, id)`) | Register one `Timer` at `max(at, ctx.now())`. Each registration fires once if its deadline is reached. Reusing an ID adds another timer. To retire one, ignore its ID when it fires. Schedule repeats strictly in the future to allow the driver to advance. |
| `try_batch` | Used by the module adapter to stage and validate a callback’s requests. The engine commits the requests and their order IDs together on success. |
| `order_actions` (`order_actions()`) | Inspect this callback's ordered `&[OrderAction]`, for example in a test. |
| `timer_requests` (`timer_requests()`) | Inspect this callback's ordered `&[TimerRequest]`, each with requested `at` and `id`. |
| `is_empty` (`is_empty()`) | True if this callback requested neither orders nor timers. |

| `OrderSpec` field | Value to supply |
| --- | --- |
| `instrument` | The `InstrumentId` supplied to the factory for this network and coin. |
| `side` | `Side::Buy` for a bid, `Side::Sell` for an ask. |
| `px` | Positive limit price in quote units per base unit. Check the price grid when rules are present. |
| `qty` | Positive base size. Check size precision and representable notional. `Context` cannot read the simulator's minimum notional. To check it before submission, give the strategy its own parameter and set it to the same value as the simulator. |
| `tif` | Use `TimeInForce::Alo` (post-only). The simulator rejects `TimeInForce::Gtc` and `TimeInForce::Ioc`. [Post-only](venues/hyperliquid.md#hl-15) |
| `reduce_only` | Use `false`. The simulator rejects `true`. Enforce your own inventory limits. |

| `OrderEventKind` variant | What the report tells you |
| --- | --- |
| `Accepted` | `oid: OrderId` assigns the simulated venue ID. Continue identifying the order by `cloid`. Check the local state before issuing another request. |
| `Rejected` | The place failed with `reason: RejectReason`. The order has left the table. Re-evaluate its terms before placing again. |
| `Filled` | `Fill { tid, oid, side, px, qty, liquidity, fee }` describes one execution. `tid` identifies the simulated execution, `oid` the order, `side` your side and `px` the execution price. `qty` is this fill's positive base size. `liquidity` is `Maker` or `Taker` (the simulator produces maker fills). `fee: Usd` is the charge, negative for a rebate. Book the fill even if partial or a cancel is pending. [Fees](venues/hyperliquid.md#hl-29) |
| `Modified` | `px` and `qty` are the confirmed price and remaining size. Fills already reported still count toward cumulative filled size. |
| `ModifyRejected` | `reason: RejectReason` explains the failed change. Re-read the remaining size and price before trying again. |
| `Canceled` | `reason: CancelReason` explains removal of the unfilled remainder. Previous fills still count. |
| `CancelRejected` | `reason: RejectReason` explains the failed cancel. Reconcile with the table. An already fully filled order stays absent. |

| `RejectReason` | Usual cause in the simulator |
| --- | --- |
| `WouldCross` | A buy is at or above the known best ask, or a sell at or below the known best bid. Among BBOs received before the proving input, the simulator uses the newest exchange stamp at or before the order's effect time. An absent opposite quote cannot trigger this check. Depth alone does not set the post-only quote. [Post-only model](venues/hyperliquid.md#hl-15) |
| `BelowMinNotional` | Limit price times requested size is below the configured minimum. This also applies to the new remaining size on a modify. [Minimum order value](venues/hyperliquid.md#hl-27) |
| `InvalidOrder` | Nonpositive price or size, unrepresentable notional, or a submitted price or size outside the dated rules in force at effect time. |
| `DuplicateClientOrderId` | A place reused a previously submitted ID, including one from a failed placement. `Actions::place` allocates the ID for you. |
| `UnknownOrder` | A cancel or modify reached the simulator after the target had left, or used an unknown ID. |
| `Unsupported` | The request supplied an unsupported time in force or asked for reduce-only execution. |

| `CancelReason` | Cause |
| --- | --- |
| `Requested` | A cancel or cancel-all took effect. |
| `Venue` | Unsolicited venue cancellation in the interface. The current simulator generates requested cancellations only. [Venue cancels](venues/hyperliquid.md#hl-36) |

## Open orders and inventory

Use `ctx.orders().get(cloid)` to look up one order, `for_instrument(id)`
to iterate one instrument, or `iter()` for all. Iteration is in client ID
order. `len()` and `is_empty()` count pending as well as resting orders.
Each `Order` carries its `cloid`, optional `oid`, `instrument`, `side`,
`tif`, `reduce_only`, `px`, `open_qty` (remaining size), `filled_qty`
(cumulative executed size), and `state`.

| `OrderState` | What to do |
| --- | --- |
| `PendingNew` | Place sent, awaiting its place report. Its requested price and remaining size are visible. Count it toward exposure. |
| `Open` | Accepted with no fills. Modify or cancel by `cloid` if the decision has changed. |
| `PartiallyFilled` | Accepted with fills and positive remaining size. Size any change from `open_qty`. |
| `PendingModify` | One or more modifies await a report. Each successful modify updates the price and remaining size. Track requested terms yourself if your risk calculation needs them. |
| `PendingCancel` | A cancel or cancel-all is in flight for this order. The remaining size can still fill. Wait for the reports. |

For a live order, `order.state.is_pending()` stays true until every request
for that `cloid` has been answered. An outstanding cancel takes precedence
over a modify, and a modify takes precedence over an unacknowledged place.
Each `Modified` or `ModifyRejected` answers one modify. If two modifies
are in flight, the first reply leaves the order pending. Each `CancelRejected`
answers one cancel. If a modify is still outstanding after the last cancel
is rejected, the state becomes `PendingModify`. A partial fill updates
`open_qty` and `filled_qty` and leaves all outstanding requests pending.
Once all requests have been answered, a live order is `Open` or `PartiallyFilled`.

Full fills, cancellations and rejected placements remove the order before
their report callback. A partial fill before a place acknowledgement leaves
an unmodified, uncanceled order in `PendingNew`. A later acknowledgement
after a full fill leaves it absent.

`Context` provides no position, cash, midpoint or book. Start inventory at
`Qty::ZERO` and book every own fill, adding buys and subtracting sells.
Reserve capacity on each side independently. With limit 5, position +3
and a pending bid for 2, no further buy fits even if its cancel is already
in flight. Count requests made earlier in the **same** callback too.

A modify sets a new **remaining** quantity when it takes effect. The old
quantity can fill in the meantime. For a bid, reserve
`position + open_qty + requested_qty <= limit`. For an ask, require
`position - open_qty - requested_qty >= -limit`. If several modifies
are in flight, sum their requested quantities in `requested_qty`. Include
exposure from all other same-side orders in each bound. For example, a bid
with 2 open can fill 1.99 before a modify to 3 takes effect, then fill another 3.
Keep each requested quantity reserved until its modify outcome or the terminal
report, even if you have also sent a cancel. The template avoids this
overlap by waiting for the terminal report before sizing a replacement.

## Numbers and determinism

`Px`, `Qty` and `Usd` store signed `i64` counts of 0.00000001 in
price, base-size and settlement units. Parse decimal strings with
`"0.1".parse::<Qty>()`. Formatting returns the shortest exact decimal.
Use `as_e8()` with checked integer arithmetic and `from_e8`, or widen
intermediates to `i128`. `px.notional(qty)` returns `Option<Usd>` and
truncates toward zero at eight decimal places. `bid.midpoint(ask)` rounds
down. Keep `overflow-checks = true` and `panic = "abort"` in
`[profile.release]`. Check input-dependent arithmetic and timer deadlines.
[Settlement units](venues/hyperliquid.md#hl-28)

Strategies can use `std` collections and scalar `f64` for signals. Convert
at the boundary to fixed-point prices and sizes. Iterate in a stable order
(for example, a `Vec` or `BTreeMap`), seed any randomness reproducibly and
use only engine time. Request order determines the IDs and execution
priority your decisions receive.

## Build a factory

Keep the IO-free strategy in a library. Implement `hl_strategy::StrategyFactory`
for a constructor such as the template's `TouchQuoteFactory`. Set `NAME` to one stable, case-sensitive string literal and
`type Strategy` to your callback type. Implement this method with `BuiltStrategy` from `hl_strategy`
and `InstrumentId` from `hl_types`.

```rust
fn build(
    &self,
    instrument: InstrumentId,
    parameters: &[(String, String)],
) -> Result<BuiltStrategy<Self::Strategy>, String>
```

Use the instrument supplied by the driver. Accept UTF-8 key/value pairs in any
order. Reject duplicates, unknown keys, malformed or out-of-range values and
missing required keys with an error that names the setting. Apply defaults,
then return `BuiltStrategy { strategy, parameters }` with fresh initial state.
Return **every effective setting**, including defaults, in a fixed order and
canonical spelling. Calling `build` again with those returned pairs must produce
the same initial state and exactly the same ordered pairs. Before a new run,
the drivers rebuild the strategy from the returned pairs and refuse to start
if the second build returns different pairs or changes their order. Test the
round trip and invalid inputs. Replaying a saved session uses the recorded pairs.

For example, `touch_quote` requires `qty_base` and defaults `position_limit_base`
to that quantity. Passing only `qty_base=500.00` records
`{"position_limit_base":"500","qty_base":"500"}`. The callback quotes at the
best bid and ask with one order per side. Its timer enables quoting after a
usable BBO.

## Test a callback without a feed

This complete unit test tracks a fill and schedules a one-shot timer. The
test passes the report directly to `StrategyHost`. In `StrategyHost::new(strategy, tag)`,
the second argument is a `u8` strategy tag included in every client order ID
the host generates. Use a constant tag when comparing runs. The host collects actions
and updates the order table. In a unit test you supply subsequent events,
including any acknowledgements, fills or timer firings that you want to exercise.
`host.strategy()` gives tests a shared reference. To set inventory on a
running host, deliver a fill report as below and assert on the resulting
position or next action.

```rust
use hl_strategy::{Actions, Context, Strategy, StrategyHost};
use hl_types::{
    ClientOrderId, Event, Fill, InstrumentId, Liquidity, OrderEvent, OrderEventKind,
    OrderId, Qty, Side, TimerId, Timestamp, TradeId, Usd,
};

#[derive(Default)]
struct Inventory(Qty);

impl Strategy for Inventory {
    fn on_event(&mut self, ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        if let Event::Order(OrderEvent { kind: OrderEventKind::Filled(fill), .. }) = event {
            match fill.side {
                Side::Buy => self.0 += fill.qty,
                Side::Sell => self.0 -= fill.qty,
            }
            actions.set_timer(ctx.now(), TimerId(1));
        }
    }
}

#[test]
fn sell_fill_reduces_inventory() {
    let mut host = StrategyHost::new(Inventory::default(), 1);
    let at = Timestamp::from_millis(10);
    let fill = Fill {
        tid: TradeId(1), oid: OrderId(2), side: Side::Sell,
        px: "100".parse().unwrap(), qty: "0.5".parse().unwrap(),
        liquidity: Liquidity::Maker, fee: Usd::ZERO,
    };
    let report = Event::Order(OrderEvent {
        instrument: InstrumentId::new(1), cloid: ClientOrderId::from_u128(7),
        ts_exch: Timestamp::from_millis(8), ts_local: at,
        kind: OrderEventKind::Filled(fill),
    });
    let actions = host.on_event(&report);
    assert!(actions.order_actions().is_empty());
    assert_eq!(actions.timer_requests(), &[hl_strategy::TimerRequest { at, id: TimerId(1) }]);
    assert_eq!(host.strategy().0, "-0.5".parse().unwrap());
}
```

For an order lifecycle test, deliver a synthetic `Market` event, inspect the
returned `OrderAction::Place { cloid, order }`, then feed back `Order` events
with that `cloid` in local-time order. After each call, assert on
`host.orders()` and the decisions. Exercise a partial fill, a pending
cancel, a missing BBO side and a gap before relying on a recording.

From the copied project, run the tests on the host. Use a failing test and
`println!` or `dbg!` to inspect intermediate values. The Wasm target
discards printed output.

```bash
cargo test --locked -- --nocapture
```

## Build the module

Export the factory once at library scope. The template already does this.

```rust
hl_wasm_guest::export_strategy!(TouchQuoteFactory);
```

```bash
rustup target add wasm32-unknown-unknown
cargo build --locked --release --target wasm32-unknown-unknown
module=target/wasm32-unknown-unknown/release/touch_quote.wasm
engine=../aqueduct/target/release
```

The SDK provides ABI version 1. It exports `memory`, `aq_abi_version`,
`aq_panic_slot`, `aq_name`, `aq_reserve`, `aq_build` and `aq_event`.
A first instance initializes and builds from the supplied parameters. A
fresh instance builds from the canonical pairs and serves every callback.
The engine validates the entire response before routing orders or timers.

| Runtime limit (`core-v1`) | Allowance |
| --- | --- |
| Module file | 16 MiB, core Wasm with zero imports and no start section |
| Linear memory | 256 MiB, one unshared wasm32 memory |
| Table elements | 65,536 |
| Wasm stack | 524,288 bytes |
| Input or output frame | 1,048,576 bytes including framing |
| Orders and timers returned together | 4,096 per callback |
| Fuel per fresh instance | 1,000,000,000 for initialization plus build |
| Fuel per event | 100,000,000 including input reservation |
| Order-report and timer callbacks | A shared allowance of 100,000, refilled by 10,000 per logical second. Market events use no credit. |

On a panic the SDK leaves up to 1,024 bytes of UTF-8 text for the engine
to append to the diagnostic. A single callback can run out of fuel. A loop of inexpensive timers or
order rejections can spend the shared allowance across many callbacks.
Bound repeated work and schedule recurring timers strictly in the future.
[ABI and execution profile](rfc/0013-isolated-strategy-module.md#decisions)

## Run a recording backtest

From the copied project, compress the bundled minute of public PONS input,
run the module, and save both outputs. Use fresh output paths.

```bash
zstd -q ../aqueduct/crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec -o target/sample.hlrec.zst
"$engine/hl-backtest" run --strategy-module "$module" --coin PONS \
  --param.qty_base 500.00 --order-latency-ms 400 --report-latency-ms 250 \
  --maker-fee-bps 1.5 --session-out target/sample.jsonl target/sample.hlrec.zst > target/summary.json
```

Pass one or more sealed `.hlrec.zst` recordings. Use `--` before a path
starting with a dash. Set `--network` to `mainnet` (default) or `testnet`.
A relative module path starts in the working directory. `--strategy`
defaults to the module's case-sensitive factory name. Each
`--param.KEY VALUE` supplies one string pair. A missing key/value or duplicate key
fails. `--half-spread` and `--qty` select settings for the built-in quoter.

To replay the same recordings many times, decode them once and add
`--decoded DIRECTORY` to each run. Decisions, summary and session stay the
same. [Reuse decoded recordings](usage.md#reuse-decoded-recordings)

Order and report latencies are nonnegative whole milliseconds. Maker fees
are decimal basis points, negative for a rebate. `--min-notional` defaults
to 10 in settlement currency. The fixture run omits rules and reports
`no grid check applied`. For results you intend to evaluate, pass
`--rules-file PATH` with dated evidence for that network, coin and period.
The template's `btc-rules.json` applies to mainnet BTC from the dated
observation onward. Each additional version has an inclusive
`effective_from` (epoch nanoseconds as a string), `sz_decimals` (integer)
and `asset_id` (decimal string). Replay checks use the embedded history.
[Dated rules file](usage.md#dated-price-and-size-rules) · [BTC observation](venues/hyperliquid.md#hl-153) · [Minimum order model](venues/hyperliquid.md#hl-27)

## Read the backtest summary

Read `target/summary.json` after a successful run. Stderr reports
`read_decode_ms`, `replay_ms` and the module callback count, including
reports and timers. Paths below start at the root of the JSON object. For `rules`, read each array
element. Counts and millisecond timestamps are JSON integers. Fixed-point
amounts are decimal strings. A base unit is one unit of the selected coin.
Prices are quote units per base unit. PnL and fees use settlement currency.
[Settlement, HL-28](venues/hyperliquid.md#hl-28) · [Fees, HL-29](venues/hyperliquid.md#hl-29)

| Run settings | Meaning and unit |
| --- | --- |
| `coin`, `network`, `files` | Selected symbol, network and number of input files. |
| `strategy_name`, `strategy` | Module factory name and object of canonical string parameters. The factory defines the keys and units. |
| `half_spread`, `qty` | Built-in quoter only. Half spread in quote/base and size in base units, as supplied. Its `--half-spread` and `--qty` flags alias `--param.half_spread_quote_per_base` and `--param.qty_base`. Give each positive decimal once. |
| `order_latency_ms`, `report_latency_ms` | Configured delay from request to modeled effect, and from effect to earliest report, in milliseconds. |
| `maker_fee_bps`, `min_notional` | Fee per fill in basis points (1 bp = 0.01%) and minimum order value in settlement currency. |
| `rules.effective_from`, `rules.sz_decimals`, `rules.asset_id` | Optional `rules` array. Each version gives its inclusive start in UTC epoch nanoseconds (decimal string), size decimal places (integer 0–6) and venue asset ID (unsigned decimal string). |
| `fill_model` | `strict_trade_through` (default) or `l2_queue`. |
| `cancel_placement`, `jump_share` | Queue model only. `back` removes inferred cancellations from the back first. `jump_share` is the fraction from 0 to 1 of early additions that join ahead, default `1`. |
| `first_ts_local_ms`, `last_ts_local_ms` | First and last converted market event's local Unix time in milliseconds. The inclusive replay stop may be later than the last event. |

| Input and clock counts | What one count means |
| --- | --- |
| `events.bbo`, `events.l2_snapshots`, `events.l2_diffs` | One BBO, full depth snapshot or depth diff delivered for the selected coin. |
| `events.trades_live`, `events.feed_gaps` | One admitted public trade or one emitted gap. |
| `skipped.trades_replayed` | Historical trade excluded by the connection cutoff. |
| `skipped.decode_errors`, `skipped.rounded_values` | One failed text frame, or one price/size rounded to eight decimals in a successfully decoded frame across all coins. |
| `skipped.truncated_files` | An input ended partway through a raw record or compressed frame. |
| `gaps.disconnected`, `gaps.shutdown`, `gaps.dropped` | Gaps caused by disconnect, shutdown or a recorder drop marker, respectively. A drop marker can represent multiple lost frames. |
| `gaps.process_change`, `gaps.truncated`, `gaps.l2_decode_error` | Gaps caused by a process boundary (including legacy file boundaries), truncation, or a bad L2 frame for the selected or unidentified coin. |
| `time.negative_latency` | Raw receipt wall time precedes exchange time. |
| `time.process_clock_raised`, `time.process_clock_max_raise_ns` | Number of events for which anchored monotonic time exceeds both raw wall and exchange time, and largest excess in nanoseconds (zero when none). Gaps use wall time alone as the comparison. |
| `time.local_time_raised` | An event needed a further raise to the preceding local delivery time. |
| `time.exchange_time_out_of_order` | Non-gap market event has an exchange time below the greatest earlier non-gap exchange time in receipt order. |
| `book.snapshots`, `book.snapshots_rejected` | Snapshots accepted and synchronized, or rejected for inconsistent depth. |
| `book.diffs_applied`, `book.diffs_stale`, `book.diffs_unsynced`, `book.diffs_rejected` | Diffs applied, already covered by a snapshot, received while unsynchronized, or rejected as inconsistent. [Stale diffs, HL-75](venues/hyperliquid.md#hl-75) |
| `book.gap_desyncs` | A gap took a synchronized book out of sync. A depth-free recording has zero book counts. |

A large `time.process_clock_raised` count can be normal. Even a tiny lead
of the anchored monotonic clock over the wall clock can increment the count
on many consecutive events. Read `time.process_clock_max_raise_ns` to see
the size of the correction. `time.exchange_time_out_of_order` can also be
nonzero when trades and quotes from different channels interleave. Occasional
`time.negative_latency` or `time.local_time_raised` can occur if clocks
disagree or the wall clock steps back. Investigate differences large enough
to affect the latencies you are modeling. [Interleaving, HL-124](venues/hyperliquid.md#hl-124) · [Out-of-order frames, HL-125](venues/hyperliquid.md#hl-125)

| Orders and execution | Meaning and unit |
| --- | --- |
| `actions.place`, `actions.modify`, `actions.cancel`, `actions.cancel_all` | Order requests the strategy emitted, counted by action. A request can still be pending at the cutoff. |
| `reports.accepted`, `reports.rejected`, `reports.filled`, `reports.modified`, `reports.modify_rejected`, `reports.canceled`, `reports.cancel_rejected` | Delivered reports, counted by kind. One order may receive several fills. |
| `reports.rejections_by_reason.would_cross`, `reports.rejections_by_reason.below_min_notional`, `reports.rejections_by_reason.invalid_order` | Rejected requests that would take liquidity, are below minimum value, or have an invalid price or size. Counts combine place, modify and cancel refusals. |
| `reports.rejections_by_reason.duplicate_client_order_id`, `reports.rejections_by_reason.unknown_order`, `reports.rejections_by_reason.unsupported` | Counts for a reused new-order ID, a missing target, or an unsupported order instruction. |
| `fills.count`, `fills.bought_qty`, `fills.sold_qty` | Delivered fill count and total executed base units on each side, both reported as positive magnitudes or zero. |
| `open_orders_at_end` | Number of entries in the strategy host's local order table at the stop, including pending states. |
| `late_print_misses.trades`, `late_print_misses.qty` | Late prints that could have filled superseded order versions, and the missed allocation in base units. These are diagnostics outside the fill ledger. |
| `queue.through_fills`, `queue.at_price_fills` | Queue model only. Fill counts from prints through the order and at the order price. |
| `queue.prints_already_observed`, `queue.prints_without_estimate` | At-price encounters ignored because the depth baseline already covered the print time, or the order had no usable depth estimate. |
| `pending_at_end.actions`, `pending_at_end.reports`, `pending_at_end.timers` | Requests awaiting proof, reports awaiting delivery and timers outstanding at the inclusive cutoff. |
| `report_wait_ns.action.count`, `report_wait_ns.fill.count`, `report_wait_ns.action.delayed`, `report_wait_ns.fill.delayed` | Delivered non-fill reports and fills, and the number in each group with positive extra wait. Extra wait = delivery time − (exchange effect time + configured report latency). |
| `report_wait_ns.action.p50`, `report_wait_ns.action.p90`, `report_wait_ns.action.p99`, `report_wait_ns.action.max` | Nearest-rank percentiles and largest extra wait for non-fill reports, in ns, including zero waits. All four are `null` for an empty group. |
| `report_wait_ns.fill.p50`, `report_wait_ns.fill.p90`, `report_wait_ns.fill.p99`, `report_wait_ns.fill.max` | The same four extra-wait statistics for fills, in ns. |

| Account at the stop | Meaning and unit |
| --- | --- |
| `pnl.excluded` | Omitted cash flows, currently `["funding"]`. Position and trading cash start at zero. |
| `pnl.position`, `pnl.max_abs_position` | Final signed inventory (bought minus sold) and largest absolute inventory reached after a fill, in base units. |
| `pnl.mark_px`, `pnl.mark_ts_exch_ms` | Last usable midpoint (bid < ask, both present) and its exchange epoch time in ms. Both are `null` without a usable BBO. |
| `pnl.notional`, `pnl.fees` | Turnover summed across both sides (fill price × quantity), and total fill fees. Positive fees cost money, negative fees earn a rebate. |
| `pnl.gross`, `pnl.net` | Trading cash + position × last mark, before fees and after subtracting fees. A flat position can be valued without a mark. With open inventory a missing mark fails the run. |
| `pnl.min_net`, `pnl.min_net_ts_exch_ms` | Lowest defined net starting from zero, and exchange time in ms of the first such low. Time is `null` if net never falls below zero. This measures loss from the starting balance. |

Accounting processes marks and delivered fills in exchange-time order, applying
marks first on ties and retaining input order within each group. It checks
final net independently from the fills. Inexact accounting midpoints or
products and fixed-point overflow can stop the run.

### Plot the account over time

Add `--account-out target/account.csv` to the backtest with or without
`--session-out`. Use distinct, new paths. For a closer look at fills, add
`--account-interval-ms 1000`. The default is 60000 ms. This flag requires
`--account-out`. Choose a positive whole number of milliseconds that divides
a UTC day evenly.

Plot `net`, `position` and `mark_px` against `interval_start_ms`, the
inclusive start in exchange epoch milliseconds. Intervals begin at UTC
midnight. Each row gives the account after the last step before the next
boundary. Leave a gap for an interval with no usable quote or fill.

| CSV fields | How to read them |
| --- | --- |
| `marks`, `fills` | Counts of usable quotes and delivered fills in this interval |
| `bought_qty`, `sold_qty` | Nonnegative base units filled on each side in this interval |
| `mark_px` | Latest usable midpoint in quote units per base unit, empty until the first quote qualifies |
| `position`, `low_position`, `high_position` | Closing signed base units and the lowest and highest holdings after a step in this interval |
| `cash`, `fees` | Trading cash before fees and total fees since the start, in settlement currency |
| `net`, `low_net`, `high_net` | Closing profit after fees and the lowest and highest defined profit in this interval, in settlement currency |

An open position without a mark leaves `net` empty. The two profit extremes
are empty only if no step had a defined profit. Include the initial zero
when comparing the lowest `low_net` with `pnl.min_net`. The final row's
closing values match `pnl` for any interval.
[CSV format and file handling](usage.md#write-the-account-over-time)

### Compare fill models

The default `strict_trade_through` model fills a resting bid only on a sell
print below the bid, and a resting ask only on a buy print above the ask.
The trade's exchange time must be later than the order's effect time. A BBO
move or a touch by itself gives no fill. The simulator spends the print's
quantity once across eligible orders, best price then priority, at each
order's limit price. A smaller print leaves the rest open. Paper uses this
model. [Matching approximation, HL-6](venues/hyperliquid.md#hl-6)

Backtests also accept `--fill-model l2_queue`. After through-price fills,
remaining print volume at your price first consumes the estimated quantity
ahead. The remainder can fill your order. The estimate starts from displayed
depth. At-price prints already covered by that observation cannot consume it
again. Missing depth, an out-of-view price or a gap prevents at-price fills
until usable depth returns. A BBO alone supplies no queue estimate. Inferred
cancellations come from the back first. `--jump-share` controls the fraction
of additions that join ahead in the first 400 ms after placement or a queue
reset. A price change or size increase resets queue priority. Public depth
cannot tell you the actual position of an individual order.
[Queue approximation, RFC 0007 D13](rfc/0007-fill-models.md#d13-run-the-queue-model-on-the-receipt-order-timing-until-blocks-arrive) · [Priority, HL-7](venues/hyperliquid.md#hl-7) · [HL-8](venues/hyperliquid.md#hl-8)

Compare runs on the same recordings, instrument, dates and simulator
settings. Inspect fill volume, fees, peak inventory, worst marked loss,
gaps and pending work along with net PnL. The midpoint valuation excludes
the cost of unwinding open inventory, funding and the market's reaction
to your orders. [Paper model limits](rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)

## Read and check the session

Read `target/sample.jsonl` as JSON Lines in file order. The first row,
`start`, records `schema_version` 5 and the settings to reproduce the run.
`commit` and `dirty` identify the engine build. `module_sha256` identifies
the exact module bytes. `module_abi`, `wasm_profile`, `wasmtime_version`,
`runtime_target`, `build_fuel`, `event_fuel` and `memory_bytes` identify its
execution environment. A byte-identical copy at a different path works.

Follow the consecutive `seq` values on `action`, `report`, `gap`,
`timer_set` and `timer_fired` rows. Match orders by `cloid`. For example,
a place records its requested price and size. Its accepted report names
the simulated order ID. Subsequent filled reports record only the size of
each execution. Sum bought size minus sold size across fills and compare
with `end.pnl.position`. Compare registration deadlines with firing and
action times to audit timers. The `end` row records the inclusive stop,
input manifest and hashes, account and outstanding work. Paper also writes
operational `diagnostic` rows and seals a `checkpoint` at UTC midnight.
[Session fields and row examples](session-file.md)

```bash
"$engine/hl-backtest" run --check-session target/sample.jsonl --strategy-module "$module"
```

A sealed match prints `session matches (N rows)`. Keep the engine build,
module and recordings listed in the manifest. The checker verifies engine
and module identity, then raw hashes, canonical settings and replayed row
bytes through the boundary. It skips paper diagnostics. It takes settings
from the session. Supply only the session and module paths.

## Read fills and trading metrics

Use the same command on a backtest or paper session. Keep its recordings
beside it and choose a new directory for each analysis.

```bash
"$engine/hl-backtest" analyze --session target/sample.jsonl --out target/analysis
```

Start with `profit` in `metrics.json`. If the strategy earns a spread but
loses money, compare the inventory loss with fees. To assess execution,
compare spreads and markouts in `buy` and `sell` over the same horizons.
A positive spread on buys followed by negative short-horizon
returns suggests looking at bids that stayed up as prices fell. Check the
number of fills behind each return before comparing horizons.

Find those buys in `fills.csv` by `seq`. Compare the fill with `mid_before`
and the later midpoint columns. Then follow its `cloid` in the session to
see when the order took effect and whether a cancel was in flight. For the
account between fills, use the [account CSV](#plot-the-account-over-time).
The [field reference](analysis.md) gives the formulas, coverage limits
and checkpoint rules.

## Run on paper

From the copied project, edit `paper.toml`. Paper subscribes to a public feed
and sends order requests only to the local simulator. It writes its own raw
recordings and session. The offline config check reads the settings and the
optional rules file before you connect.

| Config setting | What to supply |
| --- | --- |
| Top-level `strategy_module` | The template points at the release Wasm file. A relative module path starts beside the TOML file. Both `check` and `paper` report the digest of the bytes read at startup. |
| Top-level `strategy_name`, `[strategy]` | The exact factory name and its string settings. The template sets `strategy_name = "touch_quote"` and gives `qty_base` the string value `"0.001"`. Quote all parameter values, including numbers. |
| `network`, `coin`, `out_dir` | Choose `"mainnet"` or `"testnet"`, the exact symbol, and an output directory. A relative output path starts in the working directory. Each run creates its own directory. |
| `queue_capacity`, `zstd_level` | Positive frame-buffer capacity and compression level (1–19), as integers. Dropped frames can produce a gap. |
| `rules_file` | The template sets `rules_file = "btc-rules.json"` at the top level. A relative path starts beside the TOML file. Select rules covering the instrument and dates you run. |
| `[source]` | One table with a path-safe `name`, WebSocket `url` and subscription messages. `subscribe_once` messages are sent once per connection. For each entry in `symbols`, the recorder replaces `{symbol}` in each `subscribe_each` message. Keep symbol, network, URL and subscriptions consistent. The template subscribes to BBO and trades. [Public feed, HL-41](venues/hyperliquid.md#hl-41) |
| `[sim]` | String values for `order_latency_ns` and `report_latency_ns` in **nanoseconds**, `maker_fee_bps` in basis points and `min_order_notional_usd` in settlement currency. |

```bash
"$engine/hl-live" check --config paper.toml
"$engine/hl-live" paper --config paper.toml
```

The offline check prints `paper config OK` and the SHA-256. Paper reads
and hashes the same artifact once at startup. Stop with Ctrl-C or SIGTERM.
A normal shutdown drains admitted work, seals the session and prints the
path. Use that path in place of the placeholder below. Keep the run
directory and its raw tree together.

```bash
"$engine/hl-backtest" run --check-session "paper-runs/<run-directory>/session.jsonl" --strategy-module "$module"
```

For a running or interrupted session, use `session.jsonl.part` instead.
The checker verifies through the latest published midnight checkpoint and
prints the cutoff and row count. Before the first checkpoint it reports
`nothing to check yet`. Paper writes its account to the session's end row.
To generate a separate backtest summary, pass the sealed recordings in
`end.manifest` to `hl-backtest run` with the same module, canonical settings,
rules and simulator parameters. Backtest flags express latency in whole
milliseconds. The session check retains paper's nanosecond precision.

## Diagnose a failure

| Exit status | What it means and where to look |
| --- | --- |
| 0 | Backtest completed, paper stopped and sealed normally, the config is valid, or the session matched through the reported boundary. |
| 1 | File IO, invalid paper configuration, accounting or replay failure. Read the named path, parameter or differing session field. For `start.commit` or `start.dirty` use the recorded engine build. For `start.module_sha256` use the original module bytes. For a manifest mismatch restore the recorded files. For a work-row difference inspect the first differing `seq`, field and preceding decisions. |
| 2 | Command syntax, missing or repeated flags, unknown strategy or a parameter rejected by the first factory build of a new backtest. Check name, spelling and value. Paper configuration errors exit 1. |
| 3 | `strategy failure`. Admission rejected the artifact, a build failed its canonical round trip, or execution hit a trap, panic, limit or invalid reply. Stderr gives the module name (or path), phase and cause. An event failure includes the callback kind and logical time. Reproduce with the same module and input, then isolate the event in a native host test. |

A failed callback contributes no actions or timers. A backtest strategy
failure produces no summary or session. A paper failure flushes the
successful prefix and retains the raw files and `session.jsonl.part`.
The last published checkpoint remains checkable. If a module is still
busy during operator shutdown, the watcher requests interruption after a
one-second drain and the engine keeps the partial session (exit 1).

A successful run can still have zero fills. Inspect BBO and trade counts,
rejections, and `pending_at_end` before changing the signal. A resting
order needs an eligible trade while it is effective. An `invalid_order`
rejection calls for checking price and size against rules at effect time.
For inexact midpoint, product or overflow errors, check the fixed-point
inputs and arithmetic. Built-in sessions use v1/v2. A historical v4 file
can be inspected in the session viewer or table exporter and requires its
original executable for replay.
