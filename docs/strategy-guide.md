# Write and run a strategy

Copy the [strategy project](../templates/strategy/) to start with a working
two-sided quoter. To try it before changing the callback, follow
[Run a recording backtest](#run-a-recording-backtest). To inspect the result,
use the [summary reference](#read-the-backtest-summary).

## The callback

Implement `hl_strategy::Strategy` in a library that depends only on
`hl-strategy` and `hl-types`. The driver owns IO, subscriptions, the input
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

The host calls `on_event` once per event. It first applies any order report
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

A `RuleVersion` lets you call `check_price(px)` and `check_size(qty)`, or
round a bid with `price_at_or_below(px)` and an ask with
`price_at_or_above(px)`. The rounding calls return `Result<Option<Px>, RuleError>`.
Submit a rounded price only for `Ok(Some(px))`. Validate the quantity
separately. The simulator checks the version at the order's effect time,
which can differ from the callback's version. Missing coverage in a loaded
history at effect time stops the run. [Price and size rules](venues/hyperliquid.md#hl-23)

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
| `order_actions` (`order_actions()`) | Inspect this callback's ordered `&[OrderAction]`, for example in a test. |
| `timer_requests` (`timer_requests()`) | Inspect this callback's ordered `&[TimerRequest]`, each with requested `at` and `id`. |
| `is_empty` (`is_empty()`) | True if this callback requested neither orders nor timers. |

| `OrderSpec` field | Value to supply |
| --- | --- |
| `instrument` | The `InstrumentId` supplied to the factory for this network and coin. |
| `side` | `Side::Buy` for a bid, `Side::Sell` for an ask. |
| `px` | Positive limit price in quote units per base unit. Check the price grid when rules are present. |
| `qty` | Positive base size. Check size precision, representable notional and the configured minimum. |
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
| `PendingModify` | Modification is in flight. The table shows the prior price and remaining size until confirmation. Track requested terms yourself if your risk calculation needs them. |
| `PendingCancel` | Cancellation is in flight. The remaining size can still fill. Wait for the reports. |

A strategy can serialize requests per order by skipping further changes
while `order.state.is_pending()`. Full fills, canceled orders and rejected
placements disappear before their report callback. The host can process
a partial fill before a place acknowledgement, retaining `PendingNew` until
acceptance. A later acknowledgement after a full fill does not resurrect
the order. There is no terminal state to poll.

`Context` provides no position, cash, midpoint or book. Start inventory at
`Qty::ZERO` and book every own fill, adding buys and subtracting sells.
Reserve capacity on each side independently. With limit 5, position +3
and a pending bid for 2, no further buy fits even if that bid's cancel is
already in flight. Reserving only reported inventory lets both bids fill
and breach the limit. Also count requests made earlier in the **same**
callback. A modify can install its requested remaining size after an old
partial fill. One simple way to bound this exposure is to cancel, wait for
the terminal report and recompute size before placing a replacement.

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
the same initial state and exactly the same ordered pairs. Test the round trip
and invalid inputs. Replaying a saved session uses the recorded pairs.

For example, `touch_quote` requires `qty_base` and defaults `position_limit_base`
to that quantity. Passing only `qty_base=500.00` records
`{"position_limit_base":"500","qty_base":"500"}`. The callback quotes at the
best bid and ask with one order per side. Its timer enables quoting after a
usable BBO. This example teaches the interface and makes no profit claim.

Use one executable for backtest, paper and offline verification. Forward every
argument after the program name, **including the subcommand**. This is the
template's entire dispatch.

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

## Run a recording backtest

On Linux use rustup, `zstd` and GNU coreutils (including `sha256sum` and `mv`).
Start in a parent directory with a pinned checkout or Git submodule named
`aqueduct` and a fresh destination for your strategy. Copy the complete
project, including `Cargo.lock` and `rust-toolchain.toml`.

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

The pure `quoter` crate depends only on `hl-strategy` and `hl-types`. The
executable adds `hl-backtest` and `hl-live`. To use Git dependencies without a
submodule, replace each of the four Aqueduct path dependencies with a `git` and
`rev` pair pinned to the **same full commit**, for example
`hl-types = { git = "https://github.com/R1cK-ChaN/aqueduct.git", rev = "<full commit>" }`.
Keep the local `quoter` dependency. Regenerate and commit `Cargo.lock` when
changing dependency sources. Cargo reads `[profile.release] overflow-checks =
true` from the application's workspace root. Keep the executable and its raw
inputs for as long as you need to check the session.

Pass one or more `.hlrec.zst` paths after the options. Use `--` before a path
that starts with a dash. `--strategy` defaults to the linked factory's name.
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

Supply `--rules-file PATH` if you have dated instrument rules. For example,
`{"instruments":[{"network":"testnet","coin":"SYNTH","versions":[{"effective_from":"100","sz_decimals":2,"asset_id":"17"}]}]}`
describes one synthetic market. Use the run's exact network and coin. List
versions in increasing order with the first effective at or before the earliest
placement or modification. See the
units below. Without a file the simulator skips dated grid checks. With a file,
the simulator validates the order at its effect time, which can differ from
the rules available when you chose the price. Session checking uses embedded
versions. [Rule inputs, HL-23](venues/hyperliquid.md#hl-23) · [HL-26](venues/hyperliquid.md#hl-26) · [HL-53](venues/hyperliquid.md#hl-53) · [HL-54](venues/hyperliquid.md#hl-54)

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
attributing a difference to the strategy. For example, buying two units at 100, paying 0.03 in fees and ending with
a midpoint of 101 gives gross profit of 2 and net of 1.97. The whole gain
before fees comes from marking the open inventory. Neither the cost of closing that
position nor any reaction of other traders to your quotes is simulated.
Funding is excluded. Absolute profit is the modeled outcome on that historical path. It cannot
forecast a live return. A matching session establishes reproducibility.
[Paper model limits, RFC 0008 D8](rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)

For a parameter grid, save this as `target/grid.json` in the copied project.
Paths in it are relative to the grid file. The executable is the same one
used above. Keep the fixed settings and input constant while varying the
maximum position in base units.

```json
{
  "binary": "release/quote-run",
  "recordings": ["sample.hlrec.zst"],
  "fixed": {
    "--coin": "PONS", "--strategy": "touch_quote", "--param.qty_base": "500",
    "--order-latency-ms": "400", "--report-latency-ms": "250", "--maker-fee-bps": "1.5"
  },
  "axes": [{"flag": "--param.position_limit_base", "values": ["500", "1000"]}]
}
```

```bash
python3 -I -B ../aqueduct/research/grid_run.py target/grid.json --out target/grid-results --keep-sessions
target/release/quote-run run --check-session target/grid-results/runs/1/session.jsonl
```

`target/grid-results/runs.jsonl` contains one result per combination in grid
order. Compare the nested summaries. With `--keep-sessions`, the numbered
run directories also contain the sessions for inspecting individual decisions.

## Run on paper and check the session

From the copied project, edit `paper.toml`. Paper subscribes to a public feed
and sends order requests only to the local simulator. It writes its own raw
recordings and session. The offline config check reads the settings and the
optional rules file before you connect.

| Config setting | What to supply |
| --- | --- |
| Top-level `strategy_name`, `[strategy]` | The exact factory name and its string settings. The template sets `strategy_name = "touch_quote"` and `qty_base = "0.001"` in the table. Quote all parameter values, including numbers. |
| `network`, `coin`, `out_dir` | Choose `"mainnet"` or `"testnet"`, the exact symbol, and an output directory. A relative output path starts in the working directory. Each run creates its own directory. |
| `queue_capacity`, `zstd_level` | Positive frame-buffer capacity and compression level (1–19), as integers. Dropped frames can produce a gap. |
| `rules_file` | Optional top-level string. A relative path starts beside the TOML file. Use the dated rules format above. |
| `[source]` | One table with a path-safe `name`, WebSocket `url` and subscription messages. `subscribe_once` messages are sent once per connection. For each entry in `symbols`, the recorder replaces `{symbol}` in each `subscribe_each` message. Keep symbol, network, URL and subscriptions consistent. The template subscribes to BBO and trades. [Public feed, HL-41](venues/hyperliquid.md#hl-41) |
| `[sim]` | String values for `order_latency_ns` and `report_latency_ns` in **nanoseconds**, `maker_fee_bps` in basis points and `min_order_notional_usd` in settlement currency. |

```bash
target/release/quote-run check --config paper.toml
target/release/quote-run paper --config paper.toml
```

The first command should print `paper config OK`. Stop paper with Ctrl-C or
SIGTERM. It drains admitted input and prints the sealed session path. Keep
the run directory and its raw tree together. Use the printed path in the
next command.

```bash
target/release/quote-run run --check-session "paper-runs/<run-directory>/session.jsonl"
```

For a running or interrupted session, use `session.jsonl.part` after the first
published UTC midnight checkpoint. The checker prints the latest checkpoint's
UTC cutoff and matching row count. A sealed session checks through its end.
External sessions use version 4 and include the SHA-256 of the entire Linux
executable. Save that file before rebuilding. Copying or renaming it preserves
its digest. The checker reads the strategy and simulator settings from the
session and takes only the path.

## Diagnose a run

| Symptom | What to check |
| --- | --- |
| Unknown strategy, empty key, duplicate key or missing value | Use the factory's exact name and pass each key once with a value. Check selection before investigating parameter parsing. Backtest argument and factory errors exit 2. |
| Factory or config validation fails | Inspect the named setting, decimal range and required keys. Use strings in the strategy and simulator TOML tables. Check the source and the selected rules history. The offline paper check exits 1 for invalid configuration. |
| No actions, no fills or orders still pending | Check channel counts, presence of two-sided BBOs, simulator latency and later qualifying inputs. Compare action, rejection and pending counts before changing the signal. Under the strict model, even many trades at your quote may yield zero fills. |
| `invalid_order`, inexact midpoint/product or overflow | Check the fixed-point calculation and grid at effect time. Accounting needs exact representability for the midpoint and fill value. Backtest input, accounting or replay errors exit 1. |
| `binary_sha256` unavailable | Use Linux with readable `/proc/self/exe` and GNU `sha256sum` available for backtest and replay. |
| `start.commit`, `start.dirty` or `start.binary_sha256` mismatch | Run the checker with the saved executable. It compares the Aqueduct build identity and executable digest before invoking the factory. A byte-changing rebuild fails even with the same name and settings. |
| Wrong schema version | Use the external writer's binary for v4. A built-in v1/v2 session needs a matching built-in checker. |
| Manifest hash or replay mismatch | Restore original recordings at the manifest paths. Check parameter order and spelling for a start-row difference. For a later difference, inspect the first reported row and field, then the inputs and decision immediately before it. A failed session check exits 1. |

Before calling a strategy finished, check these outcomes.

- The factory rejects bad inputs and its returned parameters rebuild the same initial state.
- Host tests cover each decision, including a missing side, gap, pending request and partial fill. Test capacity on both sides with confirmations delayed.
- The copied binary reproduces a saved backtest. Check settings, fills, net, exposure and pending work across a controlled comparison.
- The paper configuration validates offline. Verify the paper session with its saved writer and recordings.
