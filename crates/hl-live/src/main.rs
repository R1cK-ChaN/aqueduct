//! Command line for one paper session.

use std::process::ExitCode;

use hl_live::{LinkedStrategy, paper_cli};

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    paper_cli(&args, LinkedStrategy::fixed_spread())
}
