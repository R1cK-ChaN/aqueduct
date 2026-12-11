//! Test fixture for observing the guest's current rule and live order state.
#![cfg(target_arch = "wasm32")]

use hl_strategy::{Actions, BuiltStrategy, Context, Strategy, StrategyFactory};
use hl_types::{
    ClientOrderId, Event, InstrumentId, OrderEventKind, OrderSpec, OrderState, Px, Qty, Side,
    TimeInForce, TimerId, Timestamp,
};

struct Factory;

hl_wasm_guest::export_strategy!(Factory);

impl StrategyFactory for Factory {
    const NAME: &'static str = "state_probe";
    type Strategy = Probe;

    fn build(
        &self,
        instrument: InstrumentId,
        parameters: &[(String, String)],
    ) -> Result<BuiltStrategy<Probe>, String> {
        let invalid_suffix = match parameters {
            [] => false,
            [(key, value)] if key == "invalid_suffix" && value == "true" => true,
            _ => return Err("invalid state probe parameters".into()),
        };
        Ok(BuiltStrategy {
            strategy: Probe {
                instrument,
                cloid: None,
                invalid_suffix,
            },
            parameters: parameters.to_vec(),
        })
    }
}

struct Probe {
    instrument: InstrumentId,
    cloid: Option<ClientOrderId>,
    invalid_suffix: bool,
}

impl Strategy for Probe {
    fn on_event(&mut self, ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        // Only the build instrument's rule can be present in the guest.
        assert!(
            ctx.rules(InstrumentId::new(self.instrument.get() + 1))
                .is_none()
        );
        let version = ctx.rules(self.instrument);
        actions.set_timer(
            version.map_or(Timestamp::EPOCH, |v| v.effective_from()),
            TimerId(version.map_or(0, |v| v.asset_id())),
        );
        actions.set_timer(
            ctx.now(),
            TimerId(version.map_or(0, |v| u64::from(v.sz_decimals()) + 1)),
        );

        let order = self.cloid.and_then(|cloid| ctx.orders().get(cloid));
        let state = match order.map(|o| o.state) {
            None => 0,
            Some(OrderState::PendingNew) => 1,
            Some(OrderState::Open) => 2,
            Some(OrderState::PartiallyFilled) => 3,
            Some(OrderState::PendingModify) => 4,
            Some(OrderState::PendingCancel) => 5,
        };
        for observation in [
            state,
            order.and_then(|o| o.oid).map_or(0, |id| id.0),
            order.map_or(0, |o| o.open_qty.as_e8() as u64),
            order.map_or(0, |o| o.filled_qty.as_e8() as u64),
        ] {
            actions.set_timer(ctx.now(), TimerId(observation));
        }

        match (self.cloid, event) {
            (None, Event::Market(_)) => {
                let cloid = actions.place(OrderSpec {
                    instrument: self.instrument,
                    side: Side::Buy,
                    px: Px::from_e8(100),
                    qty: Qty::from_e8(5),
                    tif: TimeInForce::Alo,
                    reduce_only: false,
                });
                if self.invalid_suffix {
                    actions.cancel(self.instrument, ClientOrderId::from_u128(0));
                    return;
                }
                // Both targets belong to a placement earlier in this reply.
                actions.modify(self.instrument, cloid, Px::from_e8(101), Qty::from_e8(3));
                actions.modify(self.instrument, cloid, Px::from_e8(102), Qty::from_e8(4));
                self.cloid = Some(cloid);
            }
            (Some(cloid), Event::Order(report))
                if matches!(report.kind, OrderEventKind::Filled(_)) =>
            {
                // Two outstanding cancels, including after terminal removal.
                actions.cancel(self.instrument, cloid);
                actions.cancel(self.instrument, cloid);
            }
            _ => {}
        }
    }
}
