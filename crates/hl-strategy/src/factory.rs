//! Deterministic construction of a strategy from its session parameters.

use hl_types::InstrumentId;

use crate::Strategy;

/// A fresh strategy and the parameters needed to reproduce its initial state.
#[derive(Debug)]
pub struct BuiltStrategy<S> {
    /// Strategy ready for its first event.
    pub strategy: S,
    /// Every effective setting, including defaults, in canonical order and spelling.
    pub parameters: Vec<(String, String)>,
}

/// Constructs one named strategy for a run or an offline session check.
pub trait StrategyFactory {
    /// Stable, case-sensitive name used in the session start row.
    const NAME: &'static str;
    /// Strategy delivered to the host.
    type Strategy: Strategy;

    /// Builds fresh initial state for the instrument from pairs in any order.
    /// Reject duplicate or unknown keys, malformed values and missing required
    /// settings. Rebuilding from the returned parameters must reproduce both
    /// the initial state and the exact parameter sequence.
    fn build(
        &self,
        instrument: InstrumentId,
        parameters: &[(String, String)],
    ) -> Result<BuiltStrategy<Self::Strategy>, String>;
}
