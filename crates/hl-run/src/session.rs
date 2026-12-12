//! Deterministic session rows produced as the shared driver processes work.
//!
//! The format is specified in `docs/session-file.md`. This module encodes
//! lines in memory. The caller owns their storage and the input-file hashes.

use std::fmt::Display;
use std::io::Write;

use hl_codec::hyperliquid::Network;
use hl_rules::{RuleBook, RuleError, RuleHistory, RuleVersion};
use hl_sim::LatePrintMisses;
use hl_types::{
    CancelReason, InstrumentId, Liquidity, OrderAction, OrderEvent, OrderEventKind, RejectReason,
    Side, TimeInForce, TimerId, Timestamp,
};
use serde_json::{Value, json};

use crate::PendingAtEnd;
use crate::pnl::PnlSummary;
use crate::recording::{EventOrigin, RawPosition};

/// SHA-256 of a strategy artifact, in canonical session-file spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinarySha256(String);

impl BinarySha256 {
    /// Accepts exactly 64 lowercase hexadecimal digits.
    pub fn parse(hex: &str) -> Option<Self> {
        let valid = hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        valid.then(|| Self(hex.to_owned()))
    }

    /// The digest as lowercase hexadecimal text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Identity of the module and execution policy that produced a v5 session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleIdentity {
    /// Digest of the exact bytes supplied to the compiler.
    pub module_sha256: BinarySha256,
    /// Wire ABI version.
    pub module_abi: u32,
    /// Named set of WebAssembly features, limits and callback allowances.
    pub wasm_profile: &'static str,
    /// Pinned runtime version.
    pub wasmtime_version: &'static str,
    /// Compiler target of the running engine.
    pub runtime_target: &'static str,
    /// Fuel shared by instantiation and build.
    pub build_fuel: u64,
    /// Fuel shared by all guest calls for one event.
    pub event_fuel: u64,
    /// Maximum size of the module's linear memory in bytes.
    pub memory_bytes: usize,
}

impl ModuleIdentity {
    /// Fields in canonical start-row and checker mismatch order.
    pub fn fields(&self) -> [(&'static str, Value); 8] {
        [
            ("module_sha256", json!(self.module_sha256.as_str())),
            ("module_abi", json!(self.module_abi)),
            ("wasm_profile", json!(self.wasm_profile)),
            ("wasmtime_version", json!(self.wasmtime_version)),
            ("runtime_target", json!(self.runtime_target)),
            ("build_fuel", json!(self.build_fuel)),
            ("event_fuel", json!(self.event_fuel)),
            ("memory_bytes", json!(self.memory_bytes)),
        ]
    }
}

/// Strategy identity that selects the canonical start layout.
#[derive(Debug, Clone, Copy)]
pub enum SessionStrategy<'a> {
    /// A built-in strategy (v1 or v2).
    BuiltIn,
    /// An engine-hosted module (v5).
    Module(&'a ModuleIdentity),
}

/// Run identity, component parameters and dated rules for the selected instrument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStart {
    /// Full commit hash of the Aqueduct build, or `unknown`.
    pub commit: String,
    /// Whether tracked files differed from that commit at build time.
    pub dirty: bool,
    /// Driver name, either `backtest` or `paper`.
    pub driver: String,
    /// Network used for instrument identity.
    pub network: Network,
    /// Recorder source for paper, absent for an ordinary backtest.
    pub source: Option<String>,
    /// Venue coin name.
    pub coin: String,
    /// Stable internal instrument identity.
    pub instrument: InstrumentId,
    /// Paper process anchor in epoch nanoseconds, absent for backtest.
    pub process_start_wall_ns: Option<i64>,
    /// Name used by the caller to construct the strategy.
    pub strategy_name: String,
    /// Byte stored in generated client order identifiers.
    pub strategy_tag: u8,
    /// Strategy-owned parameters in their declared order.
    pub strategy: Vec<(String, String)>,
    /// Name used by the caller to construct the simulator.
    pub sim_model: String,
    /// Simulator-owned parameters in their declared order.
    pub sim: Vec<(String, String)>,
    /// This instrument's rule versions in increasing start order. Empty for a run without rules.
    pub rules: Vec<RuleVersion>,
}

impl SessionStart {
    /// Builds the instrument's rule book, returning `None` when the run has no rules.
    pub fn rule_book(&self) -> Result<Option<RuleBook>, RuleError> {
        if self.rules.is_empty() {
            return Ok(None);
        }
        let history = RuleHistory::new(self.rules.clone())?;
        let mut book = RuleBook::new();
        book.insert(self.instrument, history)?;
        Ok(Some(book))
    }
}

/// One sealed raw file in input order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    /// Absolute path or path relative to the session's directory.
    pub path: String,
    /// Recorder sequence, absent for a legacy file.
    pub file_seq: Option<u64>,
    /// SHA-256 of the file's stored bytes as lowercase hexadecimal.
    pub sha256: String,
}

/// Driver state after all work strictly before a checkpoint cutoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointBoundary {
    /// Exclusive cutoff in epoch nanoseconds.
    pub cutoff: Timestamp,
    /// Sequence of the last work row before the cutoff, if any.
    pub last_seq: Option<u64>,
    /// Superseded quantity claimed by prints received before the cutoff.
    pub late_print_misses: LatePrintMisses,
}

/// The first representable UTC midnight strictly after the given timestamp.
pub fn next_utc_midnight(after: Timestamp) -> Option<Timestamp> {
    const DAY_NS: i64 = 86_400_000_000_000;
    let nanos = after.as_nanos();
    nanos
        .checked_add(DAY_NS - nanos.rem_euclid(DAY_NS))
        .map(Timestamp::from_nanos)
}

/// Encodes a captured boundary once the raw files through its extent have sealed.
pub fn checkpoint_line(
    boundary: CheckpointBoundary,
    last_raw: Option<RawPosition>,
    manifest: &[ManifestEntry],
) -> String {
    let mut row = Json::row("checkpoint");
    row.quoted("cutoff_ns", boundary.cutoff.as_nanos());
    row.optional("last_seq", boundary.last_seq);
    raw_extent(&mut row, last_raw, manifest);
    row.misses(boundary.late_print_misses);
    row.line()
}

/// Final account, raw extent and outstanding work at an inclusive stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEnd {
    /// Inclusive logical stop in epoch nanoseconds.
    pub stop: Timestamp,
    /// Final complete raw record, absent when there was no input file.
    pub last_raw: Option<RawPosition>,
    /// Input files in replay order.
    pub manifest: Vec<ManifestEntry>,
    /// Account computed by the shared accounting adapter.
    pub pnl: PnlSummary,
    /// Number of orders retained in the strategy host's local order table.
    pub open_orders: usize,
    /// Work left after processing the stop.
    pub pending: PendingAtEnd,
    /// Late prints allocated only to superseded versions.
    pub late_print_misses: LatePrintMisses,
}

/// Encoded session lines, with one sequence shared by all driver work.
///
/// Each line includes its terminating newline. An incremental caller can
/// drain lines after callbacks without resetting the sequence.
#[derive(Debug)]
pub struct Session {
    lines: Vec<String>,
    next_seq: u64,
}

impl Session {
    /// Encodes a version-two `start` row when the run has rules, or version one otherwise.
    pub fn new(start: &SessionStart) -> Self {
        Self::with_strategy(start, SessionStrategy::BuiltIn)
    }

    /// Encodes a v5 start using the identity derived by the engine.
    pub fn with_module(start: &SessionStart, identity: &ModuleIdentity) -> Self {
        Self::with_strategy(start, SessionStrategy::Module(identity))
    }

    /// Starts the session with the selected strategy identity.
    pub fn with_strategy(start: &SessionStart, strategy: SessionStrategy<'_>) -> Self {
        let mut row = Json::row("start");
        let schema_version = match strategy {
            SessionStrategy::BuiltIn if start.rules.is_empty() => 1,
            SessionStrategy::BuiltIn => 2,
            SessionStrategy::Module(_) => 5,
        };
        row.raw("schema_version", schema_version);
        row.text("commit", &start.commit);
        row.raw("dirty", start.dirty);
        if let SessionStrategy::Module(identity) = strategy {
            row.text("module_sha256", identity.module_sha256.as_str());
            row.raw("module_abi", identity.module_abi);
            row.text("wasm_profile", identity.wasm_profile);
            row.text("wasmtime_version", identity.wasmtime_version);
            row.text("runtime_target", identity.runtime_target);
            row.raw("build_fuel", identity.build_fuel);
            row.raw("event_fuel", identity.event_fuel);
            row.raw("memory_bytes", identity.memory_bytes);
        }
        row.text("driver", &start.driver);
        row.text("network", start.network.short_name());
        match &start.source {
            Some(source) => row.text("source", source),
            None => row.raw("source", "null"),
        }
        row.text("coin", &start.coin);
        row.quoted("instrument", start.instrument);
        row.optional("process_start_wall_ns", start.process_start_wall_ns);
        row.text("strategy_name", &start.strategy_name);
        row.quoted("strategy_tag", start.strategy_tag);
        row.key("strategy")
            .object(|object| object.parameters(&start.strategy));
        row.key("sim").object(|sim| {
            sim.text("model", &start.sim_model);
            sim.parameters(&start.sim);
        });
        if schema_version != 1 {
            row.key("rules").objects(&start.rules, rule_version);
        }
        Self {
            lines: vec![row.line()],
            next_seq: 0,
        }
    }

    /// Encoded lines that have not been drained.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Takes encoded lines while preserving the next decision sequence.
    pub fn take_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lines)
    }

    pub(crate) fn last_seq(&self) -> Option<u64> {
        self.next_seq.checked_sub(1)
    }

    /// Appends the footer after the driver and accounting adapter finish.
    pub fn finish(&mut self, end: &SessionEnd) {
        let mut row = Json::row("end");
        row.quoted("stop_ns", end.stop.as_nanos());
        raw_extent(&mut row, end.last_raw, &end.manifest);
        row.key("pnl").object(|object| account(object, &end.pnl));
        row.raw("open_orders", end.open_orders);
        row.raw("pending_actions", end.pending.actions);
        row.raw("undelivered_reports", end.pending.reports);
        row.raw("outstanding_timers", end.pending.timers);
        row.misses(end.late_print_misses);
        self.lines.push(row.line());
    }

    fn decision(&mut self, kind: &str) -> Json {
        let mut row = Json::row(kind);
        row.quoted("seq", self.next_seq);
        self.next_seq += 1;
        row
    }

    pub(crate) fn action(&mut self, now: Timestamp, action: &OrderAction) {
        let mut row = self.decision("action");
        row.quoted("ts_local_ns", now.as_nanos());
        match action {
            OrderAction::Place { cloid, order } => {
                row.text("variant", "place");
                row.quoted("instrument", order.instrument);
                row.quoted("cloid", cloid);
                row.text("side", side(order.side));
                row.quoted("px", order.px);
                row.quoted("qty", order.qty);
                row.text(
                    "tif",
                    match order.tif {
                        TimeInForce::Alo => "alo",
                        TimeInForce::Gtc => "gtc",
                        TimeInForce::Ioc => "ioc",
                    },
                );
                row.raw("reduce_only", order.reduce_only);
            }
            OrderAction::Modify {
                instrument,
                cloid,
                px,
                qty,
            } => {
                row.text("variant", "modify");
                row.quoted("instrument", instrument);
                row.quoted("cloid", cloid);
                row.quoted("px", px);
                row.quoted("qty", qty);
            }
            OrderAction::Cancel { instrument, cloid } => {
                row.text("variant", "cancel");
                row.quoted("instrument", instrument);
                row.quoted("cloid", cloid);
            }
            OrderAction::CancelAll { instrument } => {
                row.text("variant", "cancel_all");
                row.optional("instrument", *instrument);
            }
        }
        self.lines.push(row.line());
    }

    pub(crate) fn report(&mut self, report: &OrderEvent) {
        let mut row = self.decision("report");
        row.quoted("ts_local_ns", report.ts_local.as_nanos());
        row.quoted("ts_exch_ns", report.ts_exch.as_nanos());
        row.quoted("instrument", report.instrument);
        row.quoted("cloid", report.cloid);
        match report.kind {
            OrderEventKind::Accepted { oid } => {
                row.text("variant", "accepted");
                row.quoted("oid", oid.0);
            }
            OrderEventKind::Rejected { reason } => {
                row.text("variant", "rejected");
                row.text("reason", reject_reason(reason));
            }
            OrderEventKind::Filled(fill) => {
                row.text("variant", "filled");
                row.quoted("tid", fill.tid.0);
                row.quoted("oid", fill.oid.0);
                row.text("side", side(fill.side));
                row.quoted("px", fill.px);
                row.quoted("qty", fill.qty);
                row.text(
                    "liquidity",
                    match fill.liquidity {
                        Liquidity::Maker => "maker",
                        Liquidity::Taker => "taker",
                    },
                );
                row.quoted("fee", fill.fee);
            }
            OrderEventKind::Modified { px, qty } => {
                row.text("variant", "modified");
                row.quoted("px", px);
                row.quoted("qty", qty);
            }
            OrderEventKind::ModifyRejected { reason } => {
                row.text("variant", "modify_rejected");
                row.text("reason", reject_reason(reason));
            }
            OrderEventKind::Canceled { reason } => {
                row.text("variant", "canceled");
                row.text(
                    "reason",
                    match reason {
                        CancelReason::Requested => "requested",
                        CancelReason::Venue => "venue",
                    },
                );
            }
            OrderEventKind::CancelRejected { reason } => {
                row.text("variant", "cancel_rejected");
                row.text("reason", reject_reason(reason));
            }
        }
        self.lines.push(row.line());
    }

    pub(crate) fn gap(&mut self, instrument: InstrumentId, now: Timestamp, origin: EventOrigin) {
        let mut row = self.decision("gap");
        row.text(
            "cause",
            origin
                .gap_cause
                .expect("driver validated gap origin")
                .as_str(),
        );
        row.quoted("instrument", instrument);
        row.quoted("ts_local_ns", now.as_nanos());
        row.key("raw").position(origin.position);
        self.lines.push(row.line());
    }

    pub(crate) fn timer_set(
        &mut self,
        id: TimerId,
        now: Timestamp,
        deadline: Timestamp,
        registration_order: u64,
    ) {
        let mut row = self.decision("timer_set");
        row.quoted("timer_id", id.0);
        row.quoted("ts_local_ns", now.as_nanos());
        row.quoted("deadline_ns", deadline.as_nanos());
        row.quoted("registration_order", registration_order);
        self.lines.push(row.line());
    }

    pub(crate) fn timer_fired(&mut self, id: TimerId, now: Timestamp) {
        let mut row = self.decision("timer_fired");
        row.quoted("timer_id", id.0);
        row.quoted("ts_local_ns", now.as_nanos());
        self.lines.push(row.line());
    }
}

fn side(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

fn reject_reason(reason: RejectReason) -> &'static str {
    match reason {
        RejectReason::WouldCross => "would_cross",
        RejectReason::BelowMinNotional => "below_min_notional",
        RejectReason::InvalidOrder => "invalid_order",
        RejectReason::DuplicateClientOrderId => "duplicate_client_order_id",
        RejectReason::UnknownOrder => "unknown_order",
        RejectReason::Unsupported => "unsupported",
    }
}

/// Encodes the ordered rule versions for both the session start and the backtest summary.
pub fn rules_json(versions: &[RuleVersion]) -> String {
    let mut json = Json::default();
    json.objects(versions, rule_version);
    json.finish()
}

/// Encodes strategy parameters in the factory's declared order for sessions and summaries.
pub fn strategy_json(parameters: &[(String, String)]) -> String {
    let mut json = Json::default();
    json.object(|object| object.parameters(parameters));
    json.finish()
}

fn rule_version(object: &mut Json, version: &RuleVersion) {
    object.quoted("effective_from", version.effective_from().as_nanos());
    object.raw("sz_decimals", version.sz_decimals());
    object.quoted("asset_id", version.asset_id());
}

fn raw_extent(row: &mut Json, last_raw: Option<RawPosition>, manifest: &[ManifestEntry]) {
    match last_raw {
        Some(position) => row.key("last_raw").position(position),
        None => row.raw("last_raw", "null"),
    }
    row.key("manifest").objects(manifest, |object, file| {
        object.text("path", &file.path);
        object.optional("file_seq", file.file_seq);
        object.text("sha256", &file.sha256);
    });
}

fn account(object: &mut Json, pnl: &PnlSummary) {
    object.raw("excluded", r#"["funding"]"#);
    object.quoted("cash", pnl.cash);
    object.quoted("position", pnl.position);
    object.optional("mark_px", pnl.mark_px);
    object.optional("mark_ts_exch_ns", pnl.mark_ts_exch.map(Timestamp::as_nanos));
    object.quoted("notional", pnl.notional);
    object.quoted("fees", pnl.fees);
    object.quoted("gross", pnl.gross);
    object.quoted("net", pnl.net);
    object.quoted("max_abs_position", pnl.max_abs_position);
    object.quoted("min_net", pnl.min_net);
    object.optional(
        "min_net_ts_exch_ns",
        pnl.min_net_ts_exch.map(Timestamp::as_nanos),
    );
}

#[derive(Default)]
struct Json(Vec<u8>);

impl Json {
    fn row(kind: &str) -> Self {
        let mut row = Self(Vec::with_capacity(256));
        row.0.push(b'{');
        row.text("kind", kind);
        row
    }

    fn key(&mut self, name: &str) -> &mut Self {
        if self.0.last() != Some(&b'{') {
            self.0.push(b',');
        }
        serde_json::to_writer(&mut self.0, name).expect("write key to buffer");
        self.0.push(b':');
        self
    }

    fn text(&mut self, name: &str, value: &str) {
        self.key(name);
        serde_json::to_writer(&mut self.0, value).expect("write string to buffer");
    }

    fn raw(&mut self, name: &str, value: impl Display) {
        self.key(name);
        write!(self.0, "{value}").expect("write to buffer");
    }

    /// Numbers and identifiers have JSON-safe `Display` output. Use `text` for strings.
    fn quoted(&mut self, name: &str, value: impl Display) {
        self.key(name);
        write!(self.0, "\"{value}\"").expect("write to buffer");
    }

    fn optional(&mut self, name: &str, value: Option<impl Display>) {
        match value {
            Some(value) => self.quoted(name, value),
            None => self.raw(name, "null"),
        }
    }

    fn object(&mut self, fields: impl FnOnce(&mut Self)) {
        self.0.push(b'{');
        fields(self);
        self.0.push(b'}');
    }

    fn objects<T>(&mut self, items: &[T], fields: impl Fn(&mut Self, &T)) {
        self.0.push(b'[');
        for (index, item) in items.iter().enumerate() {
            if index != 0 {
                self.0.push(b',');
            }
            self.object(|object| fields(object, item));
        }
        self.0.push(b']');
    }

    fn parameters(&mut self, parameters: &[(String, String)]) {
        for (name, value) in parameters {
            self.text(name, value);
        }
    }

    fn position(&mut self, position: RawPosition) {
        self.object(|object| {
            object.quoted("file_index", position.file_index);
            object.quoted("record_index", position.record_index);
        });
    }

    fn misses(&mut self, misses: LatePrintMisses) {
        self.key("late_print_misses").object(|object| {
            object.raw("trades", misses.trades);
            object.quoted("qty", misses.qty);
        });
    }

    fn finish(self) -> String {
        String::from_utf8(self.0).expect("JSON is UTF-8")
    }

    fn line(mut self) -> String {
        self.0.extend_from_slice(b"}\n");
        self.finish()
    }
}

#[cfg(test)]
#[path = "../tests/session/mod.rs"]
mod encoding;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_row_bytes_with_and_without_dated_rules() {
        let mut start = SessionStart {
            commit: "1".repeat(40),
            dirty: false,
            driver: "backtest".into(),
            network: Network::Testnet,
            source: None,
            coin: "SYNTH".into(),
            instrument: hl_codec::hyperliquid::instrument_id(Network::Testnet, "SYNTH"),
            process_start_wall_ns: None,
            strategy_name: "fixed_spread".into(),
            strategy_tag: 1,
            strategy: vec![
                ("half_spread_quote_per_base".into(), "1".into()),
                ("qty_base".into(), "1.001".into()),
            ],
            sim_model: hl_sim::MODEL_NAME.into(),
            sim: hl_sim::SimConfig {
                order_latency: std::time::Duration::ZERO,
                report_latency: std::time::Duration::ZERO,
                maker_fee: hl_types::FeeRate::ZERO,
                min_order_notional: hl_types::Usd::ZERO,
            }
            .parameters(),
            rules: Vec::new(),
        };
        assert_eq!(
            Session::new(&start).lines(),
            [concat!(
                r#"{"kind":"start","schema_version":1,"commit":"1111111111111111111111111111111111111111","dirty":false,"#,
                r#""driver":"backtest","network":"testnet","source":null,"coin":"SYNTH","instrument":"3509668803","#,
                r#""process_start_wall_ns":null,"strategy_name":"fixed_spread","strategy_tag":"1","#,
                r#""strategy":{"half_spread_quote_per_base":"1","qty_base":"1.001"},"#,
                r#""sim":{"model":"strict_trade_through","order_latency_ns":"0","report_latency_ns":"0","maker_fee_bps":"0","min_order_notional_usd":"0"}}"#,
                "\n",
            )]
        );

        start.rules = vec![
            RuleVersion::new(Timestamp::from_nanos(100), 2, 17).expect("first version"),
            RuleVersion::new(Timestamp::from_nanos(200), 3, 21).expect("second version"),
        ];
        assert_eq!(
            Session::new(&start).lines(),
            [concat!(
                r#"{"kind":"start","schema_version":2,"commit":"1111111111111111111111111111111111111111","dirty":false,"#,
                r#""driver":"backtest","network":"testnet","source":null,"coin":"SYNTH","instrument":"3509668803","#,
                r#""process_start_wall_ns":null,"strategy_name":"fixed_spread","strategy_tag":"1","#,
                r#""strategy":{"half_spread_quote_per_base":"1","qty_base":"1.001"},"#,
                r#""sim":{"model":"strict_trade_through","order_latency_ns":"0","report_latency_ns":"0","maker_fee_bps":"0","min_order_notional_usd":"0"},"#,
                r#""rules":[{"effective_from":"100","sz_decimals":2,"asset_id":"17"},{"effective_from":"200","sz_decimals":3,"asset_id":"21"}]}"#,
                "\n",
            )]
        );
    }

    #[test]
    fn binary_digest_rejects_noncanonical_text() {
        for invalid in [
            "A".repeat(64),
            "g".repeat(64),
            "a".repeat(63),
            "0".repeat(65),
        ] {
            assert!(BinarySha256::parse(&invalid).is_none());
        }
    }

    #[test]
    fn next_midnight_is_strict_and_handles_epoch_and_range_edges() {
        let midnight = |ns| next_utc_midnight(Timestamp::from_nanos(ns)).map(Timestamp::as_nanos);
        assert_eq!(midnight(-86_400_000_000_001), Some(-86_400_000_000_000));
        assert_eq!(midnight(-1), Some(0));
        assert_eq!(midnight(0), Some(86_400_000_000_000));
        assert_eq!(midnight(86_400_000_000_000), Some(172_800_000_000_000));
        assert_eq!(midnight(i64::MAX), None);
    }
}
