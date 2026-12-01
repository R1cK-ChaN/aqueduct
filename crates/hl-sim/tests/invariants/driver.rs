use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use hl_gateway::OrderGateway;
use hl_rules::RuleBook;
use hl_sim::{SimConfig, SimGateway};
use hl_types::{
    ClientOrderId, MarketEvent, MarketEventKind, OrderAction, OrderEvent, Qty, Timestamp,
};

use super::ledger::Ledger;
use super::market::Market;
use super::scenario::Step;
use super::{Check, Counts, Failure};

pub(super) fn gateway(config: SimConfig, rules: Option<RuleBook>) -> SimGateway {
    match rules {
        Some(book) => SimGateway::with_rules(config, book),
        None => SimGateway::new(config),
    }
}

pub(super) fn drive(sim: &mut SimGateway, step: Step, reports: &mut Vec<OrderEvent>) -> Check {
    if let Some(action) = step.action() {
        sim.submit(step.now(), &[action]);
    } else if let Some(event) = step.event() {
        sim.on_market_event(&event)
            .map_err(|error| Failure::new("validation", error.to_string()))?;
    }
    reports.clear();
    sim.poll_events(step.now(), reports);
    Ok(())
}

// With zero report latency, E <= R makes every effect observable in its
// proving input's poll. This lets the checks associate a fill with its
// particular print even when several prints have the same exchange time.
pub(super) struct Observer {
    sim: SimGateway,
    config: SimConfig,
    pending: VecDeque<(Timestamp, OrderAction)>,
    market: Market,
    pub ledger: Ledger,
    reports: Vec<OrderEvent>,
    deliveries: BTreeMap<(Timestamp, usize), OrderEvent>,
    last_due: BTreeMap<ClientOrderId, Timestamp>,
    sequence: usize,
}

impl Observer {
    pub(super) fn new(config: SimConfig, rules: Option<RuleBook>) -> Self {
        let immediate = SimConfig {
            report_latency: Duration::ZERO,
            ..config
        };
        Self {
            sim: gateway(immediate, rules.clone()),
            config,
            pending: VecDeque::new(),
            market: Market::new(config, rules),
            ledger: Ledger::default(),
            reports: Vec::new(),
            deliveries: BTreeMap::new(),
            last_due: BTreeMap::new(),
            sequence: 0,
        }
    }

    pub(super) fn pending(&self) -> usize {
        self.pending.len()
    }

    pub(super) fn first_pending_effect(&self) -> Option<Timestamp> {
        self.pending.front().map(|&(at, _)| at)
    }

    pub(super) fn step(
        &mut self,
        step: Step,
        sim: &SimGateway,
        delivered: &[OrderEvent],
        counts: &mut Counts,
    ) -> Check {
        let now = step.now();
        let event = step.event();
        if let Some(action) = step.action() {
            self.pending
                .push_back((now + self.config.order_latency, action));
        }
        drive(&mut self.sim, step, &mut self.reports)?;
        let mut reports = self.reports.as_slice();
        // RFC 0008 D2/D7: only a subsequently received BBO or trade with
        // E > A proves an action. Silence, a gap and E = A leave it queued.
        if let Some(proof) = &event
            && matches!(
                proof.kind,
                MarketEventKind::Bbo(_) | MarketEventKind::Trade(_)
            )
        {
            while let Some(&(at, action)) = self.pending.front()
                && at < proof.ts_exch
            {
                self.pending.pop_front();
                if let Some(report) = reports.first() {
                    self.market.check_action(action, at, &self.ledger, report)?;
                }
                self.ledger.answer(action, at, &mut reports)?;
            }
        }
        Self::check_fills(
            &self.market,
            &mut self.ledger,
            event.as_ref(),
            reports,
            counts,
        )?;
        if let Some(event) = &event {
            self.market.update_quote(event);
            if let MarketEventKind::L2Snapshot(snapshot) = &event.kind {
                counts.record_snapshot(event.instrument, snapshot, &self.pending);
            }
        }
        if self.pending.len() != sim.pending_actions()
            || self.pending.len() != self.sim.pending_actions()
        {
            return Err(Failure::new(
                "action answers",
                format!(
                    "expected {} unproved actions, gateway reports {}",
                    self.pending.len(),
                    sim.pending_actions()
                ),
            ));
        }

        // RFC 0008 D2: a report is due at max(X + delay, receipt, prior due
        // for this cloid). Across cloids creation order breaks delivery ties.
        for &report in &self.reports {
            if report.ts_local != now {
                return Err(Failure::new(
                    "report order",
                    format!(
                        "immediate report at {:?}, proof received at {now:?}",
                        report.ts_local
                    ),
                ));
            }
            let nominal = now.max(report.ts_exch + self.config.report_latency);
            let due = self.last_due.entry(report.cloid).or_insert(nominal);
            *due = (*due).max(nominal);
            self.deliveries.insert(
                (*due, self.sequence),
                OrderEvent {
                    ts_local: *due,
                    ..report
                },
            );
            self.sequence += 1;
        }
        self.check_delivery(now, delivered, sim)
    }

    fn check_fills(
        market: &Market,
        ledger: &mut Ledger,
        event: Option<&MarketEvent>,
        reports: &[OrderEvent],
        counts: &mut Counts,
    ) -> Check {
        let (mut remaining, expected_open) = match event {
            Some(proof) if let MarketEventKind::Trade(trade) = &proof.kind => {
                (trade.qty, ledger.open_after_trade(proof, trade, counts))
            }
            _ => (Qty::ZERO, Vec::new()),
        };
        for report in reports {
            if let Some(live) = ledger.get(report.cloid)
                && matches!(report.kind, hl_types::OrderEventKind::Filled(_))
            {
                let proof = event
                    .ok_or_else(|| Failure::new("trade-through", "fill without a market input"))?;
                market.check_fill(live, proof, report, &mut remaining)?;
            }
            ledger.fill(report)?;
        }
        // RFC 0007 D3 and RFC 0008 D2. Compare each eligible order's
        // predicted remainder with the balance left by this print's reports.
        for (cloid, expected) in expected_open {
            let actual = ledger.get(cloid).map_or(Qty::ZERO, |order| order.spec.qty);
            if actual != expected {
                return Err(Failure::new(
                    "allocation",
                    format!(
                        "expected {expected} open for {cloid} after the trade, reports leave {actual}"
                    ),
                ));
            }
        }
        Ok(())
    }

    fn check_delivery(
        &mut self,
        now: Timestamp,
        delivered: &[OrderEvent],
        sim: &SimGateway,
    ) -> Check {
        for actual in delivered {
            let expected = self.deliveries.pop_first().map(|(_, report)| report);
            if Some(actual) != expected.as_ref() || actual.ts_local > now {
                return Err(Failure::new(
                    "report order",
                    format!("poll at {now:?} expected {expected:?}, received {actual:?}"),
                ));
            }
        }
        let next = self.deliveries.first_key_value().map(|(&(due, _), _)| due);
        if next.is_some_and(|due| due <= now)
            || next != sim.next_wakeup()
            || self.deliveries.len() != sim.undelivered_reports()
        {
            return Err(Failure::new(
                "report order",
                format!(
                    "poll at {now:?} left {} expected reports due from {next:?}, gateway has {} from {:?}",
                    self.deliveries.len(),
                    sim.undelivered_reports(),
                    sim.next_wakeup()
                ),
            ));
        }
        Ok(())
    }
}
