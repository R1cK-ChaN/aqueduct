//! Read raw recordings and verify offline strategy sessions with [`hl_run`].

use hl_run::pnl::{PnlSummary, summarize};
use hl_run::session::{ManifestEntry, Session, SessionEnd, SessionStart};
use hl_run::{ReplayTrace, replay_with_session};
use hl_sim::SimGateway;
use hl_strategy::{Strategy, StrategyHost};

use crate::recording::Recording;
use crate::session::SessionError;

mod cli;
mod output;
mod pnl;
pub mod recording;
pub mod session;
mod summary;

pub use cli::run_cli;
pub use hl_run::{LinkedStrategy, build_identity};

/// Hashes the executable that contains the linked factory and drivers.
fn executable_sha256() -> Result<hl_run::session::BinarySha256, String> {
    if !cfg!(target_os = "linux") {
        return Err("binary_sha256 unavailable: hashing /proc/self/exe requires Linux".into());
    }
    let (hash, _) = recording::sha256_file_stamped(std::path::Path::new("/proc/self/exe"), None)
        .map_err(|error| format!("binary_sha256 unavailable for /proc/self/exe: {error}"))?;
    hl_run::session::BinarySha256::parse(&hash).ok_or_else(|| "invalid binary_sha256".into())
}

/// Run the supplied components from raw-derived inputs and seal their session in memory.
/// The ledger includes only marks and delivered fills through the inclusive stop.
pub fn replay_session<S: Strategy>(
    recording: &Recording,
    start: &SessionStart,
    manifest: Vec<ManifestEntry>,
    host: &mut StrategyHost<S>,
    sim: &mut SimGateway,
) -> Result<(Session, ReplayTrace, PnlSummary), String> {
    replay_into_session(recording, start, Session::new(start), manifest, host, sim)
        .map_err(|error| error.to_string())
}

fn replay_into_session<S: Strategy>(
    recording: &Recording,
    start: &SessionStart,
    mut session: Session,
    manifest: Vec<ManifestEntry>,
    host: &mut StrategyHost<S>,
    sim: &mut SimGateway,
) -> Result<(Session, ReplayTrace, PnlSummary), SessionError> {
    let stop = recording
        .stop_time
        .ok_or_else(|| "no complete recording header".to_owned())?;
    let trace = replay_with_session(
        host,
        sim,
        &recording.events,
        &recording.origins,
        stop,
        &mut session,
    )
    .map_err(|error| match error {
        hl_run::ReplayError::Sim(_) => {
            SessionError::from(error.for_pair(start.network, &start.coin))
        }
        _ => SessionError::from(error),
    })?;
    let end = session_end(recording, start, manifest, host.orders().len(), &trace)?;
    let pnl = end.pnl;
    session.finish(&end);
    Ok((session, trace, pnl))
}

fn session_end(
    recording: &Recording,
    start: &SessionStart,
    manifest: Vec<ManifestEntry>,
    open_orders: usize,
    trace: &ReplayTrace,
) -> Result<SessionEnd, String> {
    Ok(SessionEnd {
        stop: recording.stop_time.ok_or("no complete recording header")?,
        last_raw: recording.last_position,
        manifest,
        pnl: summarize(start.instrument, &recording.events, &trace.order_events)?,
        open_orders,
        pending: trace.pending_at_end,
        late_print_misses: trace.late_print_misses,
    })
}
