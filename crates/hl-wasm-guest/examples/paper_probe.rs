//! Loopback paper fixture for preserving fills and interrupting in-flight work.
#![cfg(target_arch = "wasm32")]

use hl_strategy::{Actions, BuiltStrategy, Context, Strategy, StrategyFactory};
use hl_types::{
    Event, InstrumentId, MarketEventKind, OrderSpec, Px, Qty, Side, TimeInForce, TimerId,
};

struct Factory;

hl_wasm_guest::export_strategy!(Factory);

impl StrategyFactory for Factory {
    const NAME: &'static str = "paper_probe";
    type Strategy = Probe;

    fn build(
        &self,
        instrument: InstrumentId,
        parameters: &[(String, String)],
    ) -> Result<BuiltStrategy<Probe>, String> {
        let [(key, mode)] = parameters else {
            return Err("expected mode".into());
        };
        if key != "mode" || !matches!(mode.as_str(), "panic" | "slow" | "fuel" | "seal") {
            return Err("unknown paper probe mode".into());
        }
        Ok(BuiltStrategy {
            strategy: Probe {
                instrument,
                mode: mode.clone(),
                placed: false,
            },
            parameters: parameters.to_vec(),
        })
    }
}

struct Probe {
    instrument: InstrumentId,
    mode: String,
    placed: bool,
}

impl Strategy for Probe {
    fn on_event(&mut self, ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        if matches!(event, Event::Timer(timer) if timer.id == TimerId(1234)) && self.mode == "slow"
        {
            // Each call fits within the event fuel limit. The chain outlasts
            // the shutdown grace without approaching the callback allowance.
            let mut data = vec![0_u8; 4 * 1024 * 1024];
            for byte in 0..8 {
                data.fill(byte);
                std::hint::black_box(&data);
            }
            actions.set_timer(ctx.now(), TimerId(1234));
            return;
        }
        let Event::Market(input) = event else { return };
        let MarketEventKind::Bbo(bbo) = &input.kind else {
            return;
        };
        if !self.placed {
            actions.place(OrderSpec {
                instrument: self.instrument,
                side: Side::Buy,
                px: Px::from_e8(9_900_000_000),
                qty: Qty::from_e8(100_000_000),
                tif: TimeInForce::Alo,
                reduce_only: false,
            });
            self.placed = true;
        } else if bbo
            .bid
            .is_some_and(|level| level.px == Px::from_e8(9_700_000_000))
        {
            actions.set_timer(ctx.now(), TimerId(1234));
            match self.mode.as_str() {
                "panic" => panic!("paper callback failed\nsecond line"),
                "slow" => {
                    // Fill a session buffer so the controlling test sees the
                    // chain armed before it probes the independent feed reader.
                    for id in 0..128 {
                        actions.set_timer(hl_types::Timestamp::from_nanos(i64::MAX), TimerId(id));
                    }
                }
                "fuel" => loop {
                    std::hint::spin_loop();
                },
                _ => {}
            }
        }
    }
}
