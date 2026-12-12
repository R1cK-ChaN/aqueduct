# Write and run a strategy

Copy the [strategy project](../templates/strategy/) to start with a working
two-sided quoter. To try it before changing the callback, follow
[Build and run a strategy module](#build-and-run-a-strategy-module). To inspect the result,
use the [summary reference](#read-the-backtest-summary).

## The callback

Implement `hl_strategy::Strategy` using `hl-strategy` and `hl-types`.
The template library also uses `hl-wasm-guest` to export its factory.
The driver owns IO, subscriptions, the input
sequence, the simulator, the ledger and the session file. Your strategy owns
its parameters and the state it needs between callbacks, such as the last
usable quote, signed inventory and outstanding timer IDs. Each run starts
with a fresh strategy.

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

For a Hyperliquid perpetual, a positive non-integer price has at most five
significant figures **and** at most `6 − szDecimals` decimal places.
Positive integer prices are always on the price grid. A
positive size can have at most `szDecimals` decimal places.
[HL-23](venues/hyperliquid.md#hl-23) · [HL-24](venues/hyperliquid.md#hl-24) · [HL-25](venues/hyperliquid.md#hl-25) · [HL-26](venues/hyperliquid.md#hl-26)

For mainnet BTC, `szDecimals = 5` gives a size increment of 0.00001 BTC
and a decimal-place limit of one for price. At 50,000, however,
`50000.1` has six significant figures. The adjacent valid prices are
`50000` and `50001`, so the price step there is **1**. Round a calculated
bid down and an ask up before submitting or comparing them with resting quotes.
[BTC metadata observation, HL-153](venues/hyperliquid.md#hl-153)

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

## Events and time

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

The reader filters trades older than the observed connection start and
suppresses trades after a disconnect until reconnect. If the recording
begins with an unknown connection start, it initially admits trades. One
frame may yield several callbacks in payload order. [Subscription history](venues/hyperliquid.md#hl-81)

`Timestamp` is signed nanoseconds since the Unix epoch. For a market update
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
timer, a depth update or a gap leaves the request pending. Apply proven
requests in effect-time order and then submission order **before** applying
the proving quote or matching its trade. The report is due at the later of
its exchange time plus `report_latency` and the proving input's local
receipt time. Reports for the same `cloid` cannot overtake each other.
Already determined reports and timers can arrive during silence. At the
inclusive stop, unproved requests and future deadlines remain outstanding.

For example, place at local 100 ms with 10 ms order latency and 5 ms report
latency. A BBO stamped 110 ms cannot prove the place. A trade stamped
111 ms and received at 130 ms can. The strategy sees the trade callback
at 130 ms, then the place report at 130 ms, even though its effect time was
110 ms. A timer due at 130 ms fires after both.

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

In a module run, every timer firing and order report spends one credit
from the same allowance. It starts full at 100,000 and refills at 10,000
credits per second of `ctx.now()`, up to 100,000. Market callbacks are free.
If the next timer or report arrives with less than one credit available,
the engine stops before delivering it and exits 3. A timer that schedules
itself or an order retried on every rejection can reach this limit.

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

`Px`, `Qty` and `Usd` store signed `i64` counts of 0.00000001 in their
respective units (price, base size and money in the instrument's
settlement currency). Parse decimal strings with `"0.1".parse::<Qty>()`.
Formatting returns the shortest exact decimal. Parsing rejects excess
nonzero fractional digits. Use fixed-point or integer arithmetic for every
decision that affects an action, including thresholds, rounding and sizing.
[Settlement units](venues/hyperliquid.md#hl-28)

Enable `overflow-checks = true` in the executable workspace's
`[profile.release]`, as the template does. Plain addition, subtraction and
negation then panic on overflow in debug and release. For an input-dependent
bound, use `as_e8()` and checked integer arithmetic, converting back with
`from_e8`, or compute the bound in `i128`. `px.notional(qty)` returns
`Option<Usd>` and truncates its product toward zero to eight decimal places.
`bid.midpoint(ask)` rounds down to that precision without overflowing.
Validate calculations in your own strategy, including timer deadlines.

Use the same ordered inputs and parameters to produce the same ordered
actions. Do no IO in the callback or factory. Obtain time only from the
event and context. Use a fixed, reproducible seed for any randomness and
stable iteration, such as a `Vec` or `BTreeMap`. `HashMap` iteration can
change request order, generated client IDs and which orders fill. An
offline session check detects a changed decision at the first differing
recorded field. A single matching replay only exercises the paths taken.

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

To test `quote_prices` above, put this test beside it. In the copied
project's `quoter/Cargo.toml`, add `hl-rules = { path = "../../aqueduct/crates/hl-rules" }`
under `[dev-dependencies]` for `RuleBook` and `RuleHistory`. With Git
dependencies, use the same Aqueduct revision as the strategy. From the
project root, run `cargo test -p quoter rounds_btc_targets_outward` and
commit the updated lockfile. Build one history per instrument with versions
in increasing start-time order.

```rust
#[test]
fn rounds_btc_targets_outward() {
    use hl_rules::{RuleBook, RuleHistory, RuleVersion};
    use hl_strategy::{Actions, Strategy, StrategyHost};
    use hl_types::{Event, TimerEvent, TimerId, Timestamp};

    struct Probe { instrument: InstrumentId, quotes: Option<(Px, Px)> }
    impl Strategy for Probe {
        fn on_event(&mut self, ctx: &Context<'_>, _: &Event, _: &mut Actions) {
            let target = "50000.1".parse().unwrap();
            self.quotes = quote_prices(ctx, self.instrument, target, target, "0.001".parse().unwrap());
        }
    }

    let instrument = InstrumentId::new(7); // Local test ID, also used by the callback.
    let at = Timestamp::from_nanos(100); // Synthetic test clock.
    let version = RuleVersion::new(at, 5, 0).unwrap();
    let mut book = RuleBook::new();
    book.insert(instrument, RuleHistory::new(vec![version]).unwrap()).unwrap();
    let strategy = Probe { instrument, quotes: None };
    let mut host = StrategyHost::with_rules(strategy, 1, book);
    host.on_event(&Event::Timer(TimerEvent { id: TimerId(1), ts_local: at }));
    assert_eq!(host.strategy().quotes, Some(("50000".parse().unwrap(), "50001".parse().unwrap())));
}
```

## Build a factory and link the drivers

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
usable BBO. This example teaches the interface and makes no profit claim.

The template also supplies a linked executable for trusted strategies, paper
and offline session verification. Its dispatcher forwards every argument
after the program name, **including the subcommand**.

```rust
use std::{env, process::ExitCode};
use hl_backtest::LinkedStrategy;
use quoter::TouchQuoteFactory;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let program = LinkedStrategy::external(TouchQuoteFactory);
    match args.first().and_then(|arg| arg.to_str()) {
        Some("run") => hl_backtest::run_cli(&args, program),
        Some("check" | "paper") => hl_live::paper_cli(&args, program),
        _ => {
            eprintln!("usage: quote-run <run|check|paper> ...");
            ExitCode::from(2)
        }
    }
}
```

## Build and run a strategy module

For isolated backtest and paper runs, the operator supplies a core
WebAssembly module to `hl-backtest` or `hl-live`. Each callback receives the current event and the current rule for the selected
instrument. The module has no imports and cannot open recordings, read host
files or environment variables, contact a network, read a host clock or
write to the process output. The engine owns matching, time, assigned order
IDs and accounting. It validates the entire reply before submitting any
order or registering a timer.

In your library's Cargo manifest, include `hl-wasm-guest` from the same
Aqueduct revision as `hl-strategy` and set `crate-type = ["cdylib", "rlib"]`
under `[lib]`. Export the factory expression once at library scope. The
template already contains this invocation.

```rust
hl_wasm_guest::export_strategy!(TouchQuoteFactory);
```

From a directory containing a pinned checkout named `aqueduct`, use a fresh
destination. Build the engine from the operator's checkout. Compile only
the quoter library for the module target.

```bash
cp -R aqueduct/templates/strategy my-strategy
(cd aqueduct && cargo build --locked --release -p hl-backtest)
cd my-strategy
rustup target add wasm32-unknown-unknown
cargo build --locked --release -p quoter --target wasm32-unknown-unknown
zstd -q ../aqueduct/crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec -o target/module-sample.hlrec.zst
../aqueduct/target/release/hl-backtest run \
  --strategy-module target/wasm32-unknown-unknown/release/quoter.wasm \
  --coin PONS --param.qty_base 500.00 \
  --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps 1.5 \
  --session-out target/module.jsonl target/module-sample.hlrec.zst
../aqueduct/target/release/hl-backtest run --check-session target/module.jsonl \
  --strategy-module target/wasm32-unknown-unknown/release/quoter.wasm
```

The engine prints one JSON summary with `strategy_name: "touch_quote"` and
the canonical `strategy` parameters. Relative module paths resolve from the
working directory. An explicit `--strategy NAME` must match the module.
Parameters use `--param.KEY VALUE`. The built-in aliases `--half-spread`
and `--qty` apply only to the linked fixed-spread quoter.
A module with `--session-out` also writes a v5 session. Keep the exact module bytes and recording. The checker verifies
the engine build, module SHA-256, runtime profile and budgets, then rebuilds
the strategy and replays the recording. See the [v5 fields](session-file.md#start).

The SDK exports `memory`, `aq_abi_version`, `aq_panic_slot`, `aq_name`,
`aq_reserve`, `aq_build` and `aq_event`. A first instance canonicalizes
the parameters. A fresh instance must return the exact same ordered pairs
when built from those spellings, then receives every callback. The engine
meters initialization and each event using fixed fuel budgets, with limits
on memory, stack, frame size and requests per event. [ABI and limits](rfc/0013-isolated-strategy-module.md#decisions)

In a new backtest a normal factory rejection or name mismatch exits 2.
A module file read error exits 1. An invalid module, trap, panic, exhausted budget or invalid
reply exits 3 and prints `strategy failure` on stderr. The diagnostic names
the phase and cause. An event failure also identifies the callback kind
and logical time. The failed run emits no summary. To inspect intermediate
values in your own strategy, use `cargo test --locked -p quoter -- --nocapture`
and print from a native test. Inside the module, `println!` has no output.
The panic hook records a bounded UTF-8 message for the engine to report.
Rebuild the module and replay the same input to check the fix.

## Run a recording backtest

On Linux use rustup, `zstd` and GNU coreutils (including `sha256sum` and `mv`).
Start in a parent directory with a pinned checkout or Git submodule named
`aqueduct` and a fresh destination for your strategy. Copy the complete
project, including `Cargo.lock` and `rust-toolchain.toml`.
This first run on the bundled PONS fixture is a wiring check with grid
validation disabled. Use the BTC example below for a run with rules.

```bash
cp -R aqueduct/templates/strategy my-strategy
cd my-strategy
cargo test --locked --workspace
cargo build --locked --release
zstd -q ../aqueduct/crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec -o target/sample.hlrec.zst
target/release/quote-run run --strategy touch_quote --param.qty_base 500.00 \
  --coin PONS --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps 1.5 \
  --session-out target/quote.jsonl target/sample.hlrec.zst
target/release/quote-run run --check-session target/quote.jsonl
```

The `quoter` crate depends on `hl-strategy`, `hl-types` and the module SDK.
The linked executable adds `hl-backtest` and `hl-live`. To use Git dependencies
without a submodule, replace each Aqueduct path dependency with a `git` and
`rev` pair pinned to the **same full commit**, for example
`hl-types = { git = "https://github.com/R1cK-ChaN/aqueduct.git", rev = "<full commit>" }`.
Keep the local `quoter` dependency. Regenerate and commit `Cargo.lock` when
changing dependency sources. Cargo reads `[profile.release] overflow-checks =
true` from the application's workspace root. Keep the executable and its raw
inputs for as long as you need to check the session.

When naming your copy, change the library package name in `quoter/Cargo.toml`,
its dependency name in the root `Cargo.toml`, and its import in `src/main.rs`.
If you rename the directory too, update `members`, `default-members` and the
dependency path. The root package name `quote-run` sets the executable name. Update
command paths accordingly. Set the factory's `NAME` and use that exact string
for `strategy_name` in `paper.toml` and `--strategy` in scripts and grids.
Run `cargo build` to refresh the lockfile after renaming packages.

Pass one or more `.hlrec.zst` paths in any order after the options. The reader
orders numbered files by sequence within each recorder process, then merges
chains by the next file's opening time, breaking ties by path. Use `--` before a path
that starts with a dash. `--strategy` defaults to the selected factory's name.
Pass each `--param.KEY VALUE` once. The key must be nonempty. The next argument
is the value even if it starts with `--`. Use `''` if the factory accepts an
empty string. Required run flags are `--coin`, `--order-latency-ms`,
`--report-latency-ms` (whole nonnegative milliseconds) and `--maker-fee-bps`
(decimal basis points, negative for a rebate). `--network` defaults to
`mainnet` and also accepts `testnet`. `--min-notional` defaults to `10` in
settlement currency. `--session-out` is optional and needs a fresh path. A
successful run prints a single JSON object to stdout. Timing diagnostics go
to stderr. A sealed session check prints `session matches (N rows)` and exits 0.
[Minimum order approximation, HL-27](venues/hyperliquid.md#hl-27)

The bundled minute of input exercises the program. For research use sealed
recordings from your own paper run or capture the public feed with
`hl-recorder`. For example, from an Aqueduct checkout use `cargo run --release
-p hl-recorder -- check crates/hl-recorder/example.toml` to inspect its
subscriptions offline. Select the source, symbols and channels you need in a
copy of that TOML, then replace `check` with `run` and give it your config path.
Stop with Ctrl-C and pass the sealed files for the selected Hyperliquid source
and coin to the backtest. A recording can only replay the channels it captured.
[Public WebSocket source, HL-41](venues/hyperliquid.md#hl-41)

**Load dated rules for every run you intend to evaluate or compare.**
Omitting `--rules-file` in backtest or `rules_file` in paper prints
`no grid check applied` on stderr. The run can succeed and fill orders
that the venue would refuse. The template includes this `btc-rules.json`.

```json
{
  "instruments": [{
    "network": "mainnet",
    "coin": "BTC",
    "versions": [{"effective_from": "1796985980184633825", "sz_decimals": 5, "asset_id": "0"}]
  }]
}
```

`effective_from` is an inclusive UTC Unix time in nanoseconds. This example
starts at the observation on 2026-12-11 at 10:46:20.184633825 UTC. The
public response supplies current metadata and contains no historical start
time. For earlier recordings, supply a dated observation covering that period.
When rules change, append a version with its verified start. Keep the network
and coin exact. Session checks reuse the versions embedded in the session.
[BTC observation, HL-153](venues/hyperliquid.md#hl-153)

For another main-dex perpetual, replace `BTC` at the end of this command
with its exact name. Read `szDecimals` from the matching row and use its
zero-based index in the original `universe` array as the asset ID. Write
`sz_decimals` as a JSON integer and `asset_id` as a decimal string. For a
builder-deployed perpetual, use the DEX's original index in the
`{"type":"perpDexs"}` response and the coin's `universe` index in
`{"type":"meta","dex":"<name>"}`. Its asset ID is
`100000 + perp_dex_index * 10000 + index_in_meta`.
[HL-26](venues/hyperliquid.md#hl-26) · [HL-53](venues/hyperliquid.md#hl-53) · [HL-54](venues/hyperliquid.md#hl-54)

```bash
curl -fsS 'https://api.hyperliquid.xyz/info' -H 'Content-Type: application/json' \
  --data '{"type":"meta"}' | python3 -I -c '
import json, sys
for i, asset in enumerate(json.load(sys.stdin)["universe"]):
    if asset["name"] == sys.argv[1]:
        print("sz_decimals", asset["szDecimals"], "asset_id", i)
        break
else:
    sys.exit("coin missing from main-dex universe")
' BTC
```

From the copied project, use a sealed mainnet BTC recording covered by the
rules file in place of `target/btc.hlrec.zst`. The flags below match the
template's paper strategy, size, rules, latencies, fee and minimum order value.

```bash
target/release/quote-run run --coin BTC --strategy touch_quote --param.qty_base 0.001 \
  --rules-file btc-rules.json --order-latency-ms 400 --report-latency-ms 250 \
  --maker-fee-bps 1.5 --min-notional 10 --session-out target/btc.jsonl target/btc.hlrec.zst
target/release/quote-run run --check-session target/btc.jsonl
```

## Read the backtest summary

Paths below start at the root of the JSON object. For `rules`, read each array
element. Counts and millisecond timestamps are JSON integers. Fixed-point
amounts are decimal strings. A base unit is one unit of the selected coin.
Prices are quote units per base unit. PnL and fees use settlement currency.
[Settlement, HL-28](venues/hyperliquid.md#hl-28) · [Fees, HL-29](venues/hyperliquid.md#hl-29)

| Run settings | Meaning and unit |
| --- | --- |
| `coin`, `network`, `files` | Selected symbol, network and number of input files. |
| `strategy_name`, `strategy` | External factory name and object of canonical string parameters. The factory defines the keys and units. |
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

## Compare runs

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

Compare two rules on the **same recordings, coin, simulator settings and
dates**. Change one parameter at a time. Inspect fill volume, fees, peak
inventory and worst marked loss along with net PnL. Then vary order/report
latency, fill model, fees and market periods to see which conclusions
survive. Inspect gaps, late prints, book coverage and pending work before
attributing a difference to the strategy. Net PnL marks open inventory at
the midpoint. It excludes the cost of closing that position and the market's
reaction to your orders.
Funding is excluded. Absolute profit is the modeled outcome on that historical path. It cannot
forecast a live return. A matching session establishes reproducibility.
[Paper model limits, RFC 0008 D8](rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)

For a BTC parameter grid, save this as `target/grid.json` in the copied
project. Set `recordings` to your sealed mainnet BTC files covered by the
rules. Paths are relative to the grid file. This example varies only the
maximum position, in BTC.

```json
{
  "binary": "release/quote-run",
  "recordings": ["btc.hlrec.zst"],
  "rules_file": "../btc-rules.json",
  "fixed": {
    "--coin": "BTC", "--strategy": "touch_quote", "--param.qty_base": "0.001",
    "--order-latency-ms": "400", "--report-latency-ms": "250", "--maker-fee-bps": "1.5"
  },
  "axes": [{"flag": "--param.position_limit_base", "values": ["0.001", "0.002"]}]
}
```

```bash
python3 -I -B ../aqueduct/research/grid_run.py target/grid.json --out target/grid-results --jobs 2 --keep-sessions
target/release/quote-run run --check-session target/grid-results/runs/1/session.jsonl
```

`target/grid-results/runs.jsonl` contains one result per combination in grid
order. Compare the nested summaries. With `--keep-sessions`, the numbered
run directories also contain the sessions for inspecting individual decisions.
The runner passes `rules_file` as `--rules-file` and adds `--session-out`
when you request sessions. It rejects those two flags and `--check-session`
in both `fixed` and `axes`. Check a saved session separately as shown above.
`--jobs N` runs up to N backtests concurrently. Repeat the grid command
with `--resume` to reuse completed runs with matching inputs, including runs
that exited with an error. Run `python3 -I ../aqueduct/research/grid_run.py --help`
for the complete CLI.

## Run on paper and check the session

From the copied project, edit `paper.toml`. Paper subscribes to a public feed
and sends order requests only to the local simulator. It writes its own raw
recordings and session. The offline config check reads the settings and the
optional rules file before you connect.

| Config setting | What to supply |
| --- | --- |
| Optional top-level `strategy_module` | Use an absolute module path or a path relative to the config file with the shipped `hl-live`. Both `check` and `paper` report the digest of the bytes read at startup. |
| Top-level `strategy_name`, `[strategy]` | The exact factory name and its string settings. The template sets `strategy_name = "touch_quote"` and `qty_base = "0.001"` in the table. Quote all parameter values, including numbers. |
| `network`, `coin`, `out_dir` | Choose `"mainnet"` or `"testnet"`, the exact symbol, and an output directory. A relative output path starts in the working directory. Each run creates its own directory. |
| `queue_capacity`, `zstd_level` | Positive frame-buffer capacity and compression level (1–19), as integers. Dropped frames can produce a gap. |
| `rules_file` | The template sets `rules_file = "btc-rules.json"` at the top level. A relative path starts beside the TOML file. Select rules covering the instrument and dates you run. |
| `[source]` | One table with a path-safe `name`, WebSocket `url` and subscription messages. `subscribe_once` messages are sent once per connection. For each entry in `symbols`, the recorder replaces `{symbol}` in each `subscribe_each` message. Keep symbol, network, URL and subscriptions consistent. The template subscribes to BBO and trades. [Public feed, HL-41](venues/hyperliquid.md#hl-41) |
| `[sim]` | String values for `order_latency_ns` and `report_latency_ns` in **nanoseconds**, `maker_fee_bps` in basis points and `min_order_notional_usd` in settlement currency. |

```bash
target/release/quote-run check --config paper.toml
target/release/quote-run paper --config paper.toml
```

The first command should print `paper config OK`. Stop paper with Ctrl-C or
SIGTERM. It drains admitted input and prints the sealed session path. Paper
produces no stdout summary. The final `end` row holds the account in `pnl`,
the local open-order count and outstanding work. Keep
the run directory and its raw tree together. Use the printed path in the
next command.

```bash
target/release/quote-run run --check-session "paper-runs/<run-directory>/session.jsonl"
```

For a running or interrupted session, use `session.jsonl.part` after the first
published UTC midnight checkpoint. The checker prints the latest checkpoint's
UTC cutoff and matching row count. A sealed session checks through its end.
Module sessions use version 5. With `strategy_module` set, run
`hl-live check --config paper.toml` and then `hl-live paper --config paper.toml`.
Supply `--strategy-module PATH` to the shipped `hl-backtest run --check-session`
for a sealed or checkpointed session. A strategy failure exits 3 and keeps
the successful prefix and raw files in the run directory. The last published
checkpoint is still checkable.

Linked external sessions use version 4 and include the SHA-256 of the entire Linux
executable. Save that file before rebuilding. Copying or renaming it preserves
its digest. The checker reads the strategy and simulator settings from the
session and takes only the path.

To get the full backtest summary, run the saved executable on the paper
session's own sealed recordings. Use the network, coin, canonical strategy
parameters, simulator settings and rules history from `start`. Backtest
latencies take whole milliseconds (1 ms = 1,000,000 ns). Paper latencies
with fractional milliseconds cannot be reproduced exactly with those flags.
Each `end.manifest` path is absolute or relative to the session directory.
For the template settings, set `run_dir` to that directory and run the
following command.

```bash
run_dir="paper-runs/<run-directory>"
target/release/quote-run run --network mainnet --coin BTC --strategy touch_quote \
  --param.qty_base 0.001 --param.position_limit_base 0.001 --rules-file btc-rules.json \
  --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps 1.5 --min-notional 10 \
  "$run_dir"/hl-main/*/*.hlrec.zst
```

## Audit fills and throttles

Read the session as JSON Lines in file order. For a throttle, compare the
`ts_local_ns` of successive `action` rows with the `timer_set` deadlines and
`timer_fired` rows. For an inventory limit, update position only on delivered
`filled` reports. This example prints signed base units after each fill and
checks the final position against a sealed session's account.

```bash
python3 -I - "$run_dir/session.jsonl" <<'PY'
import json
import sys
from decimal import Decimal

position = Decimal(0)
with open(sys.argv[1], encoding="utf-8") as session:
    for line in session:
        row = json.loads(line)
        if row["kind"] == "report" and row["variant"] == "filled":
            qty = Decimal(row["qty"])
            position += qty if row["side"] == "buy" else -qty
            print(row["ts_local_ns"], position)
assert row["kind"] == "end", "expected a sealed session"
assert position == Decimal(row["pnl"]["position"])
PY
```

Paper also writes `diagnostic` rows for UTC minutes with market callbacks.
They record callback counts, lag, duration and memory. They have no decision
`seq`, and the verifier skips them. The reference for auditing all row kinds,
timestamps and fields is [docs/session-file.md](session-file.md).

## Diagnose a run

| Symptom | What to check |
| --- | --- |
| Unknown strategy, empty key, duplicate key or missing value | Use the factory's exact name and pass each key once with a value. Check selection before investigating parameter parsing. Backtest argument and factory errors exit 2. |
| Factory or config validation fails | Inspect the named setting, decimal range and required keys. Use strings in the strategy and simulator TOML tables. Check the source and the selected rules history. The offline paper check exits 1 for invalid configuration. |
| No actions, no fills or orders still pending | Check channel counts, presence of two-sided BBOs, simulator latency and later qualifying inputs. Compare action, rejection and pending counts before changing the signal. Under the strict model, even many trades at your quote may yield zero fills. |
| `invalid_order`, inexact midpoint/product or overflow | Check the fixed-point calculation and grid at effect time. Accounting needs exact representability for the midpoint and fill value. Backtest input, accounting or replay errors exit 1. |
| `binary_sha256` unavailable | Use Linux with readable `/proc/self/exe` and GNU `sha256sum` available for backtest and replay. |
| `start.commit`, `start.dirty` or `start.binary_sha256` mismatch | Run the checker with the saved executable. It compares the Aqueduct build identity and executable digest before invoking the factory. A byte-changing rebuild fails even with the same name and settings. |
| Wrong schema version | Use the external writer's binary for v4. Use the shipped checker with the matching module for v5, or with the built-in strategy for v1/v2. |
| Manifest hash or replay mismatch | Restore original recordings at the manifest paths. Check parameter order and spelling for a start-row difference. For a later difference, inspect the first reported row and field, then the inputs and decision immediately before it. A failed session check exits 1. |

Before calling a strategy finished, check these outcomes.

- The factory rejects bad inputs and its returned parameters rebuild the same initial state.
- Rules are loaded for the run's coin and dates. Confirm the backtest summary contains the expected `rules` and `reports.rejections_by_reason.invalid_order` is zero.
- Host tests cover each decision, including a missing side, gap, pending request and partial fill. Test capacity on both sides with confirmations delayed.
- The copied binary reproduces a saved backtest. Check settings, fills, net, exposure and pending work across a controlled comparison.
- The paper configuration validates offline. Verify the paper session with its saved writer and recordings.
