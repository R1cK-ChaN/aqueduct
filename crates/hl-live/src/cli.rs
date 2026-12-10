//! Command line for one paper session.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use hl_recorder::Clock;
use hl_strategy::StrategyFactory;
use signal_hook::consts::{SIGINT, SIGTERM};

use crate::{LinkedStrategy, PaperClock, PaperConfig, run_session};

/// Runs `paper --config PATH` or validates the same settings offline with
/// `check --config PATH`. Pass all arguments after the executable name.
/// During paper trading, SIGINT and SIGTERM request a clean shutdown.
/// The call removes its shutdown flags on return. As with other
/// `signal-hook` registrations, the process-wide signal handlers stay installed.
pub fn paper_cli<F: StrategyFactory>(args: &[OsString], program: LinkedStrategy<F>) -> ExitCode {
    let [command, flag, path] = args else {
        return usage();
    };
    if (command != "paper" && command != "check") || flag != "--config" {
        return usage();
    }
    let run = || -> Result<(), Box<dyn std::error::Error>> {
        let (config, strategy) = PaperConfig::from_file_with(Path::new(path), &program)?;
        if command == "check" {
            config.load_rules()?;
            println!("paper config OK");
            return Ok(());
        }
        let shutdown = Arc::new(AtomicBool::new(false));
        let register =
            |signal| signal_hook::flag::register(signal, Arc::clone(&shutdown)).map(ShutdownSignal);
        let _signals = [register(SIGTERM)?, register(SIGINT)?];
        let dir = run_session(
            &config,
            strategy,
            &shutdown,
            PaperClock::Real(Clock::start()),
            #[cfg(test)]
            |_| {},
        )?;
        println!("{}", dir.join("session.jsonl").display());
        Ok(())
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("hl-live: {error}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("usage: hl-live <paper|check> --config <file.toml>");
    ExitCode::from(2)
}

struct ShutdownSignal(signal_hook::SigId);

impl Drop for ShutdownSignal {
    fn drop(&mut self) {
        signal_hook::low_level::unregister(self.0);
    }
}
