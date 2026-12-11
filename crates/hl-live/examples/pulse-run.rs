//! A statically linked timer strategy used by the driver integration tests.

use std::{env, process::ExitCode};

use hl_backtest::LinkedStrategy;
use hl_strategy::{Actions, BuiltStrategy, Context, Strategy, StrategyFactory};
use hl_types::{Event, InstrumentId, TimerId};

struct PulseFactory;
struct Pulse(Option<TimerId>);

impl StrategyFactory for PulseFactory {
    const NAME: &'static str = "pulse";
    type Strategy = Pulse;

    fn build(
        &self,
        _instrument: InstrumentId,
        parameters: &[(String, String)],
    ) -> Result<BuiltStrategy<Pulse>, String> {
        let [(key, value)] = parameters else {
            return Err("expected one timer_id parameter".into());
        };
        if key != "timer_id" {
            return Err(format!("unknown parameter {key}"));
        }
        let id = value
            .parse::<u64>()
            .map_err(|_| format!("timer_id must be an unsigned integer, got {value:?}"))?;
        Ok(BuiltStrategy {
            strategy: Pulse(Some(TimerId(id))),
            parameters: vec![("timer_id".into(), id.to_string())],
        })
    }
}

impl Strategy for Pulse {
    fn on_event(&mut self, ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        if matches!(event, Event::Market(_))
            && let Some(id) = self.0.take()
        {
            actions.set_timer(ctx.now(), id);
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let program = LinkedStrategy::external(PulseFactory);
    match args.first().and_then(|arg| arg.to_str()) {
        Some("run") => hl_backtest::run_cli(&args, program),
        Some("paper" | "check") => hl_live::paper_cli(&args, program),
        _ => {
            eprintln!("usage: pulse-run <run|paper|check> ...");
            ExitCode::from(2)
        }
    }
}
