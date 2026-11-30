use std::collections::BTreeMap;

use hl_rules::RuleBook;
use hl_sim::SimConfig;
use hl_types::{
    Bbo, InstrumentId, Liquidity, MarketEvent, MarketEventKind, OrderAction, OrderEvent,
    OrderEventKind, OrderSpec, Qty, RejectReason, SCALE, Side, TimeInForce, Timestamp,
};

use super::ledger::{Ledger, OpenOrder};
use super::{Check, Failure};

pub(super) struct Market {
    config: SimConfig,
    rules: Option<RuleBook>,
    quotes: BTreeMap<InstrumentId, BTreeMap<Timestamp, Bbo>>,
}

impl Market {
    pub(super) fn new(config: SimConfig, rules: Option<RuleBook>) -> Self {
        Self {
            config,
            rules,
            quotes: BTreeMap::new(),
        }
    }

    // RFC 0008 D2 and D7. Record a BBO after checking the actions it proves.
    // Equal exchange times use the latest receipt. Gaps preserve quote history.
    pub(super) fn update_quote(&mut self, event: &MarketEvent) {
        if let MarketEventKind::Bbo(quote) = &event.kind {
            self.quotes
                .entry(event.instrument)
                .or_default()
                .insert(event.ts_exch, *quote);
        }
    }

    pub(super) fn check_action(
        &self,
        action: OrderAction,
        at: Timestamp,
        ledger: &Ledger,
        report: &OrderEvent,
    ) -> Check {
        // RFC 0009 D7 retains duplicate and unsupported-order checks before
        // price/size validation. A failed placement still consumes its cloid.
        let expected = match (action, report.kind) {
            (
                OrderAction::Place { cloid, order },
                OrderEventKind::Accepted { .. } | OrderEventKind::Rejected { .. },
            ) if cloid == report.cloid => {
                if ledger.was_placed(cloid) {
                    Some(RejectReason::DuplicateClientOrderId)
                } else if order.tif != TimeInForce::Alo || order.reduce_only {
                    Some(RejectReason::Unsupported)
                } else {
                    self.check_terms(order, at)?
                }
            }
            (
                OrderAction::Modify { cloid, px, qty, .. },
                OrderEventKind::Modified { .. } | OrderEventKind::ModifyRejected { .. },
            ) if cloid == report.cloid => match ledger.get(cloid) {
                Some(order) => self.check_terms(
                    OrderSpec {
                        px,
                        qty,
                        ..order.spec
                    },
                    at,
                )?,
                None => Some(RejectReason::UnknownOrder),
            },
            (
                OrderAction::Cancel { cloid, .. },
                OrderEventKind::Canceled { .. } | OrderEventKind::CancelRejected { .. },
            ) if cloid == report.cloid => ledger
                .get(cloid)
                .is_none()
                .then_some(RejectReason::UnknownOrder),
            // The action ledger checks the identity, report family and multiplicity.
            _ => return Ok(()),
        };
        let actual = match report.kind {
            OrderEventKind::Rejected { reason }
            | OrderEventKind::ModifyRejected { reason }
            | OrderEventKind::CancelRejected { reason } => Some(reason),
            _ => None,
        };
        if expected != actual {
            let property = if expected == Some(RejectReason::WouldCross) {
                "post-only"
            } else {
                "validation"
            };
            return Err(Failure::new(
                property,
                format!(
                    "{action:?} at {} ns expected {expected:?}, received {:?}",
                    at.as_nanos(),
                    report.kind
                ),
            ));
        }
        Ok(())
    }

    fn check_terms(
        &self,
        order: OrderSpec,
        at: Timestamp,
    ) -> Result<Option<RejectReason>, Failure> {
        // RFC 0007 D9/D10 and RFC 0009 D7. Check the submitted values, in
        // precedence order, against the grid in force at the action's effect.
        if !order.px.is_positive() || !order.qty.is_positive() {
            return Ok(Some(RejectReason::InvalidOrder));
        }
        let Some(notional) = order.px.notional(order.qty) else {
            return Ok(Some(RejectReason::InvalidOrder));
        };
        if notional < self.config.min_order_notional {
            return Ok(Some(RejectReason::BelowMinNotional));
        }
        if let Some(rules) = &self.rules {
            let version = rules.at(order.instrument, at).map_err(|error| {
                Failure::new(
                    "validation",
                    format!("action report without coverage: {error}"),
                )
            })?;
            if version.check_price(order.px).is_err() || version.check_size(order.qty).is_err() {
                return Ok(Some(RejectReason::InvalidOrder));
            }
        }

        // RFC 0007 D8 and RFC 0008 D2. An ALO must rest strictly on its
        // own side of the previously received opposite quote at or before A.
        let quote = self
            .quotes
            .get(&order.instrument)
            .and_then(|history| history.range(..=at).next_back().map(|(_, quote)| quote));
        let crosses = match order.side {
            Side::Buy => quote
                .and_then(|bbo| bbo.ask)
                .is_some_and(|ask| order.px >= ask.px),
            Side::Sell => quote
                .and_then(|bbo| bbo.bid)
                .is_some_and(|bid| order.px <= bid.px),
        };
        Ok(crosses.then_some(RejectReason::WouldCross))
    }

    pub(super) fn check_fill(
        &self,
        live: &OpenOrder,
        event: &MarketEvent,
        report: &OrderEvent,
        remaining: &mut Qty,
    ) -> Check {
        let OrderEventKind::Filled(fill) = report.kind else {
            return Err(Failure::new("trade-through", "expected a fill report"));
        };
        // RFC 0007 D8 and RFC 0008 D1. Every resting ALO fill earns maker liquidity.
        if fill.liquidity != Liquidity::Maker {
            return Err(Failure::new(
                "post-only",
                format!("resting {} filled as {:?}", report.cloid, fill.liquidity),
            ));
        }

        // RFC 0008 D2 and RFC 0007 D3. Spend one opposite print only once,
        // strictly through an eligible resting version, at its limit price.
        let MarketEventKind::Trade(trade) = &event.kind else {
            return Err(Failure::new("trade-through", "fill without a trade input"));
        };
        let order = live.spec;
        let through = match order.side {
            Side::Buy => trade.px < order.px,
            Side::Sell => trade.px > order.px,
        };
        if !through
            || trade.aggressor != order.side.opposite()
            || event.instrument != order.instrument
            || report.instrument != order.instrument
            || report.ts_exch != event.ts_exch
            || event.ts_exch <= live.effective_at
            || fill.side != order.side
            || fill.px != order.px
            || fill.qty > *remaining
        {
            return Err(Failure::new(
                "trade-through",
                format!(
                    "{trade:?} at {} ns has {remaining} left for {:?} at {} from {} ns, got {fill:?}",
                    event.ts_exch.as_nanos(),
                    order.side,
                    order.px,
                    live.effective_at.as_nanos()
                ),
            ));
        }
        *remaining -= fill.qty;

        // RFC 0007 D8 and RFC 0008 D1. Truncate notional, then its signed
        // fee, toward zero at the fixed-point unit. A negative rate is a rebate.
        let scale = i128::from(SCALE);
        let notional = i128::from(fill.px.as_e8()) * i128::from(fill.qty.as_e8()) / scale;
        let expected_fee = notional * i128::from(self.config.maker_fee.as_e8()) / scale;
        if i128::from(fill.fee.as_e8()) != expected_fee {
            return Err(Failure::new(
                "fees",
                format!(
                    "{} at {} with rate {} expected {expected_fee} fee units, got {}",
                    fill.qty,
                    fill.px,
                    self.config.maker_fee,
                    fill.fee.as_e8()
                ),
            ));
        }
        Ok(())
    }
}
