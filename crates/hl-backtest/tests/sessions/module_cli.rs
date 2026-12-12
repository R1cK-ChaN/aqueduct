//! Process status, diagnostics and output boundaries of an SDK-built strategy.
use super::*;
use std::net::TcpListener;
use std::os::unix::ffi::OsStringExt;

fn run(fixture: &Fixture, module: &Path, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
        .env("AQUEDUCT_TEST_SENTINEL", "host value")
        .args([
            "run",
            "--coin",
            "BTC",
            "--order-latency-ms",
            "0",
            "--report-latency-ms",
            "0",
            "--maker-fee-bps",
            "0",
            "--strategy-module",
        ])
        .arg(module)
        .args(flags)
        .arg(&fixture.files[0])
        .output()
        .expect("run module")
}

fn failure(output: Output, code: i32, diagnostic: &str) -> String {
    let stderr = String::from_utf8(output.stderr).expect("UTF-8 driver diagnostic");
    assert_eq!(output.status.code(), Some(code), "{stderr}");
    assert!(output.stdout.is_empty(), "failure emitted a summary");
    assert!(stderr.contains(diagnostic), "{stderr}");
    if code == 3 {
        assert!(
            stderr
                .lines()
                .any(|line| line.starts_with("strategy failure")),
            "{stderr}"
        );
    }
    stderr
}

#[test]
fn selection_build_and_callback_failures_have_distinct_status() {
    let fixture = Fixture::new();
    let module = wasm::example("module_probe");
    let session = fixture.directory.join("unwritten.jsonl");
    let session_path = session.to_str().unwrap();
    failure(
        run(
            &fixture,
            &module,
            &["--session-out", session_path, "--param.mode", "timer_panic"],
        ),
        3,
        "timer diagnostic",
    );
    assert!(!session.exists());
    assert!(!session.with_extension("jsonl.part").exists());
    for (flags, part) in [
        (vec!["--strategy-module", "two"], "duplicate"),
        (
            vec!["--strategy", "Probe", "--param.value", "bad"],
            "unknown strategy_name",
        ),
        (vec!["--param.value", "bad"], "invalid value"),
        (vec!["--half-spread", "1"], "built-in"),
        (vec!["--qty", "1"], "built-in"),
    ] {
        failure(run(&fixture, &module, &flags), 2, part);
    }
    failure(run(&fixture, Path::new(""), &[]), 2, "missing value");
    failure(
        run(&fixture, &fixture.directory.join("missing.wasm"), &[]),
        1,
        "No such file",
    );
    let invalid = fixture.session("invalid.wasm", "invalid");
    failure(run(&fixture, &invalid, &[]), 3, "admission");
    let build = failure(
        run(&fixture, &module, &["--param.mode", "build_panic"]),
        3,
        "build diagnostic",
    );
    assert!(build.contains(r"build diagnostic\nsecond line"), "{build}");
    failure(
        run(
            &fixture,
            &module,
            &["--param.mode", "rebuild_reject", "--param.value", "01"],
        ),
        3,
        "rebuild",
    );
    for (mode, cause) in [
        ("empty_key", "empty or duplicate"),
        ("duplicate_key", "empty or duplicate"),
        ("rebuild_order", "canonical parameters changed"),
    ] {
        failure(
            run(
                &fixture,
                &module,
                &["--param.mode", mode, "--param.value", "01"],
            ),
            3,
            cause,
        );
    }
    let timer = failure(
        run(&fixture, &module, &["--param.mode", "timer_panic"]),
        3,
        "timer diagnostic",
    );
    assert!(timer.contains("timer at 1000000 ns"), "{timer}");
}

#[test]
fn fresh_canonical_store_and_host_io_isolation() {
    let fixture = Fixture::new();
    let name = std::ffi::OsString::from_vec(b"probe-\xff.wasm".to_vec());
    let module = fixture.directory.join(name);
    fs::copy(wasm::example("module_probe"), &module).unwrap();
    let sentinel = fixture.session("sentinel", "untouched");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let flags = |spelling| {
        [
            "--param.mode",
            "io",
            "--param.sentinel",
            sentinel.to_str().unwrap(),
            "--param.address",
            address.as_str(),
            "--param.value",
            spelling,
        ]
    };
    let result = run(&fixture, &module, &flags("001"));
    assert_success(&result);
    let canonical = run(&fixture, &module, &flags("1"));
    assert_success(&canonical);
    assert_eq!(result.stdout, canonical.stdout);
    let summary: Value =
        serde_json::from_slice(&result.stdout).expect("only the engine wrote stdout");
    assert_eq!(summary["strategy_name"], "probe");
    assert_eq!(summary["strategy"]["value"], "1");
    assert_eq!(fs::read_to_string(sentinel).unwrap(), "untouched");
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn module_callback_allowance_bounds_timers_and_order_reports() {
    let mut fixture = Fixture::empty();
    let mut records = vec![header(0), metadata(0, "connected")];
    // At 1 ms, 25 market callbacks schedule 99,998 one-shot timers. The
    // 26th starts the case while all reports and timers at that time are tied.
    records.extend((0..26).map(|_| bbo(1, "98", "102")));
    records.extend((2..=4).map(|ms| bbo(ms, "98", "102")));
    fixture.files.push(write_recording(
        &fixture.directory,
        "callbacks.hlrec.zst",
        &records,
        false,
    ));
    let module = wasm::example("callback_probe");
    for (case, callback) in [
        ("now", "timer at 1000000 ns"),
        ("next_ns", "timer at 1000003 ns"),
        ("past", "timer at 1000000 ns"),
        // The 12 rejections at 2 ms use the two remaining and ten refilled
        // callbacks. At 3 ms only ten of the eleven follow-ups fit.
        ("rejections", "order report at 3000000 ns"),
    ] {
        let stderr = failure(run(&fixture, &module, &["--param.case", case]), 3, callback);
        assert!(
            stderr.contains("callback allowance exhausted"),
            "{case}: {stderr}"
        );
        assert!(
            stderr.contains("capacity 100000, refill 10000 per logical second"),
            "{case}: {stderr}"
        );
    }

    // All three 1 ms timers fire even with only two callbacks left at 1 ms.
    let periodic = run(&fixture, &module, &["--param.case", "next_ms"]);
    assert_success(&periodic);
    let timing = String::from_utf8(periodic.stderr).unwrap();
    assert!(
        timing.split_whitespace().any(|v| v == "callbacks=100030"),
        "{timing}"
    );
    let summary: Value = serde_json::from_slice(&periodic.stdout).unwrap();
    assert_eq!(summary["pending_at_end"]["timers"], 0);

    let batch = run(&fixture, &module, &["--param.case", "maximum_batch"]);
    assert_success(&batch);
    let summary: Value = serde_json::from_slice(&batch.stdout).unwrap();
    assert_eq!(summary["actions"]["place"], 4096);
    assert_eq!(summary["reports"]["rejected"], 4096);
}

#[path = "../../../hl-wasm-host/tests/support/module.rs"]
mod raw;

#[test]
fn raw_module_failures_exit_three_without_a_summary() {
    use wasm_encoder::{BlockType, Instruction as Op};
    let recording = Fixture::new();
    let path = recording.directory.join("strategy.wasm");
    let mut module = raw::Fixture {
        import_global: true,
        ..Default::default()
    };
    fs::write(&path, module.encode()).expect("write module with an import");
    failure(run(&recording, &path, &[]), 3, "imports are forbidden");

    module.import_global = false;
    // Five zero bytes beyond the diagnostic slot are an empty canonical build reply.
    module.functions[4] = raw::body(&[Op::I64Const(raw::packed(raw::REPLY - 5, 5))]);
    // One CancelAll with explicit instrument 0, followed by an empty timer list.
    module.data = vec![1, 0, 0, 0, 3, 1, 0, 0, 0, 0, 0, 0, 0, 0];
    let foreign = raw::packed(raw::REPLY, module.data.len() as u32);
    for (ops, expected) in [
        (
            vec![
                Op::Loop(BlockType::Empty),
                Op::Br(0),
                Op::End,
                Op::I64Const(0),
            ],
            "fuel",
        ),
        (
            vec![
                Op::I32Const(4096),
                Op::MemoryGrow(0),
                Op::Drop,
                Op::I64Const(0),
            ],
            "growing memory",
        ),
        (vec![Op::Unreachable], "unreachable"),
        (vec![Op::I64Const(0)], "truncated frame"),
        (
            vec![Op::I64Const(raw::packed(0, 1_048_577))],
            "frame exceeds",
        ),
        (vec![Op::I64Const(foreign)], "foreign instrument"),
    ] {
        module.functions[raw::EVENT as usize] = raw::body(&ops);
        fs::write(&path, module.encode()).expect("write event test module");
        let diagnostic = failure(run(&recording, &path, &[]), 3, expected);
        assert!(
            diagnostic.contains(r#""test" event (market at 1000000 ns)"#),
            "{diagnostic}"
        );
    }
}

fn check_with_module(session: &Path, module: &Path, module_first: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_hl-backtest"));
    command.arg("run");
    if module_first {
        command.arg("--strategy-module").arg(module);
    }
    command.arg("--check-session").arg(session);
    if !module_first {
        command.arg("--strategy-module").arg(module);
    }
    command.output().expect("run module checker")
}

#[test]
fn v5_checker_verifies_the_engine_artifact_and_limits_before_build() {
    let fixture = Fixture::new();
    let session = fixture.directory.join("module.jsonl");
    let module = fixture.directory.join("strategy.wasm");
    let mut bytes = fs::read(wasm::example("module_probe")).unwrap();
    // A custom section named "x" with one payload byte. Replacing the
    // payload keeps the factory and all compiled instructions identical.
    bytes.extend_from_slice(&[0, 3, 1, b'x', 1]);
    fs::write(&module, &bytes).unwrap();
    let flags = [
        "--param.value",
        "001",
        "--param.mode",
        "canonical",
        "--session-out",
        session.to_str().unwrap(),
    ];
    assert_success(&run(&fixture, &module, &flags));
    let text = fs::read_to_string(&session).unwrap();
    let start = rows(&text).remove(0);
    assert_eq!(start["schema_version"], 5);
    assert_eq!(start["module_sha256"], independent_hash(&module));
    assert_eq!(start["module_abi"], 1);
    assert_eq!(start["wasm_profile"], "core-v1");
    assert_eq!(start["wasmtime_version"], "51.0.1");
    assert!(!start["runtime_target"].as_str().unwrap().is_empty());
    assert_eq!(start["build_fuel"], 1_000_000_000);
    assert_eq!(start["event_fuel"], 100_000_000);
    assert_eq!(start["memory_bytes"], 268_435_456);
    assert_eq!(start["rules"], json!([]));
    assert!(!text.contains("strategy.wasm"));
    assert!(start.get("binary_sha256").is_none());

    let renamed = fixture.directory.join("renamed.wasm");
    fs::rename(&module, &renamed).unwrap();
    for module_first in [false, true] {
        let checked = check_with_module(&session, &renamed, module_first);
        assert_success(&checked);
        assert_eq!(
            checked.stdout,
            format!("session matches ({} rows)\n", text.lines().count()).as_bytes()
        );
    }
    *bytes.last_mut().unwrap() = 2;
    fs::write(&module, &bytes).unwrap();
    let changed = independent_hash(&module);
    let message = failure(
        check_with_module(&session, &module, false),
        1,
        "start.module_sha256 mismatch",
    );
    assert!(
        message.contains(&changed) && message.contains(start["module_sha256"].as_str().unwrap())
    );

    // The selected module traps during build if this parameter reaches it.
    let fail_build = text.replace(r#""mode":"canonical""#, r#""mode":"build_panic""#);
    assert_ne!(text, fail_build);
    for (key, other) in [
        ("commit", json!("unknown-test-commit")),
        ("dirty", json!(!start["dirty"].as_bool().unwrap())),
        ("module_sha256", json!("f".repeat(64))),
        ("module_abi", json!(2)),
        ("wasm_profile", json!("core-v2")),
        ("wasmtime_version", json!("51.0.2")),
        ("runtime_target", json!("other-target")),
        ("build_fuel", json!(999999999)),
        ("event_fuel", json!(99999999)),
        ("memory_bytes", json!(268435455)),
    ] {
        let edited = fail_build.replacen(
            &format!(r#""{key}":{}"#, start[key]),
            &format!(r#""{key}":{other}"#),
            1,
        );
        assert_ne!(edited, fail_build);
        fs::write(&session, edited).unwrap();
        let message = failure(
            check_with_module(&session, &renamed, false),
            1,
            &format!("start.{key} mismatch"),
        );
        assert!(
            message.contains("recorded") && message.contains("local"),
            "{message}"
        );
    }
    // Multiple identity differences select the first field in writer order.
    let changed_build = fail_build
        .replace(&start["commit"].to_string(), r#""other-engine""#)
        .replace(
            r#""wasm_profile":"core-v1""#,
            r#""wasm_profile":"other-profile""#,
        );
    fs::write(&session, changed_build).unwrap();
    failure(
        check_with_module(&session, &module, false),
        1,
        "start.commit mismatch",
    );
    // Independently change a raw hash and require the manifest mismatch
    // before the factory runs. The same unedited manifest reaches the guest.
    let raw_hash = &fixture.hashes[0];
    let edited = fail_build.replace(raw_hash, &"e".repeat(64));
    assert_ne!(edited, fail_build);
    fs::write(&session, edited).unwrap();
    failure(
        check_with_module(&session, &renamed, false),
        1,
        "SHA-256 mismatch",
    );
    fs::write(&session, &fail_build).unwrap();
    failure(
        check_with_module(&session, &renamed, false),
        3,
        "build diagnostic",
    );

    for (edit, code, field) in [
        (
            text.replace(r#""value":"1""#, r#""value":"01""#),
            1,
            "strategy.value",
        ),
        (
            text.replace(r#""value":"1""#, r#""value":"bad""#),
            1,
            "invalid value",
        ),
        (
            text.replace(r#""mode":"canonical""#, r#""mode":"timer_panic""#),
            3,
            "timer diagnostic",
        ),
        (
            text.replace(r#""mode":"canonical""#, r#""mode":"rebuild_reject""#)
                .replace(r#""value":"1""#, r#""value":"01""#),
            3,
            "rebuild rejected",
        ),
    ] {
        fs::write(&session, edit).unwrap();
        failure(check_with_module(&session, &renamed, false), code, field);
    }
    fs::write(&module, b"invalid module").unwrap();
    let digest = independent_hash(&module);
    fs::write(
        &session,
        text.replace(start["module_sha256"].as_str().unwrap(), &digest),
    )
    .unwrap();
    failure(check_with_module(&session, &module, false), 3, "admission");
}

#[test]
fn checker_selects_the_recorded_version_even_without_a_boundary() {
    let fixture = Fixture::new();
    let unused = fixture.directory.join("does-not-exist.wasm");
    let start = include_str!("../fixtures/v4-start.jsonl");
    for version in [1, 2, 3, 4, 5, 6] {
        let text = start.replace(
            r#""schema_version":4"#,
            &format!(r#""schema_version":{version}"#),
        );
        let partial = fixture.session("partial.jsonl.part", &text);
        let message = match version {
            1 | 2 => "without --strategy-module",
            4 => "v4 requires the original linked strategy executable",
            5 => "commit mismatch",
            _ => "schema_version",
        };
        failure(check_with_module(&partial, &unused, false), 1, message);
        if matches!(version, 4 | 5) {
            let message = if version == 4 {
                "v4 requires the original linked strategy executable"
            } else {
                "v5 requires --strategy-module"
            };
            failure(rules::cli_check(&partial), 1, message);
        }
    }
    let builtin = fixture.directory.join("builtin.jsonl");
    assert_success(&cli_run(&fixture, Some(&builtin)));
    let dated = fixture.session("dated.jsonl", &rules::dated_session(&fixture));
    for path in [builtin, dated] {
        assert_success(&rules::cli_check(&path));
        failure(
            check_with_module(&path, &unused, true),
            1,
            "without --strategy-module",
        );
    }
}

#[test]
fn module_check_accepts_each_nonempty_path_exactly_once() {
    for args in [
        vec!["--strategy-module", "m", "--check-session"],
        vec!["--strategy-module", "", "--check-session", "s"],
        vec!["--check-session", "", "--strategy-module", "m"],
        vec!["--check-session", "s", "--strategy-module"],
        vec![
            "--check-session",
            "s",
            "--strategy-module",
            "m",
            "--strategy-module",
            "m",
        ],
        vec![
            "--strategy-module",
            "m",
            "--check-session",
            "s",
            "--check-session",
            "s",
        ],
        vec![
            "--strategy-module",
            "m",
            "--check-session",
            "s",
            "--coin",
            "BTC",
        ],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
            .arg("run")
            .args(args)
            .output()
            .unwrap();
        failure(output, 2, "usage:");
    }
}
