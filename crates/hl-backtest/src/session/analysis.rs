//! Read recorded work without rebuilding the strategy or replaying its decisions.

use hl_run::session::BinarySha256;
use hl_types::{Qty, Usd};

use super::*;

pub(crate) struct AnalysisInput {
    pub instrument: InstrumentId,
    pub identity: Value,
    pub recording: Recording,
    pub cutoff: Option<Timestamp>,
    pub pnl: Option<Value>,
}

pub(crate) fn read_for_analysis(
    path: &Path,
    files: &[PathBuf],
    mut visit: impl FnMut(&Value) -> Result<(), String>,
) -> Result<AnalysisInput, SessionError> {
    let file = SessionFile::read(path)?;
    let mut boundary = Value::Null;
    let recorded = parse(&file, path, |row| {
        match row["kind"].as_str() {
            Some("action" | "report") => visit(row)?,
            Some("checkpoint" | "end") => boundary = row.clone(),
            _ => {}
        }
        Ok(())
    })?;
    let Inputs {
        recording,
        manifest,
        open_cutoff,
        paper,
    } = verified_inputs(path, &recorded, files)?;
    if manifest != recorded.manifest() {
        return Err(invalid(
            "session",
            "manifest",
            "recording order or sequence differs",
        ));
    }
    let last_raw = if let Some(cutoff) = open_cutoff {
        let last_seq = recorded
            .rows
            .len()
            .checked_sub(2)
            .map(|seq| seq.to_string());
        if boundary["last_seq"] != json!(last_seq) {
            return Err(invalid(
                "checkpoint",
                "last_seq",
                "differs from completed work",
            ));
        }
        paper.expect("only paper has checkpoints").extents[&cutoff]
    } else {
        let stop = integer(&boundary["stop_ns"], "end", "stop_ns")?;
        if recording.stop_time != Some(Timestamp::from_nanos(stop)) {
            return Err(invalid("end", "stop_ns", "differs from recording stop"));
        }
        recording.last_position
    };
    let position = last_raw.map(|raw| {
        json!({
            "file_index": raw.file_index.to_string(), "record_index": raw.record_index.to_string()
        })
    });
    if boundary["last_raw"] != json!(position) {
        return Err(invalid(
            &row_location(&boundary),
            "last_raw",
            "differs from recording extent",
        ));
    }
    let mut identity = json!({"replay_checked": false});
    for key in [
        "driver",
        "coin",
        "strategy_name",
        "strategy",
        "module_sha256",
    ] {
        identity[key] = file.header[key].clone();
    }
    Ok(AnalysisInput {
        instrument: recorded.start.instrument,
        identity,
        recording,
        cutoff: open_cutoff,
        pnl: boundary.get("pnl").cloned(),
    })
}

fn parse<'a>(
    file: &'a SessionFile,
    path: &Path,
    mut visit: impl FnMut(&Value) -> Result<(), String>,
) -> Result<ParsedSession<'a>, SessionError> {
    let header = &file.header;
    let recorded = parse_session(path, file, |line, row, order| {
        check_row(line, row, order)?;
        if let Some(id) = row.get("instrument").filter(|id| !id.is_null())
            && id != &header["instrument"]
        {
            return Err(invalid(
                &row_location(row),
                "instrument",
                "differs from start",
            ));
        }
        visit(row).map_err(|error| SessionError::from(format!("{}: {error}", row_location(row))))
    })?;
    let start = &recorded.start;
    if start.instrument != instrument_id(start.network, &start.coin) {
        return Err(invalid(
            "start",
            "instrument",
            "differs from network and coin",
        ));
    }
    if file.version <= 2 && start.strategy_name == "fixed_spread" {
        hl_strategy::FixedSpreadConfig::from_parameters(start.instrument, &start.strategy)?;
    }
    hl_sim::config_from_session(&start.sim_model, &start.sim)?;
    Ok(recorded)
}

// The replay checker obtains the canonical bytes from the strategy. Analysis
// has only the recorded rows, including parameter objects in producer order.
fn check_row(line: &str, row: &Value, order: &JsonOrder) -> Result<(), SessionError> {
    let fields = match (row["kind"].as_str(), row["variant"].as_str()) {
        (Some("start"), _) => {
            let identity = match row["schema_version"].as_u64() {
                Some(4) => "binary_sha256",
                Some(5) => {
                    "module_sha256 module_abi wasm_profile wasmtime_version runtime_target build_fuel event_fuel memory_bytes"
                }
                _ => "",
            };
            let rules = if row["schema_version"] == 1 {
                ""
            } else {
                "rules"
            };
            return check_encoding(
                line,
                row,
                order,
                &format!(
                    "kind schema_version commit dirty {identity} driver network source coin instrument process_start_wall_ns strategy_name strategy_tag strategy sim {rules}"
                ),
            );
        }
        (Some("action"), Some("place")) => {
            "kind seq ts_local_ns variant instrument cloid side px qty tif reduce_only"
        }
        (Some("action"), Some("modify")) => "kind seq ts_local_ns variant instrument cloid px qty",
        (Some("action"), Some("cancel")) => "kind seq ts_local_ns variant instrument cloid",
        (Some("action"), Some("cancel_all")) => "kind seq ts_local_ns variant instrument",
        (Some("report"), Some("accepted")) => {
            "kind seq ts_local_ns ts_exch_ns instrument cloid variant oid"
        }
        (Some("report"), Some("filled")) => {
            "kind seq ts_local_ns ts_exch_ns instrument cloid variant tid oid side px qty liquidity fee"
        }
        (Some("report"), Some("modified")) => {
            "kind seq ts_local_ns ts_exch_ns instrument cloid variant px qty"
        }
        (Some("report"), Some("rejected" | "modify_rejected" | "canceled" | "cancel_rejected")) => {
            "kind seq ts_local_ns ts_exch_ns instrument cloid variant reason"
        }
        (Some("gap"), _) => "kind seq cause instrument ts_local_ns raw",
        (Some("timer_set"), _) => "kind seq timer_id ts_local_ns deadline_ns registration_order",
        (Some("timer_fired"), _) => "kind seq timer_id ts_local_ns",
        (Some("checkpoint"), _) => "kind cutoff_ns last_seq last_raw manifest late_print_misses",
        (Some("end"), _) => {
            "kind stop_ns last_raw manifest pnl open_orders pending_actions undelivered_reports outstanding_timers late_print_misses"
        }
        _ => return Err(invalid(&row_location(row), "variant", "unknown variant")),
    };
    check_encoding(line, row, order, fields)
}

fn check_encoding(
    line: &str,
    row: &Value,
    order: &JsonOrder,
    fields: &str,
) -> Result<(), SessionError> {
    let mut encoded = String::with_capacity(line.len());
    encode(row, order, fields, &mut encoded)
        .map_err(|field| invalid(&row_location(row), field, "invalid value or field order"))?;
    encoded.push('\n');
    if line != encoded {
        return Err(SessionError::from(format!(
            "{} encoding differs",
            row_location(row)
        )));
    }
    Ok(())
}

fn encode<'a>(
    value: &Value,
    order: &'a JsonOrder,
    fields: &str,
    output: &mut String,
) -> Result<(), &'a str> {
    match order {
        JsonOrder::Object(keys) => {
            if !fields.is_empty()
                && keys
                    .iter()
                    .map(|(name, _)| name.as_str())
                    .ne(fields.split_whitespace())
            {
                return Err("fields");
            }
            let variant = value["variant"].as_str();
            output.push('{');
            for (index, (key, child)) in keys.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                output.push_str(&json!(key).to_string());
                output.push(':');
                let item = &value[key];
                let nested = match key.as_str() {
                    "sim" if item["model"] == hl_sim::QUEUE_MODEL_NAME => {
                        "model order_latency_ns report_latency_ns maker_fee_bps min_order_notional_usd cancel_placement jump_share"
                    }
                    "raw" | "last_raw" => "file_index record_index",
                    "manifest" => "path file_seq sha256",
                    "late_print_misses" => "trades qty",
                    "pnl" => {
                        "excluded cash position mark_px mark_ts_exch_ns notional fees gross net max_abs_position min_net min_net_ts_exch_ns"
                    }
                    _ => "",
                };
                if !fields.is_empty() && !valid(key, item, variant) {
                    return Err(key);
                }
                encode(item, child, nested, output)?;
            }
            output.push('}');
        }
        JsonOrder::Array(items) => {
            output.push('[');
            for (index, child) in items.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                encode(&value[index], child, fields, output)?;
            }
            output.push(']');
        }
        JsonOrder::Leaf => output.push_str(&value.to_string()),
    }
    Ok(())
}

fn valid(key: &str, value: &Value, variant: Option<&str>) -> bool {
    let text = value.as_str().unwrap_or_default();
    match key {
        "qty" if variant == Some("filled") => text
            .parse::<Qty>()
            .is_ok_and(|qty| qty.is_positive() && qty.to_string() == text),
        "px" | "qty" | "fee" | "cash" | "position" | "fees" | "notional" | "gross" | "net"
        | "max_abs_position" | "min_net" | "mark_px" | "jump_share" => {
            (key == "mark_px" && value.is_null())
                || text.parse::<Usd>().is_ok_and(|num| num.to_string() == text)
        }
        "module_sha256" | "binary_sha256" => BinarySha256::parse(text).is_some(),
        "module_abi" => value == 1,
        "wasm_profile" => text == "core-v1",
        "wasmtime_version" => text == "51.0.1",
        "runtime_target" => !text.is_empty(),
        "build_fuel" => value == 1_000_000_000,
        "event_fuel" => value == 100_000_000,
        "memory_bytes" => value == 268_435_456,
        "ts_local_ns" | "ts_exch_ns" | "deadline_ns" | "stop_ns" => {
            text.parse::<i64>().is_ok_and(|num| num.to_string() == text)
        }
        "open_orders"
        | "pending_actions"
        | "undelivered_reports"
        | "outstanding_timers"
        | "trades" => value.is_u64(),
        "oid" | "tid" | "timer_id" | "registration_order" | "file_index" | "record_index" => {
            text.parse::<u64>().is_ok_and(|num| num.to_string() == text)
        }
        "cause" => matches!(
            text,
            "disconnected"
                | "shutdown"
                | "dropped"
                | "process_change"
                | "truncated"
                | "l2_decode_error"
        ),
        "side" => matches!(text, "buy" | "sell"),
        "liquidity" => matches!(text, "maker" | "taker"),
        "tif" => matches!(text, "alo" | "gtc" | "ioc"),
        "reduce_only" => value.is_boolean(),
        "cloid" => text.strip_prefix("0x").is_some_and(|hex| {
            hex.len() == 32
                && hex
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        }),
        "reason" if variant == Some("canceled") => matches!(text, "requested" | "venue"),
        "reason" => matches!(
            text,
            "would_cross"
                | "below_min_notional"
                | "invalid_order"
                | "duplicate_client_order_id"
                | "unknown_order"
                | "unsupported"
        ),
        "excluded" => value == &json!(["funding"]),
        _ => true,
    }
}

#[test]
fn analysis_reader_obeys_shared_session_examples() {
    let examples: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../docs/session-file-conformance.json"
    ))
    .unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let path =
        std::env::temp_dir().join(format!("hl-analysis-format-{}.jsonl", std::process::id()));
    for case in examples {
        let fixture = |key: &str| {
            std::fs::read_to_string(fixtures.join(case[key].as_str().unwrap())).unwrap()
        };
        let mut rows: Vec<_> = fixture("fixture").lines().map(String::from).collect();
        if case["start_fixture"].is_string() {
            rows[0] = fixture("start_fixture").trim_end().to_owned();
        }
        let index = case["at"].as_u64().unwrap_or(0) as usize;
        if let Some(edit) = case["replace"].as_array() {
            let before = edit[0].as_str().unwrap();
            assert_eq!(rows[index].matches(before).count(), 1);
            rows[index] = rows[index].replace(before, edit[1].as_str().unwrap());
        } else if let Some(line) = case["insert"].as_str() {
            rows.insert(index, line.to_owned());
        }
        let mut text = rows.join("\n") + "\n";
        for name in ["FIRST_SHA256", "SECOND_SHA256", "SHA_0", "SHA_1", "SHA_2"] {
            text = text.replace(name, &"0".repeat(64));
        }
        std::fs::write(&path, text).unwrap();
        let result =
            SessionFile::read(&path).and_then(|file| parse(&file, &path, |_| Ok(())).map(drop));
        assert_eq!(
            case["valid"],
            result.is_ok(),
            "{}: {result:?}",
            case["name"]
        );
    }
    std::fs::remove_file(path).unwrap();
}
