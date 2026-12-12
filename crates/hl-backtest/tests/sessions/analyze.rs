use super::*;

fn analyze(session: &Path, out: &Path, args: &[&str], files: &[PathBuf]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
        .arg("analyze")
        .arg("--session")
        .arg(session)
        .arg("--out")
        .arg(out)
        .args(args)
        .args(files)
        .output()
        .expect("run analysis")
}

fn metrics(out: &Path) -> Value {
    let bytes = fs::read(out.join("metrics.json")).expect("read metrics");
    serde_json::from_slice(&bytes).expect("parse metrics")
}

fn check_export(session: &Path, out: &Path) {
    let tables = out.with_file_name("tables");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../research/session_tables.py");
    let exported = Command::new("python3")
        .args(["-I", "-B"])
        .arg(script)
        .arg(session)
        .arg("--out")
        .arg(&tables)
        .output()
        .expect("run Python exporter");
    assert_success(&exported);
    let csv = fs::read_to_string(out.join("fills.csv")).expect("analysis fills");
    let expected = fs::read_to_string(tables.join("fills.csv")).expect("Python fills");
    assert!(expected.lines().count() > 1);
    assert_eq!(csv.lines().count(), expected.lines().count());
    for (actual, prefix) in csv.lines().zip(expected.lines()) {
        assert_eq!(
            actual.split(',').take(17).collect::<Vec<_>>().join(","),
            prefix
        );
    }
}

#[test]
fn analysis_matches_export_and_relocated_recordings_byte_for_byte() {
    let fixture = Fixture::new();
    let session = fixture.expected_path();
    let out = fixture.directory.join("out");
    let flags = ["--horizons-ms", "-4,-3,0,1,19,20"];
    assert_success(&analyze(&session, &out, &flags, &[]));
    check_export(&session, &out);
    let csv = fs::read_to_string(out.join("fills.csv")).unwrap();
    assert!(
        csv.ends_with(",99,1000000,2000000,100,1,,100,100,99,91,,0.9901\n"),
        "{csv}"
    );
    let result = metrics(&out);
    assert_eq!(result["identity"]["replay_checked"], false);
    assert_eq!(
        result["profit"],
        json!({"net":"-8.0099","fees":"0.0099","spread":"1","price_move":"-9"})
    );
    assert_eq!(result["activity"]["max_drawdown"], "9");
    assert_eq!(
        result["orders"],
        json!({
            "placed":4, "accepted":2, "rejected":{"would_cross":1}, "late_cancels":1,
            "at_best_share":"1.000000",
            "life_ns":{"count":2,"p50":"5000000","p90":"12000000","p99":"12000000"}
        })
    );
    assert_eq!(result["delay"]["request_to_effect_ns"]["p50"], "1000000");
    assert_eq!(result["delay"]["effect_to_report_ns"]["p99"], "7000000");
    assert_eq!(result["markouts"][2]["return_bps"], "101.010101");
    assert_eq!(result["markouts"][5]["fills"], 0);
    assert!(result["markouts"][5]["return_bps"].is_null());
    let moved = fixture.directory.join("moved.zst");
    fs::rename(&fixture.files[0], &moved).unwrap();
    let files = [moved, fixture.files[1].clone()];
    let second = fixture.directory.join("repeat");
    assert_success(&analyze(&session, &second, &flags, &files));
    for name in ["fills.csv", "metrics.json"] {
        assert_eq!(
            fs::read(out.join(name)).unwrap(),
            fs::read(second.join(name)).unwrap()
        );
    }
    let exists = analyze(&session, &out, &flags, &files);
    assert_eq!(exists.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&exists.stderr).contains("already exists"));
    assert_eq!(metrics(&out), result);
    fs::write(&files[0], b"different").unwrap();
    let fresh = fixture.directory.join("fresh");
    let bad = analyze(&session, &fresh, &flags, &files);
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("SHA-256 mismatch"));
    assert!(!fresh.exists());
}

#[test]
fn analysis_matches_the_session_and_summary_on_the_public_recording() {
    let fixture = Fixture::empty();
    let session = fixture.directory.join("session.jsonl");
    let run = Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
        .args([
            "run",
            "--coin",
            "PONS",
            "--half-spread",
            "0.00002",
            "--qty",
            "500",
        ])
        .args(["--order-latency-ms", "400", "--report-latency-ms", "250"])
        .args(["--maker-fee-bps", "1.5", "--session-out"])
        .arg(&session)
        .arg(fixture.public_recording())
        .output()
        .unwrap();
    assert_success(&run);
    let summary: Value = serde_json::from_slice(&run.stdout).unwrap();
    let text = fs::read_to_string(&session).unwrap();
    let end: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
    let out = fixture.directory.join("out");
    assert_success(&analyze(&session, &out, &[], &[]));
    let result = metrics(&out);
    let activity = &result["activity"];
    assert_eq!(result["profit"]["net"], end["pnl"]["net"]);
    assert_eq!(result["profit"]["fees"], end["pnl"]["fees"]);
    assert_eq!(activity["max_abs_position"], end["pnl"]["max_abs_position"]);
    assert_eq!(activity["turnover"], end["pnl"]["notional"]);
    assert_eq!(activity["fills"], summary["fills"]["count"]);
    for field in ["bought_qty", "sold_qty"] {
        assert_eq!(activity[field], summary["fills"][field]);
    }
    let csv = fs::read_to_string(out.join("fills.csv")).unwrap();
    assert!(csv.lines().next().unwrap().ends_with(
        ",mid_-500ms,mid_-100ms,mid_100ms,mid_500ms,mid_1000ms,mid_5000ms,mid_60000ms,net"
    ));
    check_export(&session, &out);
}

#[test]
fn analysis_rejects_a_cancellation_reason_on_a_rejected_order() {
    let fixture = Fixture::new();
    let out = fixture.directory.join("out");
    let text = fixture.expected().replace("would_cross", "requested");
    let error = analyze(&fixture.session("changed.jsonl", &text), &out, &[], &[]);
    assert_eq!(error.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&error.stderr).contains("seq 12 field reason"));
    assert!(!out.exists());
}

#[test]
fn analysis_rejects_a_changed_net_and_preserves_existing_partial_output() {
    let fixture = Fixture::new();
    let out = fixture.directory.join("out");
    let text = fixture
        .expected()
        .replace(r#""net":"-8.0099""#, r#""net":"-8.00990001""#);
    let error = analyze(&fixture.session("changed.jsonl", &text), &out, &[], &[]);
    assert!(String::from_utf8_lossy(&error.stderr).contains("end.pnl.net"));
    assert!(!out.exists());
    let part = fixture.directory.join("out.part");
    fs::create_dir(&part).unwrap();
    let error = analyze(&fixture.expected_path(), &out, &[], &[]);
    assert!(String::from_utf8_lossy(&error.stderr).contains("already exists"));
    assert!(part.is_dir());
    assert!(!out.exists());
}

#[test]
fn analysis_uses_only_the_latest_complete_checkpoint() {
    let fixture = Fixture::empty();
    let text = checkpoints::across_two_midnights(&fixture);
    let prefix: String = text.split_inclusive('\n').take(7).collect();
    let session = fixture.session("open.part", &format!("{prefix}unfinished"));
    let out = fixture.directory.join("out");
    let open = analyze(&session, &out, &[], &[]);
    assert_success(&open);
    assert!(String::from_utf8_lossy(&open.stderr).contains("172800000000000"));
    let result = metrics(&out);
    assert_eq!(
        result["identity"]["checkpoint_cutoff_ns"],
        "172800000000000"
    );
    assert_eq!(result["activity"]["fills"], 0);
    assert_eq!(result["profit"]["net"], "0");
    assert!(result["activity"]["net_bps"].is_null());
    assert!(result["orders"]["at_best_share"].is_null());
    assert!(result["orders"]["life_ns"]["p50"].is_null());
    let changed = prefix.replace(r#""last_seq":"2""#, r#""last_seq":"3""#);
    let bad = fixture.session("changed.part", &changed);
    let fresh = fixture.directory.join("fresh");
    let error = analyze(&bad, &fresh, &[], &[]);
    assert!(!error.status.success());
    assert!(String::from_utf8_lossy(&error.stderr).contains("last_seq"));
    assert!(!fresh.exists());
}

#[test]
fn analysis_preserves_module_identity_without_loading_guest_code() {
    let fixture = Fixture::new();
    let header = include_str!("../fixtures/v5-start.jsonl");
    let session = fixture.expected();
    let text = header.to_owned() + session.split_once('\n').unwrap().1;
    let path = fixture.session("module.jsonl", &text);
    let out = fixture.directory.join("out");
    assert_success(&analyze(&path, &out, &[], &[]));
    let start: Value = serde_json::from_str(header).unwrap();
    let result = metrics(&out);
    for field in [
        "driver",
        "coin",
        "strategy_name",
        "strategy",
        "module_sha256",
    ] {
        assert_eq!(result["identity"][field], start[field]);
    }
}

#[test]
fn analysis_rejects_bad_options_before_io() {
    for args in [
        ["--horizons-ms", "1,1"],
        ["--horizons-ms", "1.5"],
        ["--horizons-ms", "1,"],
        ["--out", "duplicate"],
        ["--session", "duplicate"],
        ["--unknown", "value"],
    ] {
        let bad = analyze(Path::new("missing"), Path::new("unused"), &args, &[]);
        assert_eq!(bad.status.code(), Some(2), "{args:?}");
    }
}
