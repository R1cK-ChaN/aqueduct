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
    reused_ids: BTreeMap<ClientOrderId, OrderSpec>,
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
            reused_ids: BTreeMap::new(),
            instruments: BTreeSet::new(),
        }
    }

    pub(super) fn check(&mut self, prefix: &[Step], pending: usize, ledger: &Ledger) -> Check {
        let last = *prefix.last().expect("audit follows a step");
        if let Some(OrderAction::Place { cloid, order }) = last.action() {
            self.instruments.insert(order.instrument);
            if *self.first_place.entry(cloid).or_insert(prefix.len() - 1) < self.start {
                self.reused_ids.insert(cloid, order);
            }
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
        let exchange = if pending == 0 {
            last.now() + Duration::from_nanos(1)
        } else {
            let first = suffix
                .iter()
                .rev()
                .filter(|step| step.action().is_some())
                .nth(pending - 1)
                .ok_or_else(|| {
                    Failure::new(
                        "open orders",
                        "pending actions precede the empty checkpoint",
                    )
                })?;
            first.now() + self.config.order_latency
        };
        let receipt = exchange.max(last.now() + self.config.report_latency);
        let mut reports = Vec::new();
        gateway.poll_events(receipt, &mut reports);
        reports.clear();

        let expected: BTreeMap<_, _> = ledger
            .open_ids()
            .map(|key| (key, ledger.get(key.1).expect("id is open").spec.qty))
            .collect();
        // RFC 0007 D3 and RFC 0008 D2/D6. The two opposite through prints
        // reach every expected order. One extra raw unit exposes even an
        // unexpected order behind all of them in the queue.
        let budget = Qty::from_e8(1 + expected.values().map(|qty| qty.as_e8()).sum::<i64>());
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
            if actual.insert(key, fill.qty).is_some() {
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

        if actual.is_empty() && pending == 0 {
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
            self.reused_ids.clear();
        }
        Ok(())
    }

    fn replay(&self, suffix: &[Step]) -> Result<SimGateway, Failure> {
        let mut gateway = gateway(self.config, self.rules.clone());
        // RFC 0001 D8 and RFC 0009 D7. Even a rejected placement consumes
        // its cloid. Restore only pre-checkpoint identities repeated in this
        // suffix; the original order on each is known to be closed.
        if let Some(order) = self.reused_ids.values().next() {
            for (&cloid, &spec) in &self.reused_ids {
                gateway.submit(
                    Timestamp::EPOCH,
                    &[OrderAction::Place {
                        cloid,
                        order: OrderSpec {
                            qty: Qty::ZERO,
                            ..spec
                        },
                    }],
                );
            }
            let proof = Timestamp::EPOCH + self.config.order_latency + Duration::from_nanos(1);
            gateway
                .on_market_event(&MarketEvent {
                    instrument: order.instrument,
                    ts_local: proof,
                    ts_exch: proof,
                    kind: MarketEventKind::Trade(Trade {
                        tid: TradeId(0),
                        aggressor: Side::Buy,
                        px: Px::from_e8(1),
                        qty: Qty::from_e8(1),
                    }),
                })
                .map_err(probe_error)?;
        }
        for event in &self.opening_quotes {
            gateway.on_market_event(event).map_err(probe_error)?;
        }
        let mut reports = Vec::new();
        for &step in suffix {
            drive(&mut gateway, step, &mut reports)?;
        }
        Ok(gateway)
    }
}

fn probe_error(error: hl_sim::SimError) -> Failure {
    Failure::new("open orders", format!("probe replay: {error}"))
}
