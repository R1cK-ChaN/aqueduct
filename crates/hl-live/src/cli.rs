//! Command line for one paper session.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use hl_recorder::Clock;
use hl_strategy::StrategyFactory;
use signal_hook::consts::{SIGINT, SIGTERM};

use crate::output::executable_sha256;
use crate::{LinkedStrategy, PaperClock, PaperConfig, run_session};

/// Runs `paper --config PATH` or validates the same settings offline with
/// `check --config PATH`. Pass all arguments after the executable name.
/// For an external factory, `paper` hashes the running executable on Linux
/// before opening a session. Use that same executable for `run --check-session`.
/// During paper trading, SIGINT and SIGTERM request a clean shutdown.
/// The call removes its shutdown flags on return. As with other
/// `signal-hook` registrations, the process-wide signal handlers stay installed.
pub fn paper_cli<F: StrategyFactory>(args: &[OsString], program: LinkedStrategy<F>) -> ExitCode {
    let [command, flag, path] = args else {
        return usage(program.is_external());
    };
    if (command != "paper" && command != "check") || flag != "--config" {
        return usage(program.is_external());
    }
    let run = || -> Result<(), Box<dyn std::error::Error>> {
        let (config, strategy) = PaperConfig::from_file_with(Path::new(path), &program)?;
        if command == "check" {
            config.load_rules()?;
            println!("paper config OK");
            return Ok(());
        }
        let digest = program.is_external().then(executable_sha256).transpose()?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let register =
            |signal| signal_hook::flag::register(signal, Arc::clone(&shutdown)).map(ShutdownSignal);
        let _signals = [register(SIGTERM)?, register(SIGINT)?];
        let dir = run_session(
            &config,
            strategy,
            digest.as_ref(),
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

fn usage(external: bool) -> ExitCode {
    let program = if external {
        "<your-program>"
    } else {
        "hl-live"
    };
    eprintln!("usage: {program} <paper|check> --config <file.toml>");
    ExitCode::from(2)
}

struct ShutdownSignal(signal_hook::SigId);

impl Drop for ShutdownSignal {
    fn drop(&mut self) {
        signal_hook::low_level::unregister(self.0);
    }
}
