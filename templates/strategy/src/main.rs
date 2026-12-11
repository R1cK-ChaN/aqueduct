use std::{env, process::ExitCode};

use hl_backtest::LinkedStrategy;
use quoter::TouchQuoteFactory;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let program = LinkedStrategy::external(TouchQuoteFactory);
    match args.first().and_then(|arg| arg.to_str()) {
        Some("run") => hl_backtest::run_cli(&args, program),
        Some("check" | "paper") => hl_live::paper_cli(&args, program),
        _ => {
            eprintln!("usage: quote-run <run|check|paper> ...");
            ExitCode::from(2)
        }
    }
}
