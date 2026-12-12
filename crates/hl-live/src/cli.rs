//! Command line for one paper session.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use hl_recorder::Clock;
use hl_run::session::SessionStrategy;
use hl_strategy::Strategy;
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
    let run = || -> io::Result<()> {
        let mut config = PaperConfig::read(Path::new(path))?;
        let check = command == "check";
        #[cfg(feature = "strategy-module")]
        if config.strategy_module.is_some() && !program.is_external() {
            return std::thread::Builder::new()
                .name("paper-wasm".into())
                .stack_size(8 << 20)
                .spawn(move || module_command(config, check))?
                .join()
                .map_err(|_| io::Error::other("paper module thread panicked"))?;
        }
        let strategy = config.build_linked(&program).map_err(io::Error::other)?;
        if check {
            config.load_rules().map_err(io::Error::other)?;
            println!("paper config OK");
            return Ok(());
        }
        let digest = program.is_external().then(executable_sha256).transpose()?;
        with_shutdown(|shutdown| {
            paper(
                &config,
                strategy,
                digest
                    .as_ref()
                    .map_or(SessionStrategy::BuiltIn, SessionStrategy::Linked),
                shutdown,
            )
        })
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let cause = error.get_ref();
            let strategy_failure = matches!(
                cause.and_then(|e| e.downcast_ref::<hl_run::ReplayError>()),
                Some(hl_run::ReplayError::Strategy(_))
            );
            #[cfg(feature = "strategy-module")]
            let strategy_failure = strategy_failure
                || matches!(
                    cause.and_then(|e| e.downcast_ref::<hl_wasm_host::ModuleError>()),
                    Some(hl_wasm_host::ModuleError::Strategy(_))
                );
            if strategy_failure {
                eprintln!("{error}");
                ExitCode::from(3)
            } else {
                eprintln!("hl-live: {error}");
                ExitCode::FAILURE
            }
        }
    }
}

fn paper<S: Strategy>(
    config: &PaperConfig,
    strategy: S,
    identity: SessionStrategy<'_>,
    shutdown: &AtomicBool,
) -> io::Result<()> {
    let dir = run_session(
        config,
        strategy,
        identity,
        shutdown,
        PaperClock::Real(Clock::start()),
        #[cfg(test)]
        |_| {},
    )?;
    println!("{}", dir.join("session.jsonl").display());
    Ok(())
}

fn with_shutdown(run: impl FnOnce(&AtomicBool) -> io::Result<()>) -> io::Result<()> {
    let shutdown = Arc::new(AtomicBool::new(false));
    let register =
        |signal| signal_hook::flag::register(signal, Arc::clone(&shutdown)).map(ShutdownSignal);
    let _signals = [register(SIGTERM)?, register(SIGINT)?];
    run(&shutdown)
}

#[cfg(feature = "strategy-module")]
fn module_command(mut config: PaperConfig, check: bool) -> io::Result<()> {
    let strategy = config.build_module()?;
    let identity = strategy.identity().clone();
    if check {
        config.load_rules().map_err(io::Error::other)?;
        println!("paper config OK");
        println!("module_sha256 {}", identity.module_sha256.as_str());
        return Ok(());
    }
    eprintln!("hl-live: module_sha256 {}", identity.module_sha256.as_str());
    with_shutdown(|shutdown| {
        let interrupt = strategy.interrupt_handle();
        std::thread::scope(|scope| {
            // Dropping the sender also wakes the watchdog on normal exit or unwind.
            let (done, wait) = std::sync::mpsc::channel::<()>();
            std::thread::Builder::new()
                .name("paper-shutdown".into())
                .spawn_scoped(scope, move || {
                    use std::sync::atomic::Ordering;
                    use std::sync::mpsc::RecvTimeoutError::Timeout;
                    use std::time::Duration;
                    while !shutdown.load(Ordering::Relaxed) {
                        if wait.recv_timeout(Duration::from_millis(50)) != Err(Timeout) {
                            return;
                        }
                    }
                    if wait.recv_timeout(Duration::from_secs(1)) == Err(Timeout) {
                        interrupt.interrupt();
                    }
                })?;
            let result = paper(
                &config,
                strategy,
                SessionStrategy::Module(&identity),
                shutdown,
            );
            drop(done);
            result
        })
    })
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
