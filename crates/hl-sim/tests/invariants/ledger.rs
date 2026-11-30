use std::collections::{BTreeMap, BTreeSet};

use hl_types::{
    CancelReason, ClientOrderId, InstrumentId, OrderAction, OrderEvent, OrderEventKind, OrderId,
    OrderSpec, Qty, RejectReason, Timestamp,
};

use super::{Check, Failure};

#[derive(Debug)]
pub(super) struct OpenOrder {
    pub spec: OrderSpec,
    pub effective_at: Timestamp,
    oid: OrderId,
    // Cumulative quantities in 1e-8 units can exceed an individual order's range.
    placed_and_added: i128,
    filled: i128,
    canceled: i128,
}

impl OpenOrder {
    // RFC 0001 D7 and RFC 0007 D3/D7: a modify replaces the *open* size.
    // An increase adds committed quantity. A reduction or cancel gives it up.
    fn check_quantity(&self) -> Check {
        let open = i128::from(self.spec.qty.as_e8());
        if open < 0 || self.filled + open + self.canceled != self.placed_and_added {
            return Err(Failure::new(
                "quantity",
                format!(
                    "{:?} has {} filled + {open} open + {} canceled, with {} placed or added (1e-8 units)",
                    self.oid, self.filled, self.canceled, self.placed_and_added,
                ),
            ));
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Ledger {
    placements: BTreeSet<ClientOrderId>,
    live: BTreeMap<ClientOrderId, OpenOrder>,
}

impl Ledger {
    pub(super) fn was_placed(&self, cloid: ClientOrderId) -> bool {
        self.placements.contains(&cloid)
    }

    pub(super) fn get(&self, cloid: ClientOrderId) -> Option<&OpenOrder> {
        self.live.get(&cloid)
    }

    // RFC 0001 D7 and RFC 0008 D5/D6: only reports change membership.
    // Accepted carries the oid; its matching place supplies the instrument,
    // side and initial size. Modified reports carry the new price and size.
    pub(super) fn open(&self) -> impl Iterator<Item = (ClientOrderId, OrderSpec)> + '_ {
        self.live.iter().map(|(&cloid, order)| (cloid, order.spec))
    }

    // RFC 0001 D8 and RFC 0008 D2: each proved action consumes its own
    // outcome(s) in submission order, before the proving event's fills.
    pub(super) fn answer(
        &mut self,
        action: OrderAction,
        at: Timestamp,
        reports: &mut &[OrderEvent],
    ) -> Check {
        let (instrument, cloid) = match action {
            OrderAction::Place { order, cloid } => (order.instrument, cloid),
            OrderAction::Modify {
                instrument, cloid, ..
            }
            | OrderAction::Cancel { instrument, cloid } => (instrument, cloid),
            OrderAction::CancelAll { instrument } => {
                return self.cancel_all(instrument, at, reports);
            }
        };
        let Some((&report, rest)) = reports.split_first() else {
            return Err(Failure::new(
                "action answers",
                format!("missing outcome for {action:?} at {at:?}"),
            ));
        };
        *reports = rest;
        if (report.cloid, report.instrument, report.ts_exch) != (cloid, instrument, at) {
            return Err(Failure::new(
                "action answers",
                format!("{action:?} at {at:?} got {report:?}"),
            ));
        }

        match (action, report.kind) {
            (OrderAction::Place { order, .. }, OrderEventKind::Accepted { oid }) => {
                // RFC 0001 D7/D8: a client id has just one placement lifecycle.
                if !self.placements.insert(cloid) {
                    return Err(Failure::new(
                        "report order",
                        format!("accepted {cloid} a second time"),
                    ));
                }
                if !order.qty.is_positive() {
                    return Err(Failure::new(
                        "quantity",
                        format!("accepted size {} for {cloid}", order.qty),
                    ));
                }
                self.live.insert(
                    cloid,
                    OpenOrder {
                        spec: order,
                        effective_at: at,
                        oid,
                        placed_and_added: i128::from(order.qty.as_e8()),
                        filled: 0,
                        canceled: 0,
                    },
                );
                Ok(())
            }
            (OrderAction::Place { .. }, OrderEventKind::Rejected { .. }) => {
                // A duplicate place is a separate action. Its rejection leaves
                // the original order's lifecycle intact (RFC 0001 D8).
                self.placements.insert(cloid);
                Ok(())
            }
            (
                OrderAction::Modify { px, qty, .. },
                OrderEventKind::Modified {
                    px: reported_px,
                    qty: reported_qty,
                },
            ) => {
                let order = self.live.get_mut(&cloid).ok_or_else(|| {
                    Failure::new(
                        "report order",
                        format!("modified {cloid} outside its live interval"),
                    )
                })?;
                if px != reported_px {
                    return Err(Failure::new(
                        "action answers",
                        format!("modified {cloid} to {reported_px}, requested {px}"),
                    ));
                }
                if !qty.is_positive() || reported_qty != qty {
                    return Err(Failure::new(
                        "quantity",
                        format!("modified {cloid} to open size {reported_qty}, requested {qty}"),
                    ));
                }
                let change = i128::from(qty.as_e8()) - i128::from(order.spec.qty.as_e8());
                order.placed_and_added += change.max(0);
                order.canceled += (-change).max(0);
                order.spec.px = reported_px;
                order.spec.qty = reported_qty;
                order.effective_at = at;
                order.check_quantity()
            }
            (OrderAction::Modify { .. }, OrderEventKind::ModifyRejected { .. }) => Ok(()),
            (
                OrderAction::Cancel { .. },
                OrderEventKind::Canceled {
                    reason: CancelReason::Requested,
                },
            ) => self.cancel(cloid),
            (
                OrderAction::Cancel { .. },
                OrderEventKind::CancelRejected {
                    reason: RejectReason::UnknownOrder,
                },
            ) if !self.live.contains_key(&cloid) => Ok(()),
            _ => Err(Failure::new(
                "action answers",
                format!("{action:?} got {:?}", report.kind),
            )),
        }
    }

    fn cancel(&mut self, cloid: ClientOrderId) -> Check {
        let mut order = self.live.remove(&cloid).ok_or_else(|| {
            Failure::new(
                "report order",
                format!("canceled {cloid} outside its live interval"),
            )
        })?;
        order.canceled += i128::from(order.spec.qty.as_e8());
        order.spec.qty = Qty::ZERO;
        order.check_quantity()
    }

    // RFC 0001 D8: one Canceled for each selected resting order, including
    // zero reports for an empty selection. Each removal consumes its id once.
    fn cancel_all(
        &mut self,
        instrument: Option<InstrumentId>,
        at: Timestamp,
        reports: &mut &[OrderEvent],
    ) -> Check {
        let selected = |id| instrument.is_none_or(|wanted| id == wanted);
        let count = self
            .open()
            .filter(|(_, order)| selected(order.instrument))
            .count();
        for _ in 0..count {
            let Some((&report, rest)) = reports.split_first() else {
                return Err(Failure::new(
                    "open orders",
                    format!("cancel-all at {at:?} omitted an open order on {instrument:?}"),
                ));
            };
            *reports = rest;
            if !selected(report.instrument)
                || self.get(report.cloid).map(|order| order.spec.instrument)
                    != Some(report.instrument)
                || report.ts_exch != at
                || report.kind
                    != (OrderEventKind::Canceled {
                        reason: CancelReason::Requested,
                    })
            {
                return Err(Failure::new(
                    "open orders",
                    format!("cancel-all on {instrument:?} at {at:?} got {report:?}"),
                ));
            }
            self.cancel(report.cloid)?;
        }
        Ok(())
    }

    pub(super) fn fill(&mut self, report: &OrderEvent) -> Check {
        let OrderEventKind::Filled(fill) = report.kind else {
            return Err(Failure::new(
                "action answers",
                format!("unclaimed action report {report:?}"),
            ));
        };
        // RFC 0001 D5/D7/D8: only an accepted, still-live order can fill.
        let order = self.live.get_mut(&report.cloid).ok_or_else(|| {
            Failure::new(
                "report order",
                format!("fill outside the live interval of {}", report.cloid),
            )
        })?;
        if (report.instrument, fill.oid, fill.side)
            != (order.spec.instrument, order.oid, order.spec.side)
        {
            return Err(Failure::new(
                "report order",
                format!("fill identity differs from its accepted order: {report:?}"),
            ));
        }
        // RFC 0007 D3 and RFC 0008 D2: each positive fill fits the remaining size.
        if !fill.qty.is_positive() || fill.qty > order.spec.qty {
            return Err(Failure::new(
                "quantity",
                format!(
                    "fill {} for {} with {} open",
                    fill.qty, report.cloid, order.spec.qty
                ),
            ));
        }
        order.spec.qty -= fill.qty;
        order.filled += i128::from(fill.qty.as_e8());
        order.check_quantity()?;
        if order.spec.qty.is_zero() {
            self.live.remove(&report.cloid);
        }
        Ok(())
    }
}
