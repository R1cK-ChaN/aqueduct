//! Run a recording backtest or check a saved session.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    hl_backtest::run_cli(&args)
}
