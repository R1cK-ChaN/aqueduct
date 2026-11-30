use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use hl_gateway::OrderGateway;
use hl_rules::RuleBook;
use hl_sim::{SimConfig, SimGateway};
use hl_types::{
    ClientOrderId, InstrumentId, MarketEvent, MarketEventKind, OrderAction, OrderEventKind,
    OrderSpec, Px, Qty, Side, Timestamp, Trade, TradeId,
};

use super::driver::{drive, gateway};
use super::ledger::Ledger;
use super::scenario::Step;
use super::{Check, Failure};

pub(super) struct Audit {
    config: SimConfig,
    rules: Option<RuleBook>,
    // Once a sweep proves the book empty with no outstanding actions, the
    // next replay can start there. Preserve the quote and cloid histories.
    start: usize,
    latest_quotes: BTreeMap<InstrumentId, MarketEvent>,
    opening_quotes: Vec<MarketEvent>,
    first_place: BTreeMap<ClientOrderId, usize>,
    instruments: BTreeSet<InstrumentId>,
}

impl Audit {
    pub(super) fn new(config: SimConfig, rules: Option<RuleBook>) -> Self {
        Self {
            config,
            rules,
            start: 0,
            latest_quotes: BTreeMap::new(),
            opening_quotes: Vec::new(),
            first_place: BTreeMap::new(),
            instruments: BTreeSet::new(),
        }
    }

    pub(super) fn check(
        &mut self,
        prefix: &[Step],
        first_pending: Option<Timestamp>,
        ledger: &Ledger,
    ) -> Check {
        let last = *prefix.last().expect("audit follows a step");
        if let Some(OrderAction::Place { cloid, order }) = last.action() {
            self.instruments.insert(order.instrument);
            self.first_place.entry(cloid).or_insert(prefix.len() - 1);
        }
        if let Some(event) = last.event()
            && matches!(event.kind, MarketEventKind::Bbo(_))
            && self
                .latest_quotes
                .get(&event.instrument)
                .is_none_or(|old| old.ts_exch <= event.ts_exch)
        {
            self.latest_quotes.insert(event.instrument, event);
        }

        let suffix = &prefix[self.start..];
        let mut gateway = self.replay(suffix)?;
        // RFC 0008 D2. A print at the earliest outstanding action's exact
        // effect time leaves the entire queue pending. The generator gives
        // each submission a distinct time, so every resting version predates
        // this boundary. Polling past old report deadlines also proves nothing.
        let exchange = first_pending.unwrap_or_else(|| last.now() + Duration::from_nanos(1));
        let receipt = exchange.max(last.now() + self.config.report_latency);
        let mut reports = Vec::new();
        gateway.poll_events(receipt, &mut reports);
        reports.clear();

        let expected: BTreeMap<_, _> = ledger
            .open()
            .map(|(cloid, spec)| ((spec.instrument, cloid), (spec.side, spec.px, spec.qty)))
            .collect();
        // RFC 0007 D3 and RFC 0008 D2/D6. The two opposite through prints
        // reach every expected order. One extra raw unit exposes even an
        // unexpected order behind all of them in the queue.
        let budget = Qty::from_e8(
            1 + expected
                .values()
                .map(|(_, _, qty)| qty.as_e8())
                .sum::<i64>(),
        );
        for &instrument in &self.instruments {
            for (side, raw_px) in [(Side::Sell, 1), (Side::Buy, i64::MAX)] {
                let event = MarketEvent {
                    instrument,
                    ts_exch: exchange,
                    ts_local: receipt,
                    kind: MarketEventKind::Trade(Trade {
                        tid: TradeId(0),
                        aggressor: side,
                        px: Px::from_e8(raw_px),
                        qty: budget,
                    }),
                };
                gateway.on_market_event(&event).map_err(probe_error)?;
            }
        }
        gateway.poll_events(receipt + self.config.report_latency, &mut reports);
        let mut actual = BTreeMap::new();
        for report in reports {
            let OrderEventKind::Filled(fill) = report.kind else {
                return Err(Failure::new(
                    "open orders",
                    format!("unexpected sweep report {report:?}"),
                ));
            };
            let key = (report.instrument, report.cloid);
            if actual.insert(key, (fill.side, fill.px, fill.qty)).is_some() {
                return Err(Failure::new(
                    "open orders",
                    format!("duplicate resting order {key:?}"),
                ));
            }
        }
        if actual != expected {
            return Err(Failure::new(
                "open orders",
                format!("sweep found {actual:?}, reports imply {expected:?}"),
            ));
        }

        if actual.is_empty() && first_pending.is_none() {
            self.start = prefix.len();
            self.opening_quotes = self
                .latest_quotes
                .values()
                .cloned()
                .map(|mut event| {
                    event.ts_local = last.now();
                    event
                })
                .collect();
        }
        Ok(())
    }

    fn replay(&self, suffix: &[Step]) -> Result<SimGateway, Failure> {
        let mut gateway = gateway(self.config, self.rules.clone());
        for event in &self.opening_quotes {
            gateway.on_market_event(event).map_err(probe_error)?;
        }
        let mut reports = Vec::new();
        for &step in suffix {
            // RFC 0001 D8 and RFC 0009 D7. A rejected placement reserves its
            // cloid. Restore a pre-checkpoint id immediately before its reuse
            // so the real duplicate sees the same closed order history.
            if let Some(OrderAction::Place { cloid, order }) = step.action()
                && self.first_place[&cloid] < self.start
            {
                let reserve = OrderAction::Place {
                    cloid,
                    order: OrderSpec {
                        qty: Qty::ZERO,
                        ..order
                    },
                };
                gateway.submit(step.now(), &[reserve]);
            }
            drive(&mut gateway, step, &mut reports)?;
        }
        Ok(gateway)
    }
}

fn probe_error(error: hl_sim::SimError) -> Failure {
    Failure::new("open orders", format!("probe replay: {error}"))
}
