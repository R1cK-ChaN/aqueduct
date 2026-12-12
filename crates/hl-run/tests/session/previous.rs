//! The pre-#128 encoder, kept independent of the writer under test.

use super::*;
use serde_json::{Value, json};

pub fn checkpoint_line(
    boundary: CheckpointBoundary,
    last_raw: Option<RawPosition>,
    manifest: &[ManifestEntry],
) -> String {
    let mut row = Object::new();
    row.field("kind", json!("checkpoint"));
    row.field("cutoff_ns", json!(boundary.cutoff.as_nanos().to_string()));
    row.field(
        "last_seq",
        json!(boundary.last_seq.map(|seq| seq.to_string())),
    );
    raw_extent(&mut row, last_raw, manifest);
    row.object("late_print_misses", misses(boundary.late_print_misses));
    row.line()
}

pub struct Session {
    pub lines: Vec<String>,
    next_seq: u64,
}

impl Session {
    pub fn with_strategy(start: &SessionStart, strategy: SessionStrategy<'_>) -> Self {
        let mut row = Object::new();
        row.field("kind", json!("start"));
        let schema_version = match strategy {
            SessionStrategy::BuiltIn if start.rules.is_empty() => 1,
            SessionStrategy::BuiltIn => 2,
            SessionStrategy::Module(_) => 5,
        };
        row.field("schema_version", json!(schema_version));
        row.field("commit", json!(start.commit));
        row.field("dirty", json!(start.dirty));
        if let SessionStrategy::Module(identity) = strategy {
            for (key, value) in identity.fields() {
                row.field(key, value);
            }
        }
        row.field("driver", json!(start.driver));
        row.field("network", json!(start.network.short_name()));
        row.field("source", json!(start.source));
        row.field("coin", json!(start.coin));
        row.field("instrument", json!(start.instrument.to_string()));
        row.field(
            "process_start_wall_ns",
            json!(start.process_start_wall_ns.map(|time| time.to_string())),
        );
        row.field("strategy_name", json!(start.strategy_name));
        row.field("strategy_tag", json!(start.strategy_tag.to_string()));
        row.encoded("strategy", &strategy_json(&start.strategy));
        let mut sim = Object::new();
        sim.field("model", json!(start.sim_model));
        for (name, value) in &start.sim {
            sim.field(name, json!(value));
        }
        row.object("sim", sim);
        if schema_version != 1 {
            row.encoded("rules", &rules_json(&start.rules));
        }
        Self {
            lines: vec![row.line()],
            next_seq: 0,
        }
    }

    pub fn finish(&mut self, end: &SessionEnd) {
        let mut row = Object::new();
        row.field("kind", json!("end"));
        row.field("stop_ns", json!(end.stop.as_nanos().to_string()));
        raw_extent(&mut row, end.last_raw, &end.manifest);
        row.object("pnl", account(&end.pnl));
        row.field("open_orders", json!(end.open_orders));
        row.field("pending_actions", json!(end.pending.actions));
        row.field("undelivered_reports", json!(end.pending.reports));
        row.field("outstanding_timers", json!(end.pending.timers));
        row.object("late_print_misses", misses(end.late_print_misses));
        self.lines.push(row.line());
    }

    fn decision(&mut self, kind: &str) -> Object {
        let mut row = Object::new();
        row.field("kind", json!(kind));
        row.field("seq", json!(self.next_seq.to_string()));
        self.next_seq += 1;
        row
    }

    pub fn action(&mut self, now: Timestamp, action: &OrderAction) {
        let mut row = self.decision("action");
        row.field("ts_local_ns", json!(now.as_nanos().to_string()));
        match action {
            OrderAction::Place { cloid, order } => {
                row.field("variant", json!("place"));
                row.field("instrument", json!(order.instrument.to_string()));
                row.field("cloid", json!(cloid.to_string()));
                row.field("side", json!(side(order.side)));
                row.field("px", json!(order.px.to_string()));
                row.field("qty", json!(order.qty.to_string()));
                row.field(
                    "tif",
                    json!(match order.tif {
                        TimeInForce::Alo => "alo",
                        TimeInForce::Gtc => "gtc",
                        TimeInForce::Ioc => "ioc",
                    }),
                );
                row.field("reduce_only", json!(order.reduce_only));
            }
            OrderAction::Modify {
                instrument,
                cloid,
                px,
                qty,
            } => {
                row.field("variant", json!("modify"));
                row.field("instrument", json!(instrument.to_string()));
                row.field("cloid", json!(cloid.to_string()));
                row.field("px", json!(px.to_string()));
                row.field("qty", json!(qty.to_string()));
            }
            OrderAction::Cancel { instrument, cloid } => {
                row.field("variant", json!("cancel"));
                row.field("instrument", json!(instrument.to_string()));
                row.field("cloid", json!(cloid.to_string()));
            }
            OrderAction::CancelAll { instrument } => {
                row.field("variant", json!("cancel_all"));
                row.field("instrument", json!(instrument.map(|id| id.to_string())));
            }
        }
        self.lines.push(row.line());
    }

    pub fn report(&mut self, report: &OrderEvent) {
        let mut row = self.decision("report");
        row.field("ts_local_ns", json!(report.ts_local.as_nanos().to_string()));
        row.field("ts_exch_ns", json!(report.ts_exch.as_nanos().to_string()));
        row.field("instrument", json!(report.instrument.to_string()));
        row.field("cloid", json!(report.cloid.to_string()));
        match report.kind {
            OrderEventKind::Accepted { oid } => {
                row.field("variant", json!("accepted"));
                row.field("oid", json!(oid.0.to_string()));
            }
            OrderEventKind::Rejected { reason } => {
                row.field("variant", json!("rejected"));
                row.field("reason", json!(reject_reason(reason)));
            }
            OrderEventKind::Filled(fill) => {
                row.field("variant", json!("filled"));
                row.field("tid", json!(fill.tid.0.to_string()));
                row.field("oid", json!(fill.oid.0.to_string()));
                row.field("side", json!(side(fill.side)));
                row.field("px", json!(fill.px.to_string()));
                row.field("qty", json!(fill.qty.to_string()));
                row.field(
                    "liquidity",
                    json!(match fill.liquidity {
                        Liquidity::Maker => "maker",
                        Liquidity::Taker => "taker",
                    }),
                );
                row.field("fee", json!(fill.fee.to_string()));
            }
            OrderEventKind::Modified { px, qty } => {
                row.field("variant", json!("modified"));
                row.field("px", json!(px.to_string()));
                row.field("qty", json!(qty.to_string()));
            }
            OrderEventKind::ModifyRejected { reason } => {
                row.field("variant", json!("modify_rejected"));
                row.field("reason", json!(reject_reason(reason)));
            }
            OrderEventKind::Canceled { reason } => {
                row.field("variant", json!("canceled"));
                row.field(
                    "reason",
                    json!(match reason {
                        CancelReason::Requested => "requested",
                        CancelReason::Venue => "venue",
                    }),
                );
            }
            OrderEventKind::CancelRejected { reason } => {
                row.field("variant", json!("cancel_rejected"));
                row.field("reason", json!(reject_reason(reason)));
            }
        }
        self.lines.push(row.line());
    }

    pub fn gap(&mut self, instrument: InstrumentId, now: Timestamp, origin: EventOrigin) {
        let mut row = self.decision("gap");
        row.field(
            "cause",
            json!(
                origin
                    .gap_cause
                    .expect("driver validated gap origin")
                    .as_str()
            ),
        );
        row.field("instrument", json!(instrument.to_string()));
        row.field("ts_local_ns", json!(now.as_nanos().to_string()));
        row.object("raw", raw_position(origin.position));
        self.lines.push(row.line());
    }

    pub fn timer_set(
        &mut self,
        id: TimerId,
        now: Timestamp,
        deadline: Timestamp,
        registration_order: u64,
    ) {
        let mut row = self.decision("timer_set");
        row.field("timer_id", json!(id.0.to_string()));
        row.field("ts_local_ns", json!(now.as_nanos().to_string()));
        row.field("deadline_ns", json!(deadline.as_nanos().to_string()));
        row.field("registration_order", json!(registration_order.to_string()));
        self.lines.push(row.line());
    }

    pub fn timer_fired(&mut self, id: TimerId, now: Timestamp) {
        let mut row = self.decision("timer_fired");
        row.field("timer_id", json!(id.0.to_string()));
        row.field("ts_local_ns", json!(now.as_nanos().to_string()));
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

fn raw_position(position: RawPosition) -> Object {
    let mut object = Object::new();
    object.field("file_index", json!(position.file_index.to_string()));
    object.field("record_index", json!(position.record_index.to_string()));
    object
}

fn rules_json(versions: &[RuleVersion]) -> String {
    object_array(versions.iter().map(rule_version))
}

fn strategy_json(parameters: &[(String, String)]) -> String {
    let mut object = Object::new();
    for (name, value) in parameters {
        object.field(name, json!(value));
    }
    object.finish()
}

fn rule_version(version: &RuleVersion) -> Object {
    let mut object = Object::new();
    object.field(
        "effective_from",
        json!(version.effective_from().as_nanos().to_string()),
    );
    object.field("sz_decimals", json!(version.sz_decimals()));
    object.field("asset_id", json!(version.asset_id().to_string()));
    object
}

fn raw_extent(row: &mut Object, last_raw: Option<RawPosition>, manifest: &[ManifestEntry]) {
    match last_raw {
        Some(position) => row.object("last_raw", raw_position(position)),
        None => row.field("last_raw", Value::Null),
    }
    row.objects(
        "manifest",
        manifest.iter().map(|file| {
            let mut object = Object::new();
            object.field("path", json!(file.path));
            object.field("file_seq", json!(file.file_seq.map(|seq| seq.to_string())));
            object.field("sha256", json!(file.sha256));
            object
        }),
    );
}

fn misses(misses: LatePrintMisses) -> Object {
    let mut object = Object::new();
    object.field("trades", json!(misses.trades));
    object.field("qty", json!(misses.qty.to_string()));
    object
}

fn account(pnl: &PnlSummary) -> Object {
    let mut object = Object::new();
    object.field("excluded", json!(["funding"]));
    object.field("cash", json!(pnl.cash.to_string()));
    object.field("position", json!(pnl.position.to_string()));
    object.field("mark_px", json!(pnl.mark_px.map(|px| px.to_string())));
    object.field(
        "mark_ts_exch_ns",
        json!(pnl.mark_ts_exch.map(|time| time.as_nanos().to_string())),
    );
    object.field("notional", json!(pnl.notional.to_string()));
    object.field("fees", json!(pnl.fees.to_string()));
    object.field("gross", json!(pnl.gross.to_string()));
    object.field("net", json!(pnl.net.to_string()));
    object.field("max_abs_position", json!(pnl.max_abs_position.to_string()));
    object.field("min_net", json!(pnl.min_net.to_string()));
    object.field(
        "min_net_ts_exch_ns",
        json!(pnl.min_net_ts_exch.map(|time| time.as_nanos().to_string())),
    );
    object
}

struct Object {
    text: String,
}

impl Object {
    fn new() -> Self {
        Self {
            text: "{".to_owned(),
        }
    }

    fn field(&mut self, name: &str, value: Value) {
        self.encoded(name, &value.to_string());
    }

    fn object(&mut self, name: &str, value: Object) {
        self.encoded(name, &value.finish());
    }

    fn objects(&mut self, name: &str, values: impl Iterator<Item = Object>) {
        self.encoded(name, &object_array(values));
    }

    fn encoded(&mut self, name: &str, value: &str) {
        if self.text.len() > 1 {
            self.text.push(',');
        }
        self.text.push_str(&json!(name).to_string());
        self.text.push(':');
        self.text.push_str(value);
    }

    fn finish(mut self) -> String {
        self.text.push('}');
        self.text
    }

    fn line(self) -> String {
        let mut line = self.finish();
        line.push('\n');
        line
    }
}

fn object_array(values: impl Iterator<Item = Object>) -> String {
    let entries = values.map(Object::finish).collect::<Vec<_>>().join(",");
    format!("[{entries}]")
}
