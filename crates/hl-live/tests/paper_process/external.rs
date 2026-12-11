//! Exercise the two public CLI entry points through one author's executable.

use std::cell::Cell;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output};
use std::sync::OnceLock;

use hl_run::LinkedStrategy;
use hl_strategy::{BuiltStrategy, FixedSpreadFactory, FixedSpreadQuoter, StrategyFactory};
use hl_types::InstrumentId;
use serde_json::{Value, json};

use super::support::{bbo, build_target, config_text, connect, listener, read_rows};
use super::{Fixture, now_ms};

fn pulse() -> &'static Path {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY.get_or_init(|| build_target("hl-live", "--example", "pulse-run"))
}

fn run(command: &mut Command, code: i32) -> Output {
    let output = command.output().expect("launch command");
    assert_eq!(
        output.status.code(),
        Some(code),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn check(binary: &Path, session: &Path, code: i32) -> Output {
    run(
        Command::new(binary)
            .args(["run", "--check-session"])
            .arg(session),
        code,
    )
}

fn assert_session(session: &Path, driver: &str, id: &str) -> Value {
    let rows = read_rows(session);
    let start = &rows[0];
    let identity = hl_backtest::build_identity();
    assert_eq!(start["schema_version"], 4);
    assert_eq!(start["driver"], driver);
    assert_eq!(start["commit"], identity.commit);
    assert_eq!(start["dirty"], identity.dirty);
    assert_eq!(start["strategy_name"], "pulse");
    assert_eq!(start["strategy"], json!({"timer_id": id}));
    assert_eq!(start["rules"], json!([]));
    let hash = run(Command::new("sha256sum").arg(pulse()), 0);
    let hash = std::str::from_utf8(&hash.stdout).expect("sha256sum output");
    assert_eq!(
        start["binary_sha256"],
        hash.split_whitespace().next().expect("digest")
    );
    for kind in ["timer_set", "timer_fired"] {
        assert_eq!(
            rows.iter()
                .filter(|row| row["kind"] == kind && row["timer_id"] == id)
                .count(),
            1,
            "expected one {kind} with timer_id {id}"
        );
    }
    let compared = rows
        .iter()
        .filter(|row| row["kind"] != "diagnostic")
        .count();
    assert_eq!(
        String::from_utf8(check(pulse(), session, 0).stdout).expect("checker stdout"),
        format!("session matches ({compared} rows)\n")
    );
    start.clone()
}

struct DropsQuantity<'a>(&'a Cell<usize>);

impl StrategyFactory for DropsQuantity<'_> {
    const NAME: &'static str = "drops_quantity";
    type Strategy = FixedSpreadQuoter;

    fn build(
        &self,
        instrument: InstrumentId,
        parameters: &[(String, String)],
    ) -> Result<BuiltStrategy<Self::Strategy>, String> {
        self.0.set(self.0.get() + 1);
        let mut built = FixedSpreadFactory.build(instrument, parameters)?;
        built.parameters.retain(|(key, _)| key != "qty_base");
        Ok(built)
    }
}

#[test]
fn commands_reject_a_factory_that_cannot_rebuild_before_run_io() {
    let fixture = Fixture::new(false);
    let calls = Cell::new(0);
    let linked = || LinkedStrategy::external(DropsQuantity(&calls));
    let args = [
        "run".into(),
        fixture.directory.join("missing.hlrec.zst").into(),
        "--coin".into(),
        "BTC".into(),
        "--param.half_spread_quote_per_base".into(),
        "1".into(),
        "--param.qty_base".into(),
        "1".into(),
        "--order-latency-ms".into(),
        "0".into(),
        "--report-latency-ms".into(),
        "0".into(),
        "--maker-fee-bps".into(),
        "0".into(),
        "--session-out".into(),
        fixture.directory.join("session.jsonl").into(),
    ];
    assert_eq!(hl_backtest::run_cli(&args, linked()), ExitCode::from(2));
    assert_eq!(calls.replace(0), 2);
    assert_eq!(fixture.directory.read_dir().expect("fixture").count(), 0);

    let listener = listener();
    let port = listener.local_addr().expect("loopback port").port();
    let config = fixture.directory.join("paper.toml");
    let settings =
        config_text(&fixture.out_dir(), port).replace("fixed_spread", DropsQuantity::NAME);
    // A missing rules file bounds a regression that would otherwise start a paper loop.
    for (command, guard) in [("check", ""), ("paper", "rules_file = \"missing.json\"\n")] {
        fs::write(&config, format!("{guard}{settings}")).expect("write paper config");
        let args = [command.into(), "--config".into(), config.as_os_str().into()];
        assert_eq!(hl_live::paper_cli(&args, linked()), ExitCode::from(1));
        assert_eq!(calls.replace(0), 2, "{command} must rebuild the parameters");
        assert!(!fixture.out_dir().exists());
        assert_eq!(
            listener.accept().expect_err("no connection").kind(),
            ErrorKind::WouldBlock
        );
    }
}

#[test]
fn paper_validates_the_factory_offline_and_replays_its_timer_on_loopback() {
    let fixture = Fixture::new(false);
    let listener = listener();
    let config = fixture.directory.join("paper.toml");
    let port = listener.local_addr().expect("loopback port").port();
    let settings = config_text(&fixture.out_dir(), port)
        .replace("fixed_spread", "pulse")
        .replace(
            "half_spread_quote_per_base = \"1\"\nqty_base = \"1\"",
            "timer_id = \"007\"",
        );

    let invalid = settings.replace("\"007\"", "\"invalid\"");
    fs::write(&config, invalid).expect("write invalid timer setting");
    for command in ["paper", "check"] {
        let mut child = fixture.command_with(pulse(), command, &config);
        assert_eq!(child.wait_for_exit().code(), Some(1));
        assert!(
            child
                .log_text()
                .contains("timer_id must be an unsigned integer")
        );
        assert!(!fixture.out_dir().exists());
        assert_eq!(
            listener.accept().expect_err("no connection").kind(),
            ErrorKind::WouldBlock
        );
    }
    fs::write(&config, settings).expect("write valid timer setting");
    let checked = run(
        Command::new(pulse())
            .args(["check", "--config"])
            .arg(&config),
        0,
    );
    assert_eq!(checked.stdout, b"paper config OK\n");
    assert!(!fixture.out_dir().exists());
    assert_eq!(
        listener.accept().expect_err("no connection").kind(),
        ErrorKind::WouldBlock
    );

    let mut paper = fixture.command_with(pulse(), "paper", &config);
    let mut socket = connect(&listener);
    bbo(&mut socket, now_ms(), "98", "102");
    paper.wait_rows(|rows| rows.iter().any(|row| row["kind"] == "timer_fired"));
    assert_session(&paper.stop("TERM"), "paper", "7");
}

#[test]
fn backtest_grid_runs_the_timer_axis_and_only_matching_binary_bytes_pass_the_check() {
    let fixture = Fixture::new(false);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let recording = fixture.directory.join("sample.hlrec.zst");
    run(
        Command::new("zstd")
            .arg("-q")
            .arg(root.join("crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec"))
            .arg("-o")
            .arg(&recording),
        0,
    );
    let grid = fixture.directory.join("grid.json");
    let out = fixture.directory.join("grid-out");
    fs::write(
        &grid,
        json!({
            "binary": pulse(), "recordings": [recording],
            "fixed": {"--coin":"PONS", "--order-latency-ms":"400",
                      "--report-latency-ms":"250", "--maker-fee-bps":"1.5"},
            "axes": [{"flag":"--param.timer_id","values":["007","8"]}]
        })
        .to_string(),
    )
    .expect("write grid");
    run(
        Command::new("python3")
            .args(["-I", "-B"])
            .arg(root.join("research/grid_run.py"))
            .arg(&grid)
            .arg("--out")
            .arg(&out)
            .arg("--keep-sessions"),
        0,
    );
    let results = read_rows(&out.join("runs.jsonl"));
    assert_eq!(results.len(), 2);
    for (index, id) in ["7", "8"].iter().enumerate() {
        let session = out.join(format!("runs/{index}/session.jsonl"));
        let start = assert_session(&session, "backtest", id);
        let summary = &results[index]["summary"];
        assert_eq!(summary["strategy_name"], start["strategy_name"]);
        assert_eq!(summary["strategy"], start["strategy"]);
        assert!(summary.get("half_spread").is_none() && summary.get("qty").is_none());
    }

    let session = out.join("runs/0/session.jsonl");
    let original = fs::read_to_string(&session).expect("read timer session");
    let rewritten = fixture.directory.join("rewritten.jsonl");
    let replace_timer = |value| original.replacen(r#""timer_id":"7""#, value, 1);
    fs::write(&rewritten, replace_timer(r#""timer_id":"007""#)).expect("write noncanonical start");
    let error = check(pulse(), &rewritten, 1).stderr;
    assert!(String::from_utf8_lossy(&error).contains("start field strategy.timer_id"));

    // Appending a byte to an ELF leaves the callback and Aqueduct identity
    // unchanged. Only the digest can distinguish it from the original.
    let different = fixture.directory.join("different-pulse");
    fs::copy(pulse(), &different).expect("copy the executable with its mode");
    OpenOptions::new()
        .append(true)
        .open(&different)
        .expect("open executable copy")
        .write_all(&[0])
        .expect("change executable bytes");
    let mismatch = check(&different, &session, 1).stderr;
    assert!(String::from_utf8_lossy(&mismatch).contains("start.binary_sha256 mismatch"));
    fs::write(&rewritten, replace_timer(r#""timer_id":"invalid""#))
        .expect("write invalid parameter");
    // If build runs first, this parameter reports its own factory error.
    assert_eq!(check(&different, &rewritten, 1).stderr, mismatch);
}

#[test]
fn backtest_reports_strategy_argument_errors_before_reading_recordings() {
    let cases: &[(&[&str], &str)] = &[
        (&["--param.", "value"], "empty parameter key"),
        (&["--param.timer_id"], "missing value for --param.timer_id"),
        (
            &["--param.timer_id", "7", "--param.timer_id", "8"],
            "duplicate strategy parameter timer_id",
        ),
        (
            &["--strategy", "Pulse", "--param.timer_id", "bad"],
            "unknown strategy_name",
        ),
        (
            &["--param.timer_id", ""],
            r#"timer_id must be an unsigned integer, got """#,
        ),
        (
            &["--param.timer_id", "--looks-like-a-flag"],
            r#"timer_id must be an unsigned integer, got "--looks-like-a-flag""#,
        ),
    ];
    for (args, message) in cases {
        let output = run(
            Command::new(pulse())
                .args([
                    "run",
                    "unreadable.hlrec.zst",
                    "--coin",
                    "PONS",
                    "--order-latency-ms",
                    "0",
                    "--report-latency-ms",
                    "0",
                    "--maker-fee-bps",
                    "0",
                ])
                .args(*args),
            2,
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(message), "{args:?}: {stderr}");
    }
}
