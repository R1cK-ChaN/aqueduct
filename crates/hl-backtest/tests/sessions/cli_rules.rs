use super::*;

const RULES: &str = include_str!("../fixtures/synth-rules.json");
const VERSIONS: &str = concat!(
    r#"[{"effective_from":"100","sz_decimals":2,"asset_id":"17"},"#,
    r#"{"effective_from":"200","sz_decimals":3,"asset_id":"21"}]"#,
);

fn write_synth_recording(directory: &Path, first_receipt_ns: u64) {
    write_synth_market(directory, first_receipt_ns, ["98", "102"], 1, "100");
}

fn write_synth_market(
    directory: &Path,
    first_receipt_ns: u64,
    [bid, ask]: [&str; 2],
    proof_ms: i64,
    proof_px: &str,
) {
    let mut opening = header(0);
    edit_header(&mut opening, "url", json!(TESTNET_URL));
    let mut quote = record(
        RecordKind::RecvText,
        0,
        json!({"channel": "bbo", "data": {
            "coin": "SYNTH", "time": 0,
            "bbo": [{"px": bid, "sz": "10", "n": 1}, {"px": ask, "sz": "10", "n": 1}]
        }}),
    );
    quote.recv_mono_ns = first_receipt_ns;
    let proof = record(
        RecordKind::RecvText,
        proof_ms,
        json!({"channel": "trades", "data": [{
            "coin": "SYNTH", "side": "A", "px": proof_px, "sz": "1", "time": proof_ms, "tid": 1,
            "hash": format!("0x{}", "00".repeat(32)),
            "users": [format!("0x{}", "01".repeat(20)), format!("0x{}", "02".repeat(20))]
        }]}),
    );
    write_recording(
        directory,
        "synth.hlrec.zst",
        &[opening, quote, proof],
        false,
    );
}

fn run(directory: &Path, options: &[&str]) -> Output {
    run_quoter(directory, "1", "1.001", "0", options)
}

fn run_quoter(
    directory: &Path,
    half_spread: &str,
    qty: &str,
    order_latency_ms: &str,
    options: &[&str],
) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
        .current_dir(directory)
        .args([
            "run",
            "--network",
            "testnet",
            "--coin",
            "SYNTH",
            "--half-spread",
            half_spread,
            "--qty",
            qty,
            "--order-latency-ms",
            order_latency_ms,
            "--report-latency-ms",
            "0",
            "--maker-fee-bps",
            "0",
            "synth.hlrec.zst",
        ])
        .args(options)
        .output()
        .expect("run the synthetic backtest")
}

fn rounding_fixture() -> Fixture {
    let fixture = Fixture::new();
    write_synth_market(&fixture.directory, 199, ["1.2345", "1.2346"], 2, "1.2345");
    fixture.session("rules.json", RULES);
    fixture
}

fn quote_session(
    dir: &Path,
    session_name: &str,
    rules_file: Option<&str>,
    order_latency_ms: &str,
) -> (Value, Vec<Value>) {
    let mut options = vec!["--session-out", session_name];
    if let Some(path) = rules_file {
        options.extend(["--rules-file", path]);
    }
    let output = run_quoter(dir, "0.0002", "10", order_latency_ms, &options);
    assert_success(&output);
    let summary = serde_json::from_slice(&output.stdout).expect("summary");
    let session = fs::read_to_string(dir.join(session_name)).expect("sealed session");
    (summary, rows(&session))
}

fn assert_quotes(session: &[Value], bid: &str, ask: &str) {
    let actions: Vec<_> = session
        .iter()
        .filter(|row| row["kind"] == "action")
        .collect();
    assert_eq!(actions.len(), 2);
    for (action, (side, px)) in actions.into_iter().zip([("buy", bid), ("sell", ask)]) {
        assert_eq!(action["variant"], "place");
        assert_eq!(action["ts_local_ns"], "199");
        assert_eq!(action["side"], side);
        assert_eq!(action["px"], px);
        assert_eq!(action["qty"], "10");
    }
}

#[test]
fn rounded_quotes_replay_after_removing_the_rules_file() {
    let fixture = rounding_fixture();
    let dir = &fixture.directory;
    let (_, raw) = quote_session(dir, "raw.jsonl", None, "0");
    assert_quotes(&raw, "1.23435", "1.23475");

    let (summary, rounded) = quote_session(dir, "rounded.jsonl", Some("rules.json"), "0");
    assert_quotes(&rounded, "1.2343", "1.2348");
    assert_eq!(summary["reports"]["accepted"], 2);
    assert_eq!(
        summary["reports"]["rejections_by_reason"]["invalid_order"],
        0
    );

    fs::remove_file(dir.join("rules.json")).expect("remove the rules source");
    let checked = rules::cli_check(&dir.join("rounded.jsonl"));
    assert_success(&checked);
    assert_eq!(
        checked.stdout,
        format!("session matches ({} rows)\n", rounded.len()).as_bytes()
    );
}

#[test]
fn a_checker_factory_with_rules_only_in_the_simulator_differs_at_the_first_action() {
    let fixture = rounding_fixture();
    let dir = &fixture.directory;
    let (_, session) = quote_session(dir, "rounded.jsonl", Some("rules.json"), "0");
    assert_eq!(session[1]["kind"], "action");
    assert_eq!(session[1]["seq"], "0");
    let error = check_session(
        &dir.join("rounded.jsonl"),
        &hl_backtest::build_identity(),
        |start, _| {
            let mut components = rules::fixed_components(start)?;
            let config =
                hl_strategy::FixedSpreadConfig::from_parameters(start.instrument, &start.strategy)?;
            components.host = StrategyHost::new(
                hl_strategy::FixedSpreadQuoter::new(config),
                start.strategy_tag,
            );
            Ok(components)
        },
    )
    .expect_err("the first bid must differ when only the simulator gets the history");
    assert_eq!(
        error.to_string(),
        r#"seq 0 field px: expected "1.2343", replayed "1.23435""#
    );
}

#[test]
fn a_grid_change_during_latency_rejects_quotes_rounded_at_submission() {
    let fixture = rounding_fixture();
    let mut stable: Value = serde_json::from_str(RULES).expect("synthetic rules");
    stable["instruments"][0]["versions"]
        .as_array_mut()
        .expect("versions")
        .truncate(1);
    fixture.session("stable.json", &stable.to_string());

    // Both runs submit at 199 ns. The second version starts at 200 ns,
    // before the quotes take effect at 1,000,199 ns. A trade proves them at 2 ms.
    for (file, name, variant, reason) in [
        (
            "rules.json",
            "changed.jsonl",
            "rejected",
            Some("invalid_order"),
        ),
        ("stable.json", "stable.jsonl", "accepted", None),
    ] {
        let (_, session) = quote_session(&fixture.directory, name, Some(file), "1");
        assert_quotes(&session, "1.2343", "1.2348");
        let reports: Vec<_> = session
            .iter()
            .filter(|row| row["kind"] == "report")
            .collect();
        assert_eq!(reports.len(), 2);
        for report in reports {
            assert_eq!(report["ts_exch_ns"], "1000199");
            assert_eq!(report["ts_local_ns"], "2000000");
            assert_eq!(report["variant"], variant);
            assert_eq!(report["reason"].as_str(), reason);
        }
    }
}

#[test]
fn rules_reject_orders_with_and_without_session_output_and_replay_after_deletion() {
    let fixture = Fixture::new();
    let dir = &fixture.directory;
    write_synth_recording(dir, 199);
    let rules_path = fixture.session("rules.json", RULES);
    let control = run(dir, &[]);
    assert_success(&control);
    let unchecked: Value = serde_json::from_slice(&control.stdout).expect("summary");
    assert!(unchecked.get("rules").is_none());
    assert_eq!(unchecked["reports"]["accepted"], 2);
    assert_eq!(
        unchecked["reports"]["rejections_by_reason"]["invalid_order"],
        0
    );

    let summary_only = run(dir, &["--rules-file", rules_path.to_str().unwrap()]);
    assert_success(&summary_only);
    let saved = run(
        dir,
        &[
            "--rules-file",
            "rules.json",
            "--session-out",
            "session.jsonl",
        ],
    );
    assert_success(&saved);
    assert_eq!(summary_only.stdout, saved.stdout);
    let stdout = std::str::from_utf8(&saved.stdout).expect("summary text");
    assert!(stdout.contains(&format!(
        r#""min_notional":"10","fill_model":"strict_trade_through","rules":{VERSIONS},"first_ts_local_ms":"#
    )));
    let summary: Value = serde_json::from_str(stdout).expect("summary");
    assert_eq!(
        summary["reports"]["rejections_by_reason"]["invalid_order"],
        2
    );

    let session_path = dir.join("session.jsonl");
    let session = fs::read_to_string(&session_path).expect("sealed session");
    let start = session.lines().next().expect("start row");
    assert!(start.ends_with(&format!(
        r#""min_order_notional_usd":"10"}},"rules":{VERSIONS}}}"#
    )));
    let rows = rows(&session);
    assert_eq!(rows[0]["schema_version"], 2);
    assert_eq!(rows[0]["rules"], summary["rules"]);
    assert_eq!(
        rows.iter()
            .filter(|row| row["variant"] == "rejected"
                && row["reason"] == "invalid_order"
                && row["ts_exch_ns"] == "199")
            .count(),
        2
    );

    fs::remove_file(rules_path).expect("remove the rules source");
    let checked = rules::cli_check(&session_path);
    assert_success(&checked);
    assert_eq!(
        checked.stdout,
        format!("session matches ({} rows)\n", rows.len()).as_bytes()
    );
}

#[test]
fn rules_setup_errors_precede_reading_recordings_and_creating_session_output() {
    let fixture = Fixture::new();
    fixture.session("invalid.json", "{");
    fixture.session("other.json", &RULES.replace("SYNTH", "OTHER"));
    // No synth recording exists. Its read error would expose incorrect setup order.
    for (path, cause) in [
        ("missing.json", "No such file or directory"),
        ("invalid.json", "invalid rules file ("),
        ("other.json", "missing rules for testnet SYNTH"),
    ] {
        let output = run(
            &fixture.directory,
            &["--rules-file", path, "--session-out", "session.jsonl"],
        );
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("rules file {path}: {cause}")),
            "{stderr}"
        );
        assert!(!fixture.directory.join("session.jsonl").exists());
        assert!(!fixture.directory.join("session.jsonl.part").exists());
    }
}

#[test]
fn missing_coverage_at_proof_aborts_each_replay_before_output() {
    let fixture = Fixture::new();
    write_synth_recording(&fixture.directory, 99);
    fixture.session("rules.json", RULES);
    for options in [
        &["--rules-file", "rules.json"][..],
        &[
            "--rules-file",
            "rules.json",
            "--session-out",
            "session.jsonl",
        ],
    ] {
        let output = run(&fixture.directory, options);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            concat!(
                "hl-backtest: testnet SYNTH: instrument 3509668803 at effect time 99 ns: ",
                "rule coverage starts at 100 ns\n",
            )
        );
        assert!(!fixture.directory.join("session.jsonl").exists());
        assert!(!fixture.directory.join("session.jsonl.part").exists());
    }
}

#[test]
fn repeated_missing_and_check_session_rules_options_are_usage_errors() {
    for (args, message) in [
        (
            &["--rules-file", "a.json", "--rules-file", "b.json"][..],
            "duplicate option --rules-file",
        ),
        (&["--rules-file"], "missing value for --rules-file"),
        (
            &["--rules-file", "--session-out", "session.jsonl"],
            "missing value for --rules-file",
        ),
        (
            &["--check-session", "session.jsonl", "--rules-file", "a.json"],
            "unknown option --check-session",
        ),
        (
            &["--rules-file", "a.json", "--check-session", "session.jsonl"],
            "unknown option --check-session",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
            .arg("run")
            .args(args)
            .output()
            .expect("run CLI with invalid arguments");
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.starts_with(&format!("hl-backtest: {message}\nusage:")),
            "{stderr}"
        );
    }
}
