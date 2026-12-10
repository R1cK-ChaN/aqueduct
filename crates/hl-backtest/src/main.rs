//! Run the shipped fixed-spread backtest command.

use std::process::ExitCode;

use hl_backtest::{LinkedStrategy, run_cli};

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    run_cli(&args, LinkedStrategy::fixed_spread())
}
