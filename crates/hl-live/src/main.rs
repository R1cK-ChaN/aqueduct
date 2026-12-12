//! Command line for one paper session.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    hl_live::paper_cli(&args)
}
