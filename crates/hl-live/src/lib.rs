//! Capture one public feed and run a paper strategy against the simulator.
//!
//! RFC 0008 in `docs/rfc/0008-paper-trading.md` gives each raw input and its
//! strategy callback the same receipt history in paper and offline replay.
//! The socket reader stamps and enqueues under one admission lock. The
//! scheduler takes that lock to sample anchored monotonic time and detach
//! the prefix. It writes and converts the prefix outside the lock before
//! releasing any tied reports or timers.
//!
//! On shutdown the process finishes the shared driver at the raw shutdown
//! record, seals its recording, then publishes a checksummed session manifest.
//! The offline verifier is `hl-backtest run --check-session`.

mod admission;
mod cli;
mod config;
mod observe;
mod output;
mod scheduler;

#[cfg(test)]
mod midnight_tests;
#[cfg(test)]
mod scheduler_tests;

use std::cell::RefCell;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use hl_recorder::Clock;
use hl_run::IncrementalDriver;
use hl_run::recording::GapCause;
use hl_run::session::{Session, SessionStart, SessionStrategy};
use hl_sim::{MODEL_NAME, SimGateway};
use hl_strategy::{FixedSpreadFactory, Strategy, StrategyFactory, StrategyHost};

use admission::{Admission, AdmissionSink, PaperClock};
pub use cli::paper_cli;
pub use config::PaperConfig;
use observe::{Observation, Observed};
use output::{Capture, create_directory};
use scheduler::{Pacing, ProcessedRecord};

const TICK: Duration = Duration::from_secs(1);

// A scoped join can otherwise block forever if the scheduler unwinds while
// the source is still reading. The source checks this flag on every read tick.
struct StopReader<'a>(&'a AtomicBool);

impl Drop for StopReader<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Runs one new paper session until the supplied shutdown flag is set.
/// Returns its directory only after the raw files and session have been sealed.
pub fn run_paper(config: &PaperConfig, shutdown: &AtomicBool) -> io::Result<PathBuf> {
    run_paper_with_clock(
        config,
        shutdown,
        PaperClock::Real(Clock::start()),
        #[cfg(test)]
        |_| {},
    )
}

fn run_paper_with_clock(
    config: &PaperConfig,
    shutdown: &AtomicBool,
    clock: PaperClock,
    #[cfg(test)] inspect_trace: impl FnOnce(&hl_run::ReplayTrace),
) -> io::Result<PathBuf> {
    let built = FixedSpreadFactory
        .build(config.instrument, &config.strategy_parameters)
        .map_err(io::Error::other)?;
    run_session(
        config,
        built.strategy,
        SessionStrategy::BuiltIn,
        shutdown,
        clock,
        #[cfg(test)]
        inspect_trace,
    )
}

fn run_session<S: Strategy>(
    config: &PaperConfig,
    strategy: S,
    identity: SessionStrategy<'_>,
    shutdown: &AtomicBool,
    clock: PaperClock,
    #[cfg(test)] inspect_trace: impl FnOnce(&hl_run::ReplayTrace),
) -> io::Result<PathBuf> {
    run_session_with_source(
        config,
        strategy,
        identity,
        shutdown,
        clock,
        |sink| hl_recorder::run_source(0, &config.source, shutdown, sink),
        #[cfg(test)]
        inspect_trace,
    )
}

fn run_session_with_source<S: Strategy>(
    config: &PaperConfig,
    strategy: S,
    identity: SessionStrategy<'_>,
    shutdown: &AtomicBool,
    clock: PaperClock,
    source: impl FnOnce(&mut AdmissionSink) + Send,
    #[cfg(test)] inspect_trace: impl FnOnce(&hl_run::ReplayTrace),
) -> io::Result<PathBuf> {
    let (rules, book) = match config.load_rules().map_err(io::Error::other)? {
        Some(selected) => (selected.versions, Some(selected.book)),
        None => {
            eprintln!("hl-live: no grid check applied");
            (Vec::new(), None)
        }
    };
    let anchor = clock.start_wall_ns();
    let directory = create_directory(&config.out_dir, anchor)?;
    let build = hl_run::build_identity();
    let start = SessionStart {
        commit: build.commit,
        dirty: build.dirty,
        driver: "paper".into(),
        network: config.network,
        source: Some(config.source.name.clone()),
        coin: config.coin.clone(),
        instrument: config.instrument,
        process_start_wall_ns: Some(anchor),
        strategy_name: config.strategy_name.clone(),
        strategy_tag: 1,
        strategy: config.strategy_parameters.clone(),
        sim_model: MODEL_NAME.into(),
        sim: config.sim.parameters(),
        rules,
    };
    let mut capture = Capture::new(&directory, &config.source, config.zstd_level, &start)?;
    let mut session = Session::with_strategy(&start, identity);
    capture.append(session.take_lines())?;
    capture.tick(anchor)?;

    let admission = Arc::new(Admission::new(clock.clone(), config.queue_capacity));
    let mut sink = admission.sink();
    thread::scope(|scope| -> io::Result<()> {
        let reader = thread::Builder::new()
            .name("paper-source".into())
            .spawn_scoped(scope, move || source(&mut sink))?;
        let _stop = StopReader(shutdown);
        let observation = RefCell::new(Observation::default());
        let observed = Observed {
            strategy,
            clock: clock.clone(),
            sim: config.sim,
            observation: &observation,
        };
        let (mut host, mut gateway) = match book {
            Some(book) => (
                StrategyHost::with_rules(observed, start.strategy_tag, book.clone()),
                SimGateway::with_rules(config.sim, book),
            ),
            None => (
                StrategyHost::new(observed, start.strategy_tag),
                SimGateway::new(config.sim),
            ),
        };
        let mut driver = IncrementalDriver::for_paper(&mut host, &mut gateway, &mut session);
        let result = drive(
            config,
            &clock,
            &admission,
            &reader,
            &observation,
            &mut capture,
            &mut driver,
        );
        if result.is_err() {
            shutdown.store(true, Ordering::Relaxed);
        }
        let result = reader
            .join()
            .map_err(|_| io::Error::other("paper source panicked"))
            .and(result);
        // finish consumes the driver even if the inclusive stop fails. Dropping
        // the uncalled closure releases its session borrow on the earlier error path.
        let trace = result.and_then(|()| driver.finish(capture.stop()?).map_err(io::Error::other));
        let trace = match trace {
            Ok(trace) => trace,
            Err(error) => {
                let mut lines = session.take_lines();
                observation.borrow_mut().finish_minute();
                lines.extend(observation.borrow_mut().drain(None));
                capture.flush_prefix(lines)?;
                return Err(error);
            }
        };
        #[cfg(test)]
        inspect_trace(&trace);
        capture.append(session.take_lines())?;
        observation.borrow_mut().finish_minute();
        capture.append(observation.borrow_mut().drain(None))?;
        capture.seal(&mut session, trace, host.orders().len())
    })?;
    Ok(directory)
}

fn drive<S: Strategy>(
    config: &PaperConfig,
    clock: &PaperClock,
    admission: &Admission,
    reader: &thread::ScopedJoinHandle<'_, ()>,
    observation: &RefCell<Observation>,
    capture: &mut Capture<'_>,
    driver: &mut IncrementalDriver<'_, S>,
) -> io::Result<()> {
    let mut pacing = Pacing::new(clock.start_wall_ns());
    let mut last_tick = Instant::now();
    loop {
        // Read completion before the handoff. If the reader has exited,
        // this prefix must contain every remaining record, including shutdown.
        let finished = reader.is_finished();
        let prefix = admission.take_prefix()?;
        let stopped = pacing.process_records(prefix.records, driver, |driver, item| {
            let mut events = Vec::new();
            let origins = capture.record(&item, &mut events)?;
            let latest_input = events.last().map(|event| event.ts_local);
            let shutdown = origins
                .iter()
                .any(|origin| origin.gap_cause == Some(GapCause::Shutdown));
            observation.borrow_mut().admitted_mono_ns = item.record.recv_mono_ns;
            for (event, origin) in events.iter().zip(origins) {
                config.validate_event(event).map_err(io::Error::other)?;
                capture.capture_due_checkpoints(driver, event.ts_local)?;
                driver
                    .on_market_event_with_origin(event, &origin)
                    .map_err(|error| {
                        if matches!(error, hl_run::ReplayError::Sim(_)) {
                            io::Error::other(error.for_pair(config.network, &config.coin))
                        } else {
                            io::Error::other(error)
                        }
                    })?;
                capture.append(driver.take_session_lines())?;
                maintain(capture, clock, &mut last_tick)?;
            }
            maintain(capture, clock, &mut last_tick)?;
            Ok(ProcessedRecord {
                latest_input,
                shutdown,
            })
        })?;
        // Only a complete handoff can use its anchored clock to close a
        // quiet interval. A shutdown closes at the recorded stop instead.
        if !stopped {
            if finished {
                return Err(io::Error::other("source exited without a shutdown record"));
            }
            let sample = pacing.anchored(prefix.sample)?;
            capture.capture_due_checkpoints(driver, sample)?;
            pacing.close(driver, sample)?;
        }
        capture.append(driver.take_session_lines())?;
        capture.append(observation.borrow_mut().drain(pacing.closed_through()))?;
        if stopped {
            break;
        }
        maintain(capture, clock, &mut last_tick)?;
        let next = observation
            .borrow_mut()
            .next_wakeup(pacing.closed_through());
        // This outside-lock sample is used only to shorten a sleep after
        // processing. The next handoff always takes a fresh closure sample.
        let wait =
            pacing.wait_duration(clock.now(), next, TICK.saturating_sub(last_tick.elapsed()))?;
        admission.wait(wait)?;
    }
    Ok(())
}

fn maintain(
    capture: &mut Capture<'_>,
    clock: &PaperClock,
    last_tick: &mut Instant,
) -> io::Result<()> {
    if last_tick.elapsed() >= TICK {
        capture.tick(clock.now().wall_ns)?;
        *last_tick = Instant::now();
    }
    Ok(())
}
