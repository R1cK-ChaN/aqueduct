//! A simulated venue behind the [`OrderGateway`] interface.
//!
//! The simulator uses the receipt-order timing rule in RFC 0008 D2, with
//! post-only orders and constant latencies. By default it fills only on
//! strict trade-throughs. [`SimGateway::with_queue`] adds the L2 queue model
//! described below. Taker orders, request limits and funding remain outside
//! both models. RFC 0008 D1 bases its timing assumption on public-feed
//! observations (HL-124, HL-125, HL-128 and HL-130 in `docs/venues/hyperliquid.md`).
//!
//! # Rules in this version
//!
//! - Only [`TimeInForce::Alo`] orders without `reduce_only` are supported.
//!   Other order types are rejected as [`RejectReason::Unsupported`].
//! - An order must have a positive price and size and be worth at least
//!   [`SimConfig::min_order_notional`] (HL-27 in `docs/venues/hyperliquid.md`).
//! - An action has modeled effect time `A = submitted_at + order_latency`.
//!   The first received BBO or trade with `ts_exch > A` proves it. Before
//!   applying that event, apply all proved actions in effect-time order,
//!   then submission and batch order. Stamp their outcomes with `A`.
//! - When a rule book is supplied, placements and modifications require
//!   coverage at `A` before any ordinary rejection. After the notional
//!   check, an off-grid price or over-precise size gives
//!   [`RejectReason::InvalidOrder`] (HL-23, HL-24, HL-25 and HL-26 in
//!   `docs/venues/hyperliquid.md`). Missing coverage stops the run.
//!   Cancels need no lookup.
//! - Only BBOs update the best prices for post-only validation. For each
//!   instrument the newest exchange time wins, with receipt order breaking
//!   ties. A BBO with `ts_exch > A` proves the action before updating the
//!   quote, so the BBO used has `ts_exch <= A`. A crossing order is rejected
//!   as [`RejectReason::WouldCross`] (HL-15 in `docs/venues/hyperliquid.md`).
//!   A missing opposite quote passes this check. With snapshots but no BBO
//!   for an instrument, every otherwise valid post-only order there passes.
//! - A trade with exchange time `E` can fill a resting version only when
//!   its placement or last successful modify has `A < E`. An opposite-side
//!   trade must print strictly through its price. Spend the trade size once,
//!   best price then oldest order first, at our resting prices. This keeps
//!   the existing matching approximation and stamps fills with `E`
//!   (HL-6 in `docs/venues/hyperliquid.md`).
//! - Successful cancels and modifies save each superseded version's remaining
//!   quantity over `A < E <= S`, where `S` is the superseding effect time.
//!   Later prints spend a separate copy of their size across eligible saved
//!   versions in the same matching order. [`LatePrintMisses`] counts those
//!   allocations without producing a fill or report. Saved quantities remain
//!   until consumed, including across gaps and file boundaries.
//! - A report determined by input received at `R` is due at
//!   `max(ts_exch + report_latency, R, previous_delivery_for_same_cloid)`.
//!   Reports are delivered by due time, then creation order.
//! - L2 snapshots and diffs supply no action evidence. They maintain each
//!   instrument's visible book with [`L2Book`], in receipt order. A diff at
//!   or before its snapshot's exchange time is skipped (HL-75 in
//!   `docs/venues/hyperliquid.md`). A diff before any snapshot, or after an
//!   inconsistent input or a feed gap, finds the book out of sync and waits
//!   for the next snapshot, as RFC 0006 D7 requires. The optional L2 queue
//!   model reads this depth (RFC 0007 D2). [`SimGateway::book_counts`] counts
//!   each outcome.
//!
//! # The L2 queue model
//!
//! RFC 0007 D2, D3, D5 and D7 with `back` placement, mapped onto this timing
//! by RFC 0007 D13 (`docs/rfc/0007-fill-models.md`):
//!
//! - A placement or a price change or size increase takes the displayed
//!   size at its price as the external quantity ahead, from the book as last
//!   observed. An empty price inside the visible range starts at zero. A
//!   price the book does not cover has no estimate until an observation
//!   does. A same-price reduction keeps its place and age.
//! - Each applied snapshot or diff is an observation that waits for the
//!   trades of its block: it is reconciled when an input of the instrument
//!   with a later exchange time arrives or the book loses sync (HL-123). Net
//!   additions join ahead of an order younger than [`JUMP_WINDOW`] by the
//!   jump share, and all of them when they precede its effect time.
//!   Cancellations shrink the quantity ahead only through the cap at the
//!   displayed size.
//! - A trade first fills the orders it passes strictly through, best price
//!   then priority. Its unspent size reaches the queue at its own price: the
//!   quantity ahead first, then our orders there in priority order. With
//!   dated rules, each at-price fill rounds down to whole lots. A print at
//!   or before an order's baseline observation, or one that reaches an order
//!   without an estimate, changes nothing. [`QueueCounts`] counts both.
//! - After a feed gap, a rejected depth update or a period out of view, the
//!   next usable observation caps the estimate without inferring changes.
//!
//! # Driving the simulator
//!
//! Feed [`SimGateway::on_market_event`] in receipt order, with nondecreasing
//! `ts_local`. Every input must have `ts_exch <= ts_local`. When reading a
//! recording, `hl-run` raises `ts_local` to at least `ts_exch` for each event.
//! Qualifying evidence applies to every pending instrument.
//! Exchange times may go backwards. Process all inputs at a local timestamp
//! before polling reports at that timestamp, then call the strategy's timers
//! as specified by RFC 0008 D3. A zero-delay action produced by a market
//! callback needs a later qualifying input to prove it.
//!
//! [`SimGateway::next_wakeup`] advertises only determined reports.
//! [`OrderGateway::poll_events`] releases due reports without proving actions,
//! so pending actions can remain indefinitely during silence. The driver
//! stops at its inclusive cutoff and reads the remaining work through
//! [`SimGateway::pending_actions`] and [`SimGateway::undelivered_reports`].

mod error;
mod queue;

pub use error::SimError;
pub use queue::{
    CancelPlacement, JUMP_WINDOW, JumpShare, QUEUE_MODEL_NAME, QueueCounts, QueueSettings,
};
use queue::{QueuePosition, SkippedPrint};

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use hl_book::{BookError, DiffOutcome, L2Book};
use hl_gateway::OrderGateway;
use hl_rules::{RuleBook, RuleVersion};
use hl_types::{
    CancelReason, ClientOrderId, FeeRate, Fill, InstrumentId, Liquidity, MarketEvent,
    MarketEventKind, OrderAction, OrderEvent, OrderEventKind, OrderId, OrderSpec, Px, Qty,
    RejectReason, Side, TimeInForce, Timestamp, Trade, TradeId, Usd,
};

/// Settings for [`SimGateway`]. Latencies and fees are chosen by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimConfig {
    /// Modeled delay from submission to effect time. Later data must prove it.
    pub order_latency: Duration,
    /// Minimum delay from an effect to its report, also floored by receipt time.
    pub report_latency: Duration,
    /// Fee charged on the notional of every maker fill.
    pub maker_fee: FeeRate,
    /// Smallest accepted order value (HL-27 in `docs/venues/hyperliquid.md`).
    pub min_order_notional: Usd,
}

/// Session identifier for the receipt-ordered, strict trade-through model.
pub const MODEL_NAME: &str = "strict_trade_through";

impl SimConfig {
    /// Exact session parameters in output order, including the fee in basis points.
    pub fn parameters(&self) -> Vec<(String, String)> {
        // One raw fee-rate unit is 0.0001 bps.
        let raw = self.maker_fee.as_e8();
        let sign = if raw < 0 { "-" } else { "" };
        let magnitude = raw.unsigned_abs();
        let bps = format!("{sign}{}.{:04}", magnitude / 10_000, magnitude % 10_000);
        vec![
            (
                "order_latency_ns".into(),
                self.order_latency.as_nanos().to_string(),
            ),
            (
                "report_latency_ns".into(),
                self.report_latency.as_nanos().to_string(),
            ),
            (
                "maker_fee_bps".into(),
                bps.trim_end_matches('0').trim_end_matches('.').to_owned(),
            ),
            (
                "min_order_notional_usd".into(),
                self.min_order_notional.to_string(),
            ),
        ]
    }

    /// Rebuilds this model's configuration, rejecting incomplete or unrepresentable settings.
    pub fn from_parameters(pairs: &[(String, String)]) -> Result<Self, String> {
        if pairs.len() != 4 {
            return Err("expected exactly order_latency_ns, report_latency_ns, maker_fee_bps and min_order_notional_usd".into());
        }
        let value = |key: &str| {
            pairs
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.as_str())
                .ok_or_else(|| format!("missing {key}"))
        };
        let latency = |key: &str| -> Result<Duration, String> {
            let text = value(key)?;
            if !text.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("{key}: expected unsigned nanoseconds"));
            }
            text.parse::<u64>()
                .map(Duration::from_nanos)
                .map_err(|e| format!("{key}: {e}"))
        };
        let order_latency = latency("order_latency_ns")?;
        let report_latency = latency("report_latency_ns")?;
        if (order_latency + report_latency).as_nanos() > i64::MAX as u128 {
            return Err("latencies exceed the timestamp range".into());
        }
        let min_order_notional = value("min_order_notional_usd")?
            .parse::<Usd>()
            .map_err(|e| format!("min_order_notional_usd: {e}"))?;
        if min_order_notional.is_negative() {
            return Err("min_order_notional_usd must be nonnegative".into());
        }

        // Shift the decimal point four places before parsing in FeeRate's native units.
        let bps = value("maker_fee_bps")?;
        let (sign, unsigned) = bps.strip_prefix('-').map_or(("", bps), |n| ("-", n));
        let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
        if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) || unsigned.ends_with('.')
        {
            return Err("maker_fee_bps: expected a decimal number of basis points".into());
        }
        let padded = format!("{whole:0>5}");
        let (units, shifted) = padded.split_at(padded.len() - 4);
        let maker_fee = format!("{sign}{units}.{shifted}{fraction}")
            .parse::<FeeRate>()
            .map_err(|e| format!("maker_fee_bps: {e}"))?;
        Ok(Self {
            order_latency,
            report_latency,
            maker_fee,
            min_order_notional,
        })
    }
}

/// Rebuilds the timing, fee and queue settings a session recorded under
/// `model`: [`MODEL_NAME`] with [`SimConfig::parameters`], or
/// [`QUEUE_MODEL_NAME`] with those followed by [`QueueSettings::parameters`].
pub fn config_from_session(
    model: &str,
    pairs: &[(String, String)],
) -> Result<(SimConfig, Option<QueueSettings>), String> {
    match model {
        MODEL_NAME => Ok((SimConfig::from_parameters(pairs)?, None)),
        QUEUE_MODEL_NAME => {
            let Some((base, queue)) = pairs.split_at_checked(4) else {
                return Err("expected the four timing and fee parameters first".into());
            };
            Ok((
                SimConfig::from_parameters(base)?,
                Some(QueueSettings::from_parameters(queue)?),
            ))
        }
        other => Err(format!("unknown sim.model {other:?}")),
    }
}

/// Counterfactual allocations to superseded versions under RFC 0008 D2.
/// These quantities produce no fill, report or ledger entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LatePrintMisses {
    /// Number of trade inputs with a positive missed allocation.
    pub trades: usize,
    /// Total missed quantity in the selected coin's fixed-point units.
    pub qty: Qty,
}

/// Outcomes of the visible-book inputs, summed over all instruments.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BookCounts {
    /// Snapshots that replaced a book and brought it into sync.
    pub snapshots: u64,
    /// Snapshots refused as inconsistent, which left the book out of sync.
    pub snapshots_rejected: u64,
    /// Diffs applied to a book in sync.
    pub diffs_applied: u64,
    /// Diffs at or before the exchange time of the book's snapshot (HL-75).
    pub diffs_stale: u64,
    /// Diffs received while the book was out of sync.
    pub diffs_unsynced: u64,
    /// Diffs refused as inconsistent with the book, which then fell out of sync.
    pub diffs_rejected: u64,
    /// Feed gaps that took a book in sync out of sync.
    pub gap_desyncs: u64,
}

#[derive(Debug, Clone, Copy)]
struct RestingOrder {
    cloid: ClientOrderId,
    oid: OrderId,
    /// Time priority among our orders at one price. It follows acceptance
    /// order and changes only on a queue-model reset (RFC 0007 D7).
    priority: u64,
    instrument: InstrumentId,
    side: Side,
    px: Px,
    open_qty: Qty,
    sz_decimals: Option<u8>,
    /// Placement or last successful modify's modeled effect time.
    effective_at: Timestamp,
    /// Place in the queue at `px`. Unused by the strict trade-through model.
    queue: QueuePosition,
}

impl RestingOrder {
    fn crossed_by(self, instrument: InstrumentId, trade: &Trade) -> bool {
        self.instrument == instrument
            && match self.side {
                Side::Buy => trade.aggressor == Side::Sell && trade.px < self.px,
                Side::Sell => trade.aggressor == Side::Buy && trade.px > self.px,
            }
    }

    fn matching_priority(self) -> (Px, u64) {
        let price = match self.side {
            Side::Buy => -self.px,
            Side::Sell => self.px,
        };
        (price, self.priority)
    }

    /// True for an order a print at its own price with this aggressor can reach.
    fn at_price_of(self, instrument: InstrumentId, trade: &Trade) -> bool {
        self.instrument == instrument && trade.px == self.px && trade.aggressor != self.side
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct BestPrices {
    bid: Option<Px>,
    ask: Option<Px>,
    ts_exch: Timestamp,
}

/// The simulated venue, driven by received evidence instead of wall time.
#[derive(Debug)]
pub struct SimGateway {
    config: SimConfig,
    rules: Option<RuleBook>,
    /// The L2 queue model's settings, or `None` for strict trade-through.
    queue: Option<QueueSettings>,
    queue_counts: QueueCounts,
    /// Exchange time of the last snapshot or applied diff per instrument.
    book_times: BTreeMap<InstrumentId, Timestamp>,
    /// Unproved actions, keyed by effect time and submission/batch sequence.
    inbound: BTreeMap<(Timestamp, u64), OrderAction>,
    /// Undelivered reports, keyed by delivery time and creation sequence.
    outbound: BTreeMap<(Timestamp, u64), OrderEvent>,
    last_report_delivery: BTreeMap<ClientOrderId, Timestamp>,
    /// Resting orders retain their original acceptance priority after modify.
    resting: Vec<RestingOrder>,
    /// Index by superseding time so a trade examines only intervals with S >= E.
    superseded: BTreeMap<(Timestamp, OrderId), RestingOrder>,
    late_print_misses: LatePrintMisses,
    seen_cloids: BTreeSet<ClientOrderId>,
    best: BTreeMap<InstrumentId, BestPrices>,
    books: BTreeMap<InstrumentId, L2Book>,
    book_counts: BookCounts,
    next_action_sequence: u64,
    next_report_sequence: u64,
    next_oid: u64,
    next_priority: u64,
    next_tid: u64,
}

impl SimGateway {
    /// Creates a venue with no orders, market data or dated rules.
    pub fn new(config: SimConfig) -> Self {
        Self {
            config,
            rules: None,
            queue: None,
            queue_counts: QueueCounts::default(),
            book_times: BTreeMap::new(),
            inbound: BTreeMap::new(),
            outbound: BTreeMap::new(),
            last_report_delivery: BTreeMap::new(),
            resting: Vec::new(),
            superseded: BTreeMap::new(),
            late_print_misses: LatePrintMisses::default(),
            seen_cloids: BTreeSet::new(),
            best: BTreeMap::new(),
            books: BTreeMap::new(),
            book_counts: BookCounts::default(),
            next_action_sequence: 0,
            next_report_sequence: 0,
            next_oid: 1,
            next_priority: 1,
            next_tid: 1,
        }
    }

    /// Creates an empty venue that checks placements and modifications against `rules`.
    pub fn with_rules(config: SimConfig, rules: RuleBook) -> Self {
        Self {
            rules: Some(rules),
            ..Self::new(config)
        }
    }

    /// Fills at-price prints through the L2 queue model instead of requiring
    /// a strict trade-through alone. Call before the first input.
    pub fn with_queue(self, settings: QueueSettings) -> Self {
        Self {
            queue: Some(settings),
            ..self
        }
    }

    /// The session's `sim.model` for this venue's fill model.
    pub fn model_name(&self) -> &'static str {
        if self.queue.is_some() {
            QUEUE_MODEL_NAME
        } else {
            MODEL_NAME
        }
    }

    /// The session's simulator parameters: the timing and fee settings, then
    /// any queue settings.
    pub fn parameters(&self) -> Vec<(String, String)> {
        let mut pairs = self.config.parameters();
        if let Some(settings) = &self.queue {
            pairs.extend(settings.parameters());
        }
        pairs
    }

    /// The queue model's settings, or `None` under strict trade-through.
    pub fn queue_settings(&self) -> Option<QueueSettings> {
        self.queue
    }

    /// Returns the cumulative outcomes of the queue model.
    pub fn queue_counts(&self) -> QueueCounts {
        self.queue_counts
    }

    /// Processes one input in receipt order. A BBO or trade first proves
    /// pending actions with strictly earlier effect times, then is applied.
    /// `ts_local` must never decrease. `ts_exch` may decrease.
    ///
    /// On a rule lookup error, earlier actions and their reports are retained.
    /// The failing action has been removed without a report. The remaining
    /// actions stay queued and the proving market event has not been applied.
    pub fn on_market_event(&mut self, event: &MarketEvent) -> Result<(), SimError> {
        if self.queue.is_some() {
            self.finalize_observations(event);
        }
        if matches!(
            &event.kind,
            MarketEventKind::Bbo(_) | MarketEventKind::Trade(_)
        ) {
            self.prove_actions(event.ts_exch, event.ts_local)?;
        }
        match &event.kind {
            MarketEventKind::L2Snapshot(snapshot) => {
                let book = self.books.entry(event.instrument).or_default();
                match book.apply_snapshot(snapshot, event.ts_exch) {
                    Ok(()) => {
                        self.book_counts.snapshots += 1;
                        self.observe_depth(event.instrument, event.ts_exch);
                    }
                    Err(_) => {
                        self.book_counts.snapshots_rejected += 1;
                        self.invalidate_depth(event);
                    }
                }
            }
            MarketEventKind::L2Diff(diff) => {
                let book = self.books.entry(event.instrument).or_default();
                let counts = &mut self.book_counts;
                match book.apply_diff(diff, event.ts_exch) {
                    Ok(DiffOutcome::Applied) => {
                        counts.diffs_applied += 1;
                        self.observe_depth(event.instrument, event.ts_exch);
                    }
                    Ok(DiffOutcome::SkippedStale) => counts.diffs_stale += 1,
                    Err(BookError::NotSynced) => counts.diffs_unsynced += 1,
                    Err(_) => {
                        counts.diffs_rejected += 1;
                        self.invalidate_depth(event);
                    }
                }
            }
            MarketEventKind::FeedGap => {
                if let Some(book) = self.books.get_mut(&event.instrument)
                    && book.is_synced()
                {
                    book.desync();
                    self.book_counts.gap_desyncs += 1;
                }
                self.invalidate_depth(event);
            }
            MarketEventKind::Bbo(bbo) => {
                self.update_best(
                    event.instrument,
                    BestPrices {
                        bid: bbo.bid.map(|level| level.px),
                        ask: bbo.ask.map(|level| level.px),
                        ts_exch: event.ts_exch,
                    },
                );
            }
            MarketEventKind::Trade(trade) => {
                if self.queue.is_some() {
                    self.match_trade_queue(event.instrument, trade, event.ts_exch, event.ts_local);
                } else {
                    self.match_trade(event.instrument, trade, event.ts_exch, event.ts_local);
                }
                self.count_late_print_misses(event.instrument, trade, event.ts_exch);
            }
        }
        Ok(())
    }

    /// Earliest determined report deadline. Pending actions are not wake-ups.
    pub fn next_wakeup(&self) -> Option<Timestamp> {
        self.outbound.first_key_value().map(|((due, _), _)| *due)
    }

    /// Submitted actions still waiting for a qualifying input to prove them.
    pub fn pending_actions(&self) -> usize {
        self.inbound.len()
    }

    /// Determined reports not yet returned by [`OrderGateway::poll_events`].
    pub fn undelivered_reports(&self) -> usize {
        self.outbound.len()
    }

    /// Returns the cumulative counter for allocations to superseded versions.
    pub fn late_print_misses(&self) -> LatePrintMisses {
        self.late_print_misses
    }

    /// The visible book rebuilt from the instrument's received snapshots and
    /// diffs, or `None` if none has arrived. It is out of sync, and empty,
    /// until the first valid snapshot and again after a feed gap or an
    /// inconsistent input.
    pub fn book(&self, instrument: InstrumentId) -> Option<&L2Book> {
        self.books.get(&instrument)
    }

    /// Returns the cumulative outcomes of snapshots, diffs and gaps on the books.
    pub fn book_counts(&self) -> BookCounts {
        self.book_counts
    }

    fn update_best(&mut self, instrument: InstrumentId, prices: BestPrices) {
        if self
            .best
            .get(&instrument)
            .is_none_or(|stored| prices.ts_exch >= stored.ts_exch)
        {
            self.best.insert(instrument, prices);
        }
    }

    fn prove_actions(
        &mut self,
        exchange_time: Timestamp,
        receipt_time: Timestamp,
    ) -> Result<(), SimError> {
        while let Some((&(effective_at, _), _)) = self.inbound.first_key_value()
            && effective_at < exchange_time
        {
            let (_, action) = self.inbound.pop_first().expect("pending action exists");
            self.apply(action, effective_at, receipt_time)?;
        }
        Ok(())
    }

    fn apply(
        &mut self,
        action: OrderAction,
        effective_at: Timestamp,
        receipt_time: Timestamp,
    ) -> Result<(), SimError> {
        match action {
            OrderAction::Place { cloid, order } => {
                let version = self.rules_at(order.instrument, effective_at)?;
                let kind = match self.place(cloid, &order, effective_at, version) {
                    Ok(oid) => OrderEventKind::Accepted { oid },
                    Err(reason) => OrderEventKind::Rejected { reason },
                };
                self.report(order.instrument, cloid, kind, effective_at, receipt_time);
            }
            OrderAction::Modify {
                instrument,
                cloid,
                px,
                qty,
            } => {
                let index = self.position_of(cloid);
                let rule_instrument = index.map_or(instrument, |i| self.resting[i].instrument);
                let version = self.rules_at(rule_instrument, effective_at)?;
                let kind = match self.modify(index, px, qty, effective_at, version) {
                    Ok(()) => OrderEventKind::Modified { px, qty },
                    Err(reason) => OrderEventKind::ModifyRejected { reason },
                };
                self.report(instrument, cloid, kind, effective_at, receipt_time);
            }
            OrderAction::Cancel { instrument, cloid } => {
                let kind = match self.position_of(cloid) {
                    Some(index) => {
                        let order = self.resting.remove(index);
                        self.save_superseded(order, effective_at);
                        OrderEventKind::Canceled {
                            reason: CancelReason::Requested,
                        }
                    }
                    None => OrderEventKind::CancelRejected {
                        reason: RejectReason::UnknownOrder,
                    },
                };
                self.report(instrument, cloid, kind, effective_at, receipt_time);
            }
            OrderAction::CancelAll { instrument } => {
                let (canceled, kept): (Vec<_>, Vec<_>) =
                    self.resting.iter().copied().partition(|order| {
                        instrument.is_none_or(|wanted| wanted == order.instrument)
                    });
                self.resting = kept;
                for order in canceled {
                    self.save_superseded(order, effective_at);
                    let kind = OrderEventKind::Canceled {
                        reason: CancelReason::Requested,
                    };
                    self.report(
                        order.instrument,
                        order.cloid,
                        kind,
                        effective_at,
                        receipt_time,
                    );
                }
            }
        }
        Ok(())
    }

    fn rules_at(
        &self,
        instrument: InstrumentId,
        effective_at: Timestamp,
    ) -> Result<Option<RuleVersion>, SimError> {
        let Some(rules) = &self.rules else {
            return Ok(None);
        };
        let version = rules
            .at(instrument, effective_at)
            .map_err(|source| SimError {
                instrument,
                effective_at,
                source,
            })?;
        Ok(Some(*version))
    }

    fn place(
        &mut self,
        cloid: ClientOrderId,
        order: &OrderSpec,
        effective_at: Timestamp,
        version: Option<RuleVersion>,
    ) -> Result<OrderId, RejectReason> {
        if !self.seen_cloids.insert(cloid) {
            return Err(RejectReason::DuplicateClientOrderId);
        }
        if order.tif != TimeInForce::Alo || order.reduce_only {
            return Err(RejectReason::Unsupported);
        }
        self.check_post_only(order.instrument, order.side, order.px, order.qty, version)?;
        let oid = OrderId(self.next_oid);
        self.next_oid += 1;
        let priority = self.take_priority();
        let queue = self.join_queue(order.instrument, order.side, order.px, effective_at);
        self.resting.push(RestingOrder {
            cloid,
            oid,
            priority,
            instrument: order.instrument,
            side: order.side,
            px: order.px,
            open_qty: order.qty,
            sz_decimals: version.map(|rule| rule.sz_decimals()),
            effective_at,
            queue,
        });
        Ok(oid)
    }

    fn modify(
        &mut self,
        index: Option<usize>,
        px: Px,
        qty: Qty,
        effective_at: Timestamp,
        version: Option<RuleVersion>,
    ) -> Result<(), RejectReason> {
        let index = index.ok_or(RejectReason::UnknownOrder)?;
        let old = self.resting[index];
        self.check_post_only(old.instrument, old.side, px, qty, version)?;
        self.save_superseded(old, effective_at);
        // RFC 0007 D7: a price change or larger open size joins the back of
        // the target level as a fresh placement. A same-price reduction keeps
        // its place and age.
        let reset = (self.queue.is_some() && (px != old.px || qty > old.open_qty)).then(|| {
            (
                self.take_priority(),
                self.join_queue(old.instrument, old.side, px, effective_at),
            )
        });
        let order = &mut self.resting[index];
        order.px = px;
        order.open_qty = qty;
        order.sz_decimals = version.map(|rule| rule.sz_decimals());
        order.effective_at = effective_at;
        if let Some((priority, queue)) = reset {
            order.priority = priority;
            order.queue = queue;
        }
        Ok(())
    }

    fn take_priority(&mut self) -> u64 {
        let priority = self.next_priority;
        self.next_priority += 1;
        priority
    }

    /// Seeds a placement's queue position from the book as last observed.
    /// RFC 0007 D13 replaces the placement block's closing size with it.
    fn join_queue(
        &self,
        instrument: InstrumentId,
        side: Side,
        px: Px,
        effective_at: Timestamp,
    ) -> QueuePosition {
        if self.queue.is_none() {
            return QueuePosition::new(None, effective_at, effective_at);
        }
        let seen_through = self
            .book_times
            .get(&instrument)
            .copied()
            .unwrap_or(effective_at);
        QueuePosition::new(
            self.displayed(instrument, side, px),
            seen_through,
            effective_at,
        )
    }

    /// The displayed size at `px` on the order side `side`: the level's
    /// size, zero inside the visible range, or `None` when the book is out of
    /// sync, the side is empty or the price lies beyond its last level.
    fn displayed(&self, instrument: InstrumentId, side: Side, px: Px) -> Option<Qty> {
        let book = self
            .books
            .get(&instrument)
            .filter(|book| book.is_synced())?;
        let levels = match side {
            Side::Buy => book.bids(),
            Side::Sell => book.asks(),
        };
        let last = levels.last()?;
        if let Some(level) = levels.iter().find(|level| level.px == px) {
            return Some(level.qty);
        }
        let in_view = match side {
            Side::Buy => px > last.px,
            Side::Sell => px < last.px,
        };
        in_view.then_some(Qty::ZERO)
    }

    /// Records a depth observation at `at` for every resting order of the
    /// instrument after a snapshot or applied diff.
    fn observe_depth(&mut self, instrument: InstrumentId, at: Timestamp) {
        self.book_times.insert(instrument, at);
        if self.queue.is_none() {
            return;
        }
        for index in 0..self.resting.len() {
            let order = self.resting[index];
            if order.instrument == instrument {
                let displayed = self.displayed(instrument, order.side, order.px);
                self.resting[index].queue.observe(displayed, at);
            }
        }
    }

    fn invalidate_depth(&mut self, event: &MarketEvent) {
        let Some(settings) = self.queue else {
            return;
        };
        for order in &mut self.resting {
            if order.instrument == event.instrument {
                order.queue.finalize(settings);
                order.queue.observe(None, event.ts_exch);
            }
        }
    }

    /// Reconciles pending observations closed by a later block. An `l2`
    /// update usually arrives before its trades (HL-123), so it waits for them.
    fn finalize_observations(&mut self, event: &MarketEvent) {
        let settings = self.queue.expect("queue model is active");
        for order in &mut self.resting {
            if order.instrument == event.instrument
                && let Some((_, at)) = order.queue.pending
                && event.ts_exch > at
            {
                order.queue.finalize(settings);
            }
        }
    }

    fn save_superseded(&mut self, order: RestingOrder, superseded_at: Timestamp) {
        // Repeated modifications at the same effect time have an empty
        // A < E <= S interval. Skipping them preserves the prior nonempty
        // version's unique (S, oid) key and its remaining quantity.
        if order.effective_at < superseded_at {
            self.superseded.insert((superseded_at, order.oid), order);
        }
    }

    /// The checks a post-only order must pass to rest at `px` for `qty`.
    fn check_post_only(
        &self,
        instrument: InstrumentId,
        side: Side,
        px: Px,
        qty: Qty,
        version: Option<RuleVersion>,
    ) -> Result<(), RejectReason> {
        if !px.is_positive() || !qty.is_positive() {
            return Err(RejectReason::InvalidOrder);
        }
        let notional = px.notional(qty).ok_or(RejectReason::InvalidOrder)?;
        if notional < self.config.min_order_notional {
            return Err(RejectReason::BelowMinNotional);
        }
        if let Some(version) = version {
            version
                .check_price(px)
                .map_err(|_| RejectReason::InvalidOrder)?;
            version
                .check_size(qty)
                .map_err(|_| RejectReason::InvalidOrder)?;
        }
        let best = self.best.get(&instrument).copied().unwrap_or_default();
        let would_cross = match side {
            Side::Buy => best.ask.is_some_and(|ask| px >= ask),
            Side::Sell => best.bid.is_some_and(|bid| px <= bid),
        };
        if would_cross {
            Err(RejectReason::WouldCross)
        } else {
            Ok(())
        }
    }

    fn match_trade(
        &mut self,
        instrument: InstrumentId,
        trade: &Trade,
        exchange_time: Timestamp,
        receipt_time: Timestamp,
    ) {
        let mut hit: Vec<RestingOrder> = self
            .resting
            .iter()
            .filter(|order| {
                order.effective_at < exchange_time && order.crossed_by(instrument, trade)
            })
            .copied()
            .collect();
        hit.sort_by_key(|order| order.matching_priority());

        let mut remaining = trade.qty;
        for order in hit {
            if !remaining.is_positive() {
                break;
            }
            let qty = order.open_qty.min(remaining);
            remaining -= qty;
            self.fill(instrument, order, qty, exchange_time, receipt_time);
        }
    }

    /// RFC 0007 D3, then D2 step 1. A print first fills the orders it passes
    /// strictly through, best price then priority, at their own prices. Its
    /// unspent part reaches the queue at the print's price: the external
    /// quantity ahead first, then our orders there in priority order.
    fn match_trade_queue(
        &mut self,
        instrument: InstrumentId,
        trade: &Trade,
        exchange_time: Timestamp,
        receipt_time: Timestamp,
    ) {
        let mut through: Vec<RestingOrder> = self
            .resting
            .iter()
            .filter(|order| {
                order.effective_at < exchange_time && order.crossed_by(instrument, trade)
            })
            .copied()
            .collect();
        through.sort_by_key(|order| order.matching_priority());
        let mut remaining = trade.qty;
        for order in through {
            if !remaining.is_positive() {
                break;
            }
            let qty = order.open_qty.min(remaining);
            remaining -= qty;
            self.queue_counts.through_fills += 1;
            self.fill(instrument, order, qty, exchange_time, receipt_time);
        }

        let mut at_price: Vec<RestingOrder> = self
            .resting
            .iter()
            .filter(|order| order.at_price_of(instrument, trade))
            .copied()
            .collect();
        at_price.sort_by_key(|order| order.priority);
        // External quantity this print removed from the front. An order also
        // has at least the external quantity of every older order of ours at
        // the price ahead of it, so estimates are raised to stay in order.
        let mut consumed = Qty::ZERO;
        let mut floor = Qty::ZERO;
        for order in at_price {
            let ahead = match order.queue.estimate_for(exchange_time) {
                Ok(ahead) => ahead.max(floor),
                Err(SkippedPrint::AlreadyObserved) => {
                    self.queue_counts.prints_already_observed += 1;
                    continue;
                }
                Err(SkippedPrint::WithoutEstimate) => {
                    self.queue_counts.prints_without_estimate += 1;
                    continue;
                }
            };
            floor = ahead;
            let take = remaining.min((ahead - consumed).max(Qty::ZERO));
            remaining -= take;
            consumed += take;
            // Exhausting the quantity ahead exactly leaves nothing to fill.
            let allocated = if order.effective_at < exchange_time && consumed >= ahead {
                order.open_qty.min(remaining)
            } else {
                Qty::ZERO
            };
            remaining -= allocated;
            let filled = if let Some(decimals) = order.sz_decimals {
                let lot = 10_i64.pow(hl_types::DECIMALS - u32::from(decimals));
                allocated - Qty::from_e8(allocated.as_e8() % lot)
            } else {
                allocated
            };
            let index = self
                .position_of(order.cloid)
                .expect("an order reached by this print is still resting");
            let queue = &mut self.resting[index].queue;
            queue.printed += trade.qty;
            queue.ahead = Some((ahead - consumed).max(Qty::ZERO));
            if filled.is_positive() {
                self.queue_counts.at_price_fills += 1;
                self.fill(instrument, order, filled, exchange_time, receipt_time);
            }
        }
    }

    /// Reports a maker fill of `qty` at the order's price and reduces or
    /// removes the resting order.
    fn fill(
        &mut self,
        instrument: InstrumentId,
        order: RestingOrder,
        qty: Qty,
        exchange_time: Timestamp,
        receipt_time: Timestamp,
    ) {
        let notional = order
            .px
            .notional(qty)
            .expect("order value was checked when the order rested");
        let fill = Fill {
            tid: TradeId(self.next_tid),
            oid: order.oid,
            side: order.side,
            px: order.px,
            qty,
            liquidity: Liquidity::Maker,
            fee: self.config.maker_fee.fee_on(notional),
        };
        self.next_tid += 1;

        if let Some(index) = self.position_of(order.cloid) {
            if qty == order.open_qty {
                self.resting.remove(index);
            } else {
                self.resting[index].open_qty -= qty;
            }
        }
        self.report(
            instrument,
            order.cloid,
            OrderEventKind::Filled(fill),
            exchange_time,
            receipt_time,
        );
    }

    fn count_late_print_misses(
        &mut self,
        instrument: InstrumentId,
        trade: &Trade,
        exchange_time: Timestamp,
    ) {
        let mut hit: Vec<_> = self
            .superseded
            .range((exchange_time, OrderId(0))..)
            .filter(|(_, order)| {
                order.effective_at < exchange_time && order.crossed_by(instrument, trade)
            })
            .map(|(&key, &order)| (key, order))
            .collect();
        hit.sort_by_key(|(_, order)| order.matching_priority());

        // This separate budget is the counterfactual allocation required by
        // RFC 0008 D2. It never reduces the trade available for actual fills.
        let mut remaining = trade.qty;
        let mut allocated = Qty::ZERO;
        for (key, order) in hit {
            if !remaining.is_positive() {
                break;
            }
            let qty = order.open_qty.min(remaining);
            remaining -= qty;
            allocated += qty;
            if qty == order.open_qty {
                self.superseded.remove(&key);
            } else {
                self.superseded
                    .get_mut(&key)
                    .expect("saved version exists")
                    .open_qty -= qty;
            }
        }
        if allocated.is_positive() {
            self.late_print_misses.trades += 1;
            self.late_print_misses.qty += allocated;
        }
    }

    fn position_of(&self, cloid: ClientOrderId) -> Option<usize> {
        self.resting.iter().position(|order| order.cloid == cloid)
    }

    fn report(
        &mut self,
        instrument: InstrumentId,
        cloid: ClientOrderId,
        kind: OrderEventKind,
        exchange_time: Timestamp,
        receipt_time: Timestamp,
    ) {
        let due = (exchange_time + self.config.report_latency).max(receipt_time);
        let due = self
            .last_report_delivery
            .get(&cloid)
            .map_or(due, |&previous| due.max(previous));
        self.last_report_delivery.insert(cloid, due);
        self.outbound.insert(
            (due, self.next_report_sequence),
            OrderEvent {
                instrument,
                cloid,
                ts_exch: exchange_time,
                ts_local: due,
                kind,
            },
        );
        self.next_report_sequence += 1;
    }
}

impl OrderGateway for SimGateway {
    fn submit(&mut self, now: Timestamp, actions: &[OrderAction]) {
        let effective_at = now + self.config.order_latency;
        for &action in actions {
            self.inbound
                .insert((effective_at, self.next_action_sequence), action);
            self.next_action_sequence += 1;
        }
    }

    fn poll_events(&mut self, now: Timestamp, out: &mut Vec<OrderEvent>) {
        while let Some((&(due, _), _)) = self.outbound.first_key_value()
            && due <= now
        {
            let (_, event) = self.outbound.pop_first().expect("due report exists");
            out.push(event);
        }
    }
}

#[cfg(test)]
mod tests;
