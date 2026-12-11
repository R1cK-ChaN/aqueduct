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
        run(&fixture, &module, &["--session-out", session_path]),
        2,
        "--session-out",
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
