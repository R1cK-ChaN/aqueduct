//! Read raw recordings and verify offline strategy sessions with [`hl_run`].

use hl_run::pnl::PnlSummary;
use hl_run::session::{ManifestEntry, Session, SessionEnd, SessionStart};
use hl_run::{ReplayTrace, replay_with_session};
use hl_sim::SimGateway;
use hl_strategy::{Strategy, StrategyHost};

use crate::recording::Recording;
use crate::session::SessionError;

mod analyze;
mod cli;
mod market;
mod output;
mod pnl;
pub mod recording;
pub mod session;
mod summary;

pub use cli::run_cli;
pub use hl_run::build_identity;

/// Run the supplied components from raw-derived inputs and seal their session in memory.
/// The ledger includes only marks and delivered fills through the inclusive stop.
pub fn replay_session<S: Strategy>(
    recording: &Recording,
    start: &SessionStart,
    manifest: Vec<ManifestEntry>,
    host: &mut StrategyHost<S>,
    sim: &mut SimGateway,
) -> Result<(Session, ReplayTrace, PnlSummary), String> {
    let session = Session::new(start);
    replay_into_session(recording, start, session, manifest, host, sim, None)
        .map_err(|error| error.to_string())
}

fn replay_into_session<S: Strategy>(
    recording: &Recording,
    start: &SessionStart,
    mut session: Session,
    manifest: Vec<ManifestEntry>,
    host: &mut StrategyHost<S>,
    sim: &mut SimGateway,
    account: Option<&output::AccountOutput>,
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
    let pnl = pnl::summarize(start.instrument, recording, &trace, account)?;
    let end = session_end(recording, pnl, manifest, host.orders().len(), &trace)?;
    session.finish(&end);
    Ok((session, trace, pnl))
}

fn session_end(
    recording: &Recording,
    pnl: PnlSummary,
    manifest: Vec<ManifestEntry>,
    open_orders: usize,
    trace: &ReplayTrace,
) -> Result<SessionEnd, String> {
    Ok(SessionEnd {
        stop: recording.stop_time.ok_or("no complete recording header")?,
        last_raw: recording.last_position,
        manifest,
        pnl,
        open_orders,
        pending: trace.pending_at_end,
        late_print_misses: trace.late_print_misses,
    })
}
