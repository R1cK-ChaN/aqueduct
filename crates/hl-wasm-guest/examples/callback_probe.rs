//! Finite SDK fixtures for the core-v1 callback allowance.
#![cfg(target_arch = "wasm32")]

use hl_strategy::{Actions, BuiltStrategy, Context, Strategy, StrategyFactory};
use hl_types::{
    Event, InstrumentId, OrderEventKind, OrderSpec, Px, Qty, Side, TimeInForce, TimerId, Timestamp,
};
use hl_wasm_wire::MAX_REQUESTS;

struct Factory;

hl_wasm_guest::export_strategy!(Factory);

#[derive(Clone, Copy)]
enum Case {
    Timer { interval_ns: i64 },
    Rejections,
    MaximumBatch,
}

struct Probe {
    case: Case,
    instrument: InstrumentId,
    warmup_left: usize,
    requests: usize,
}

impl StrategyFactory for Factory {
    const NAME: &'static str = "callback_probe";
    type Strategy = Probe;

    fn build(
        &self,
        instrument: InstrumentId,
        parameters: &[(String, String)],
    ) -> Result<BuiltStrategy<Probe>, String> {
        let [(key, value)] = parameters else {
            return Err("expected a case".into());
        };
        if key != "case" {
            return Err("expected a case".into());
        }
        let case = match value.as_str() {
            "now" => Case::Timer { interval_ns: 0 },
            "next_ns" => Case::Timer { interval_ns: 1 },
            "past" => Case::Timer { interval_ns: -1 },
            "next_ms" => Case::Timer {
                interval_ns: 1_000_000,
            },
            "rejections" => Case::Rejections,
            "maximum_batch" => Case::MaximumBatch,
            _ => return Err("unknown case".into()),
        };
        Ok(BuiltStrategy {
            strategy: Probe {
                case,
                instrument,
                // The finite chain starts with just two callbacks left in the bucket.
                warmup_left: if matches!(case, Case::MaximumBatch) {
                    0
                } else {
                    99_998
                },
                requests: 0,
            },
            parameters: parameters.to_vec(),
        })
    }
}

impl Probe {
    fn place(&mut self, actions: &mut Actions, count: usize) {
        for _ in 0..count {
            actions.place(OrderSpec {
                instrument: self.instrument,
                side: Side::Buy,
                px: Px::from_e8(100_000_000),
                qty: Qty::ZERO,
                tif: TimeInForce::Alo,
                reduce_only: false,
            });
        }
        self.requests += count;
    }
}

impl Strategy for Probe {
    fn on_event(&mut self, ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        let market = matches!(event, Event::Market(_));
        if market && self.warmup_left > 0 {
            let count = self.warmup_left.min(MAX_REQUESTS);
            for _ in 0..count {
                actions.set_timer(ctx.now(), TimerId(0));
            }
            self.warmup_left -= count;
            return;
        }

        let start = market && self.requests == 0;
        let timer = matches!(event, Event::Timer(t) if t.id == TimerId(1));
        let rejected =
            matches!(event, Event::Order(r) if matches!(r.kind, OrderEventKind::Rejected { .. }));
        match self.case {
            Case::Timer { interval_ns } if (start || timer) && self.requests < 3 => {
                let deadline = Timestamp::from_nanos(ctx.now().as_nanos() + interval_ns);
                actions.set_timer(deadline, TimerId(1));
                self.requests += 1;
            }
            Case::Rejections if start => self.place(actions, 12),
            Case::Rejections if rejected && self.requests < 23 => self.place(actions, 1),
            Case::MaximumBatch if start => self.place(actions, MAX_REQUESTS),
            _ => {}
        }
    }
}
