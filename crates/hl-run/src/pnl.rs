//! Mark one instrument in exchange-time order and cross-check the final account.

use hl_ledger::{Ledger, LedgerError};
use hl_types::{
    Fill, InstrumentId, MarketEvent, MarketEventKind, OrderEvent, OrderEventKind, Px, Qty, SCALE,
    Side, Timestamp, Usd,
};

/// Final account and path extrema for one instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PnlSummary {
    /// Trading cash from delivered executions, before fees.
    pub cash: Usd,
    /// Signed final position.
    pub position: Qty,
    /// Last usable midpoint price.
    pub mark_px: Option<Px>,
    /// Exchange time of the last usable midpoint.
    pub mark_ts_exch: Option<Timestamp>,
    /// Total traded notional on both sides.
    pub notional: Usd,
    /// Total reported fees.
    pub fees: Usd,
    /// Final profit before fees.
    pub gross: Usd,
    /// Final profit after fees.
    pub net: Usd,
    /// Largest absolute position after any fill.
    pub max_abs_position: Qty,
    /// Lowest defined net profit, starting from zero.
    pub min_net: Usd,
    /// First exchange time at which the lowest negative net profit occurred.
    pub min_net_ts_exch: Option<Timestamp>,
}

/// Input just applied to the account in exchange-time order.
#[derive(Debug)]
pub enum Step<'a> {
    /// A usable quote, retaining both sides for order price comparisons.
    Mark {
        /// Best bid.
        bid: Px,
        /// Best ask.
        ask: Px,
    },
    /// Index in the supplied reports and the execution at that index.
    Fill(usize, &'a Fill),
}

/// A whole number of milliseconds that partitions each UTC day evenly.
#[derive(Debug, Clone, Copy)]
pub struct AccountInterval(i64);

impl AccountInterval {
    /// Rejects nonpositive widths and intervals that would straddle midnight.
    pub fn from_millis(ms: i64) -> Result<Self, &'static str> {
        if ms <= 0 || 86_400_000 % ms != 0 {
            return Err("expected a positive divisor of 86400000");
        }
        Ok(Self(ms))
    }

    fn start_ms(self, time: Timestamp) -> i64 {
        time.as_millis().div_euclid(self.0) * self.0
    }
}

/// One nonempty interval, including extrema only after steps in that interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountRow {
    /// Inclusive start in exchange epoch milliseconds.
    pub interval_start_ms: i64,
    /// Usable quotes in this interval.
    pub marks: usize,
    /// Delivered fills in this interval.
    pub fills: usize,
    /// Base units bought in this interval.
    pub bought_qty: Qty,
    /// Base units sold in this interval.
    pub sold_qty: Qty,
    /// Account after the last step.
    pub ledger: Ledger,
    /// Smallest signed position.
    pub low_position: Qty,
    /// Largest signed position.
    pub high_position: Qty,
    /// Closing net profit, absent for unmarked open inventory.
    pub net: Option<Usd>,
    /// Lowest defined net profit, if any.
    pub low_net: Option<Usd>,
    /// Highest defined net profit, if any.
    pub high_net: Option<Usd>,
}

impl AccountRow {
    fn new(interval_start_ms: i64, ledger: Ledger) -> Self {
        Self {
            interval_start_ms,
            marks: 0,
            fills: 0,
            bought_qty: Qty::ZERO,
            sold_qty: Qty::ZERO,
            ledger,
            low_position: ledger.position(),
            high_position: ledger.position(),
            net: None,
            low_net: None,
            high_net: None,
        }
    }

    fn record(&mut self, step: Step<'_>, ledger: Ledger, net: Option<Usd>) -> Result<(), String> {
        match step {
            Step::Mark { .. } => self.marks += 1,
            Step::Fill(_, fill) => {
                self.fills += 1;
                let qty = match fill.side {
                    Side::Buy => &mut self.bought_qty,
                    Side::Sell => &mut self.sold_qty,
                };
                let total = qty
                    .as_e8()
                    .checked_add(fill.qty.as_e8())
                    .ok_or("interval filled size exceeds fixed-point range")?;
                *qty = Qty::from_e8(total);
            }
        }
        self.ledger = ledger;
        self.low_position = self.low_position.min(ledger.position());
        self.high_position = self.high_position.max(ledger.position());
        self.net = net;
        if let Some(value) = net {
            self.low_net = Some(self.low_net.unwrap_or(value).min(value));
            self.high_net = Some(self.high_net.unwrap_or(value).max(value));
        }
        Ok(())
    }
}

/// The exchange time and prices needed to value one usable BBO after a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BboMark {
    time: Timestamp,
    bid: Px,
    ask: Px,
}

impl BboMark {
    /// Retains a two-sided, uncrossed quote for the selected instrument.
    pub fn from_event(instrument: InstrumentId, event: &MarketEvent) -> Option<Self> {
        if event.instrument == instrument
            && let MarketEventKind::Bbo(bbo) = &event.kind
            && let (Some(bid), Some(ask)) = (bbo.bid, bbo.ask)
            && bid.px < ask.px
        {
            Some(Self {
                time: event.ts_exch,
                bid: bid.px,
                ask: ask.px,
            })
        } else {
            None
        }
    }
}

fn timeline<'a>(
    marks: impl Iterator<Item = BboMark>,
    reports: &'a [OrderEvent],
) -> Vec<(Timestamp, Step<'a>)> {
    let mut steps: Vec<_> = marks
        .map(|BboMark { time, bid, ask }| (time, Step::Mark { bid, ask }))
        .collect();
    for (index, report) in reports.iter().enumerate() {
        if let OrderEventKind::Filled(fill) = &report.kind {
            steps.push((report.ts_exch, Step::Fill(index, fill)));
        }
    }
    // All marks were inserted first. A stable sort puts them before tied fills
    // and keeps the input order within each kind.
    steps.sort_by_key(|(time, _)| *time);
    steps
}

fn describe_fill(fill: &Fill, time: Timestamp) -> String {
    format!(
        "fill tid={} oid={} side={:?} px={} qty={} ts_exch_ms={}",
        fill.tid.0,
        fill.oid.0,
        fill.side,
        fill.px,
        fill.qty,
        time.as_millis()
    )
}

/// Mark one instrument in exchange-time order and cross-check the final account.
pub fn summarize(
    instrument: InstrumentId,
    market: &[MarketEvent],
    reports: &[OrderEvent],
) -> Result<PnlSummary, String> {
    account(
        instrument,
        marks(instrument, market),
        reports,
        |_, _, _, _| Ok(()),
    )?
    .summary()
}

fn marks(instrument: InstrumentId, market: &[MarketEvent]) -> impl Iterator<Item = BboMark> {
    market
        .iter()
        .filter_map(move |event| BboMark::from_event(instrument, event))
}

/// Runs [`summarize`] and emits each completed interval in exchange-time order.
/// Discard any emitted rows if accounting or the consumer returns an error.
pub fn summarize_with_intervals(
    instrument: InstrumentId,
    market: &[MarketEvent],
    reports: &[OrderEvent],
    interval: AccountInterval,
    mut emit: impl FnMut(&AccountRow) -> Result<(), String>,
) -> Result<PnlSummary, String> {
    let mut current: Option<AccountRow> = None;
    let observe = |time, step: Step<'_>, ledger, net| {
        let start = interval.start_ms(time);
        if let Some(row) = &current
            && row.interval_start_ms != start
        {
            emit(row)?;
            current = None;
        }
        current
            .get_or_insert_with(|| AccountRow::new(start, ledger))
            .record(step, ledger, net)
    };
    let summary = account(instrument, marks(instrument, market), reports, observe)?.summary()?;
    if let Some(row) = current {
        emit(&row)?;
    }
    Ok(summary)
}

/// Values compact marks and delivered reports in the same order as [`summarize`].
/// Collect every mark with [`BboMark::from_event`] for this `instrument`.
pub fn summarize_marks(
    instrument: InstrumentId,
    marks: &[BboMark],
    reports: &[OrderEvent],
) -> Result<PnlSummary, String> {
    account(instrument, marks.iter().copied(), reports, |_, _, _, _| {
        Ok(())
    })?
    .summary()
}

/// An open session can reach a checkpoint before its first usable quote.
#[derive(Debug)]
pub enum Valuation {
    /// A marked account or a flat position.
    Complete(PnlSummary),
    /// Inventory with no price at the boundary.
    Unmarked {
        /// Signed final position.
        position: Qty,
        /// Largest absolute position after any fill.
        max_abs_position: Qty,
    },
}

impl Valuation {
    fn summary(self) -> Result<PnlSummary, String> {
        match self {
            Self::Complete(summary) => Ok(summary),
            Self::Unmarked { position, .. } => {
                Err(LedgerError::MissingMark { position }.to_string())
            }
        }
    }
}

/// Observe each valuation from the same loop as [`summarize_marks`].
/// Net is absent for unmarked inventory. Discard observations on error.
pub fn account(
    instrument: InstrumentId,
    marks: impl Iterator<Item = BboMark>,
    reports: &[OrderEvent],
    mut observe: impl FnMut(Timestamp, Step<'_>, Ledger, Option<Usd>) -> Result<(), String>,
) -> Result<Valuation, String> {
    let mut ledger = Ledger::new(instrument);
    let mut mark_time = None;
    let mut max_abs_position = Qty::ZERO;
    let mut min_net = Usd::ZERO;
    let mut min_net_time = None;

    for (time, step) in timeline(marks, reports) {
        match step {
            Step::Mark { bid, ask } => {
                // Px::midpoint floors a half unit. Accounting needs the exact mid.
                if !bid.as_e8().abs_diff(ask.as_e8()).is_multiple_of(2) {
                    return Err(format!(
                        "inexact midpoint for bid={bid} ask={ask} ts_exch_ms={}",
                        time.as_millis()
                    ));
                }
                let mid = bid.midpoint(ask);
                ledger.apply_mark(mid).map_err(|error| {
                    format!("mark {mid} at ts_exch_ms={}: {error}", time.as_millis())
                })?;
                mark_time = Some(time);
            }
            Step::Fill(index, fill) => {
                ledger
                    .apply_fill(reports[index].instrument, fill)
                    .map_err(|error| format!("{}: {error}", describe_fill(fill, time)))?;
                let magnitude = ledger.position().as_e8().checked_abs().ok_or_else(|| {
                    format!(
                        "{}: fixed-point overflow in absolute position",
                        describe_fill(fill, time)
                    )
                })?;
                max_abs_position = max_abs_position.max(Qty::from_e8(magnitude));
            }
        }
        let net = match ledger.profit() {
            Ok(profit) => Some(profit.net),
            Err(LedgerError::MissingMark { .. }) => None,
            Err(error) => return Err(error.to_string()),
        };
        if let Some(value) = net
            && value < min_net
        {
            min_net = value;
            min_net_time = Some(time);
        }
        observe(time, step, ledger, net)?;
    }

    let profit = match ledger.profit() {
        Ok(profit) => profit,
        Err(LedgerError::MissingMark { position }) => {
            return Ok(Valuation::Unmarked {
                position,
                max_abs_position,
            });
        }
        Err(error) => return Err(error.to_string()),
    };
    // Without a mark, profit() only succeeds when flat. The mark terms then
    // cancel in the independent sum, so zero is a valid reference price.
    verify_net(reports, ledger.mark().unwrap_or(Px::ZERO), profit.net)?;

    Ok(Valuation::Complete(PnlSummary {
        cash: ledger.cash(),
        position: ledger.position(),
        mark_px: ledger.mark(),
        mark_ts_exch: mark_time,
        notional: ledger.notional(),
        fees: ledger.fees(),
        gross: profit.gross,
        net: profit.net,
        max_abs_position,
        min_net,
        min_net_ts_exch: min_net_time,
    }))
}

/// Revalue the original fills at one price, independently of the ledger's
/// position, cash, accumulated fees and event ordering.
fn verify_net(reports: &[OrderEvent], mark: Px, ledger_net: Usd) -> Result<(), String> {
    let mut net_e8 = 0_i128;
    let scale = i128::from(SCALE);
    let mark_e8 = i128::from(mark.as_e8());
    for report in reports {
        let OrderEventKind::Filled(fill) = &report.kind else {
            continue;
        };
        let px_e8 = i128::from(fill.px.as_e8());
        let gain_per_unit = match fill.side {
            Side::Buy => mark_e8 - px_e8,
            Side::Sell => px_e8 - mark_e8,
        };
        // The difference of two i64 prices times an i64 quantity fits in i128.
        let product = gain_per_unit * i128::from(fill.qty.as_e8());
        if product % scale != 0 {
            return Err(format!(
                "{}: inexact product in independent net profit at mark {mark}",
                describe_fill(fill, report.ts_exch)
            ));
        }
        let contribution = product / scale - i128::from(fill.fee.as_e8());
        net_e8 = net_e8.checked_add(contribution).ok_or_else(|| {
            format!(
                "{}: overflow in independent net profit",
                describe_fill(fill, report.ts_exch)
            )
        })?;
    }
    let raw =
        i64::try_from(net_e8).map_err(|_| "independent net profit exceeds fixed-point range")?;
    let independent = Usd::from_e8(raw);
    if independent != ledger_net {
        return Err(format!(
            "net profit mismatch: ledger={ledger_net}, independent={independent}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use hl_types::{Bbo, ClientOrderId, Level, Liquidity, OrderId, TradeId};

    use super::*;

    const INSTRUMENT: InstrumentId = InstrumentId::new(1);

    fn fill(ms: i64, side: Side, px: &str, qty: &str, fee: &str) -> OrderEvent {
        OrderEvent {
            instrument: INSTRUMENT,
            cloid: ClientOrderId::from_u128(1),
            ts_exch: Timestamp::from_millis(ms),
            ts_local: Timestamp::from_millis(ms + 200),
            kind: OrderEventKind::Filled(Fill {
                tid: TradeId(1),
                oid: OrderId(2),
                side,
                px: px.parse().unwrap(),
                qty: qty.parse().unwrap(),
                liquidity: Liquidity::Maker,
                fee: fee.parse().unwrap(),
            }),
        }
    }

    fn quote(ms: i64, bid: &str, ask: &str) -> MarketEvent {
        let level = |price: &str| {
            Some(Level {
                px: price.parse().unwrap(),
                qty: Qty::from_e8(SCALE),
                orders: 1,
            })
        };
        MarketEvent {
            instrument: INSTRUMENT,
            ts_exch: Timestamp::from_millis(ms),
            ts_local: Timestamp::from_millis(ms + 200),
            kind: MarketEventKind::Bbo(Bbo {
                bid: level(bid),
                ask: level(ask),
            }),
        }
    }

    #[test]
    fn independent_check_rejects_one_unit_of_difference() {
        let fills = [
            fill(1, Side::Buy, "10", "2", "0.1"),
            fill(2, Side::Sell, "15", "0.5", "-0.02"),
        ];
        // (12 - 10)*2 + (15 - 12)*0.5 - 0.1 + 0.02 = 5.42.
        let mark = "12".parse().unwrap();
        verify_net(&fills, mark, "5.42".parse().unwrap()).unwrap();
        let error = verify_net(&fills, mark, "5.42000001".parse().unwrap()).unwrap_err();
        assert_eq!(
            error,
            "net profit mismatch: ledger=5.42000001, independent=5.42"
        );
    }

    #[test]
    fn an_unrepresentable_midpoint_is_an_error() {
        // (1 + 1.00000001)/2 = 1.000000005, halfway between e8 units.
        let event = quote(42, "1", "1.00000001");
        let mark = BboMark::from_event(INSTRUMENT, &event).unwrap();
        let expected = "inexact midpoint for bid=1 ask=1.00000001 ts_exch_ms=42";
        assert_eq!(summarize(INSTRUMENT, &[event], &[]).unwrap_err(), expected);
        assert_eq!(
            summarize_marks(INSTRUMENT, &[mark], &[]).unwrap_err(),
            expected
        );
    }

    #[test]
    fn compact_marks_keep_only_usable_quotes_for_the_instrument() {
        assert!(std::mem::size_of::<BboMark>() <= 24);
        let mut other = quote(1, "10", "12");
        other.instrument = InstrumentId::new(2);
        let mut one_sided = quote(2, "10", "12");
        if let MarketEventKind::Bbo(bbo) = &mut one_sided.kind {
            bbo.bid = None;
        }
        let events = [
            other,
            one_sided,
            quote(3, "12", "12"),
            quote(4, "13", "12"),
            quote(5, "11", "13"),
        ];
        let marks: Vec<_> = events
            .iter()
            .filter_map(|e| BboMark::from_event(INSTRUMENT, e))
            .collect();
        assert_eq!(marks.len(), 1);
        let pnl = summarize_marks(INSTRUMENT, &marks, &[]).unwrap();
        assert_eq!(pnl.mark_px, Some("12".parse().unwrap()));
        assert_eq!(pnl.mark_ts_exch, Some(Timestamp::from_millis(5)));
        assert_eq!(pnl, summarize(INSTRUMENT, &events, &[]).unwrap());
    }
}
