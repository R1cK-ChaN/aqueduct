//! Exercise the writer, scheduler and offline CLI with an explicitly advanced clock.

use std::ffi::OsStr;
use std::fs;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use hl_codec::rawlog::RecordKind;
use hl_recorder::{SourceSink, Stamp, open_recording};
use hl_run::session::{Session, SessionStart, SessionStrategy};
use hl_run::{IncrementalDriver, ReplayTrace};
use hl_sim::SimGateway;
use hl_strategy::StrategyHost;
use hl_types::OrderEventKind;
use serde_json::{Value, json};
use tungstenite::WebSocket;

use crate::admission::{Admission, Admitted, PaperClock};
use crate::output::{Capture, create_directory};
use crate::{PaperConfig, StopReader, drive, run_paper_with_clock, run_session_with_source};

#[path = "../tests/support/mod.rs"]
mod support;
use support::{
    TIMEOUT, bbo, check_session, config_text, connect, count, listener, read_rows, trade,
};

const MIDNIGHT: i64 = 86_400_000_000_000; // 1970-01-02 00:00 UTC
const ANCHOR: i64 = MIDNIGHT - 2_000_000_000;

fn session_start(config: &PaperConfig) -> SessionStart {
    let build = hl_run::build_identity();
    SessionStart {
        commit: build.commit,
        dirty: build.dirty,
        driver: "paper".into(),
        network: config.network,
        source: Some(config.source.name.clone()),
        coin: config.coin.clone(),
        instrument: config.instrument,
        process_start_wall_ns: Some(ANCHOR),
        strategy_name: config.strategy_name.clone(),
        strategy_tag: 1,
        strategy: config.strategy_parameters.clone(),
        sim_model: hl_sim::MODEL_NAME.into(),
        sim: config.sim.parameters(),
        rules: Vec::new(),
    }
}

fn quote_at(wall_ns: i64) -> Vec<u8> {
    json!({"channel":"bbo","data":{"coin":"SYNTH","time":wall_ns / 1_000_000,
        "bbo":[{"px":"98","sz":"1","n":1},{"px":"102","sz":"1","n":1}]}})
    .to_string()
    .into_bytes()
}

fn stamp_at(wall_ns: i64) -> Stamp {
    Stamp {
        wall_ns,
        mono_ns: (wall_ns - ANCHOR) as u64,
    }
}

#[test]
fn loss_and_following_data_or_shutdown_stay_together_when_the_hour_ends() {
    let root = create_directory(&std::env::temp_dir(), ANCHOR).unwrap();
    let mut config =
        PaperConfig::from_toml(&support::config_text_for_coin(&root, 1, "SYNTH")).unwrap();
    let start = session_start(&config);
    let shutdown = br#"{"event":"shutdown"}"#;
    for (kind, payload) in [
        (RecordKind::RecvText, quote_at(MIDNIGHT)),
        (RecordKind::Meta, shutdown.to_vec()),
    ] {
        let dir = create_directory(&root, ANCHOR).unwrap();
        let mut capture = Capture::new(&dir, &config.source, 1, &start).unwrap();
        let mut session = Session::new(&start);
        capture.append(session.take_lines()).unwrap();
        let mut host = StrategyHost::new(config.build_fixed_spread().unwrap(), 1);
        let mut gateway = SimGateway::new(config.sim);
        let mut driver = IncrementalDriver::for_paper(&mut host, &mut gateway, &mut session);
        let stamps = Arc::new(Mutex::new(stamp_at(ANCHOR)));
        let clock = PaperClock::controlled(ANCHOR, Arc::clone(&stamps));
        let admission = Arc::new(Admission::new(clock.clone(), 1));
        let mut sink = admission.sink();
        sink.begin(0, RecordKind::RecvText)(quote_at(ANCHOR));
        sink.begin(0, RecordKind::RecvText)(quote_at(ANCHOR));
        let first = admission.take_prefix().unwrap();
        let mut events = Vec::new();
        let origins = capture.record(&first.records[0], &mut events).unwrap();
        driver
            .on_market_event_with_origin(&events[0], &origins[0])
            .unwrap();

        let stamp = stamp_at(MIDNIGHT - 1);
        *stamps.lock().unwrap() = stamp;
        sink.begin(0, kind)(payload.clone());
        if kind == RecordKind::RecvText {
            sink.begin(0, RecordKind::Meta)(shutdown.to_vec());
        }
        capture.after_write = Some(Box::new(move || {
            *stamps.lock().unwrap() = stamp_at(MIDNIGHT + 1);
            thread::sleep(crate::TICK);
        }));
        thread::scope(|scope| {
            let reader = scope.spawn(|| ());
            drive(
                &config,
                &clock,
                &admission,
                &reader,
                &Default::default(),
                &mut capture,
                &mut driver,
            )
            .unwrap();
        });
        let trace = driver.finish(capture.stop().unwrap()).unwrap();
        capture.append(session.take_lines()).unwrap();
        capture
            .seal(&mut session, trace, host.orders().len())
            .unwrap();

        let path = dir.join("session.jsonl");
        let rows = read_rows(&path);
        let file = &rows.last().unwrap()["manifest"][0];
        let records: Vec<_> = open_recording(&dir.join(file["path"].as_str().unwrap()))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(records.len(), 4, "file ends after the loss and its record");
        assert_eq!(records[2].kind, RecordKind::Meta);
        assert_eq!(records[2].payload, br#"{"count":1,"event":"dropped"}"#);
        assert_eq!(records[3].kind, kind);
        assert_eq!(records[3].payload, payload);
        for record in &records[2..=3] {
            assert_eq!(record.recv_wall_ns, stamp.wall_ns);
            assert_eq!(record.recv_mono_ns, stamp.mono_ns);
        }
        assert!(check_session(&path).starts_with("session matches"));
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn source_panic_flushes_the_open_prefix_and_preserves_the_checkpoint() {
    let root = create_directory(&std::env::temp_dir(), ANCHOR).unwrap();
    let mut config =
        PaperConfig::from_toml(&support::config_text_for_coin(&root, 1, "SYNTH")).unwrap();
    let strategy = config.build_fixed_spread().unwrap();
    let stamps = Arc::new(Mutex::new(stamp_at(ANCHOR)));
    let shutdown = AtomicBool::new(false);
    let error = run_session_with_source(
        &config,
        strategy,
        SessionStrategy::BuiltIn,
        &shutdown,
        PaperClock::controlled(ANCHOR, Arc::clone(&stamps)),
        |sink| {
            sink.begin(0, RecordKind::RecvText)(quote_at(ANCHOR));
            *stamps.lock().unwrap() = stamp_at(MIDNIGHT);
            sink.begin(0, RecordKind::RecvText)(quote_at(MIDNIGHT));
            panic!("source failed after the second quote");
        },
        |_| panic!("failed run cannot finish"),
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "paper source panicked");
    assert!(shutdown.load(Ordering::Relaxed));
    let dir = fs::read_dir(&root).unwrap().next().unwrap().unwrap().path();
    assert!(!dir.join("session.jsonl").exists());
    let partial = dir.join("session.jsonl.part");
    let rows = read_rows(&partial);
    assert!(rows.iter().all(|row| row["kind"] != "end"));
    assert_eq!(count(&rows, "action", "place"), 2);
    let diagnostics: Vec<_> = rows
        .iter()
        .filter(|row| row["kind"] == "diagnostic")
        .collect();
    assert_eq!(diagnostics.len(), 2);
    assert_eq!(diagnostics[1]["last_input"], "1");
    let raw = fs::read_dir(dir.join("loopback/19700102"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(raw.extension(), Some(OsStr::new("part")));
    let last = open_recording(&raw)
        .unwrap()
        .map_while(Result::ok)
        .last()
        .unwrap();
    assert_eq!(last.payload, quote_at(MIDNIGHT));
    assert!(check_session(&partial).starts_with("checkpoint 1970-01-02T00:00:00Z matches"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn paper_and_backtest_agree_on_decisions_and_analysis() {
    use std::process::Command;

    use hl_codec::rawlog::Record;

    let root = std::env::temp_dir().join(format!("hl-live-analysis-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let dir = create_directory(&root, ANCHOR).unwrap();
    let mut config = PaperConfig::from_toml(include_str!("../example.toml")).unwrap();
    let mut host = StrategyHost::new(config.build_fixed_spread().unwrap(), 1);
    let mut gateway = SimGateway::new(config.sim);
    let start = session_start(&config);
    let mut capture = Capture::new(&dir, &config.source, config.zstd_level, &start).unwrap();
    let mut session = Session::new(&start);
    let mut driver = IncrementalDriver::for_paper(&mut host, &mut gateway, &mut session);
    let quote = |time, bid: i64| {
        json!({"channel":"bbo","data":{"coin":start.coin,"time":ANCHOR / 1_000_000 + time,
            "bbo":[{"px":bid.to_string(),"sz":"1","n":1},{"px":(bid + 12).to_string(),"sz":"1","n":1}]}})
    };
    let trade = |time, side: &str, price: &str| {
        json!({"channel":"trades","data":[{"coin":start.coin,"side":side,"px":price,
            "time":ANCHOR / 1_000_000 + time,"tid":time,"sz":"0.00021",
            "hash":format!("0x{:064x}", time),"users":[format!("0x{:040x}",1),format!("0x{:040x}",2)]}]})
    };
    for (ms, payload) in [
        (0, json!({"event":"connected"})),
        (100, quote(100, 49994)),
        (600, quote(600, 49994)),
        (950, trade(950, "A", "49993")),
        (1000, quote(1000, 49992)),
        (1050, trade(1050, "B", "50007")),
        (1050, quote(1050, 49990)),
        (1500, quote(1500, 49990)),
        (2100, quote(2100, 49994)),
        (2400, json!({"event":"shutdown"})),
    ] {
        let record = Record {
            kind: if payload.get("event").is_some() {
                RecordKind::Meta
            } else {
                RecordKind::RecvText
            },
            recv_wall_ns: ANCHOR + ms * 1_000_000,
            recv_mono_ns: (ms * 1_000_000) as u64,
            payload: payload.to_string().into_bytes(),
        };
        let mut events = Vec::new();
        let item = Admitted {
            record,
            dropped_before: 0,
        };
        let origins = capture.record(&item, &mut events).unwrap();
        for (event, origin) in events.iter().zip(origins) {
            capture
                .capture_due_checkpoints(&mut driver, event.ts_local)
                .unwrap();
            driver.on_market_event_with_origin(event, &origin).unwrap();
        }
        capture.append(driver.take_session_lines()).unwrap();
        if ms == 2100 {
            fs::copy(dir.join("session.jsonl.part"), dir.join("open.part")).unwrap();
        }
    }
    let trace = driver.finish(capture.stop().unwrap()).unwrap();
    capture
        .seal(&mut session, trace, host.orders().len())
        .unwrap();

    let rows = read_rows(&dir.join("session.jsonl"));
    assert_eq!(count(&rows, "report", "filled"), 2);
    let manifest = rows.last().unwrap()["manifest"].as_array().unwrap();
    let run = |args: &[&str]| {
        let output = Command::new(support::checker())
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let mut args = vec![
        "run",
        "--coin",
        &start.coin,
        "--half-spread",
        "6",
        "--qty",
        "0.00042",
        "--order-latency-ms",
        "400",
        "--report-latency-ms",
        "250",
        "--maker-fee-bps",
        "1.5",
        "--session-out",
        "backtest.jsonl",
    ];
    args.extend(manifest.iter().map(|entry| entry["path"].as_str().unwrap()));
    run(&args);
    let replay = read_rows(&dir.join("backtest.jsonl"));
    for key in [
        "network",
        "coin",
        "instrument",
        "strategy_name",
        "strategy_tag",
        "strategy",
        "sim",
        "rules",
    ] {
        assert_eq!(rows[0][key], replay[0][key], "{key}");
    }
    let decisions = |name: &str| {
        fs::read_to_string(dir.join(name))
            .unwrap()
            .split_inclusive('\n')
            .filter(|line| {
                line.starts_with(r#"{"kind":"action","#) || line.starts_with(r#"{"kind":"report","#)
            })
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(decisions("session.jsonl"), decisions("backtest.jsonl"));

    let analyze = |name: &str, out: &str| {
        run(&["analyze", "--session", name, "--out", out]);
        serde_json::from_slice::<Value>(&fs::read(dir.join(out).join("metrics.json")).unwrap())
            .unwrap()
    };
    let mut paper = analyze("session.jsonl", "paper");
    let mut backtest = analyze("backtest.jsonl", "backtest");
    assert_eq!(paper["identity"]["driver"], "paper");
    assert_eq!(backtest["identity"]["driver"], "backtest");
    assert_eq!(paper["profit"]["price_move"], "-0.00042");
    assert_eq!(paper["orders"]["at_best_share"], "1.000000");
    paper.as_object_mut().unwrap().remove("identity");
    backtest.as_object_mut().unwrap().remove("identity");
    assert_eq!(paper, backtest);
    assert_eq!(
        fs::read(dir.join("paper/fills.csv")).unwrap(),
        fs::read(dir.join("backtest/fills.csv")).unwrap()
    );

    let prefix = analyze("open.part", "prefix");
    assert_eq!(
        prefix["identity"]["checkpoint_cutoff_ns"],
        MIDNIGHT.to_string()
    );
    assert_eq!(prefix["markouts"][4]["horizon_ms"], 1000);
    assert_eq!(prefix["markouts"][4]["fills"], 1);
    assert_eq!(paper["markouts"][4]["fills"], 2);
    fs::remove_dir_all(root).unwrap();
}

struct Fixture {
    stamps: Arc<Mutex<Stamp>>,
    partial: PathBuf,
}

impl Fixture {
    fn set_time(&self, wall_ns: i64, mono_ns: u64) {
        *self.stamps.lock().expect("clock") = Stamp { wall_ns, mono_ns };
    }

    fn wait_rows(&self, ready: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let rows = read_rows(&self.partial);
            if ready(&rows) {
                return rows;
            }
            assert!(Instant::now() < deadline, "missing session rows: {rows:?}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn fill_at_midnight(&self, socket: &mut WebSocket<TcpStream>) -> Vec<Value> {
        trade(socket, (MIDNIGHT / 1_000_000) as u64, 1, "0.5");
        bbo(socket, (MIDNIGHT / 1_000_000 + 1) as u64, "98", "102");
        self.wait_rows(|rows| count(rows, "report", "filled") == 1)
    }

    fn check_open_copy(&self) {
        let rows = self.wait_rows(|rows| rows.iter().any(|r| r["kind"] == "checkpoint"));
        let checkpoint = assert_checkpoint(&rows);
        let directory = self.partial.parent().expect("session directory");
        assert!(
            directory
                .join(checkpoint["manifest"][0]["path"].as_str().unwrap())
                .is_file()
        );
        let copy = directory.join("open-copy.jsonl.part");
        fs::copy(&self.partial, &copy).expect("copy while paper is running");
        assert_eq!(
            check_session(&copy),
            "checkpoint 1970-01-02T00:00:00Z matches (4 rows)\n"
        );
    }
}

fn assert_checkpoint(rows: &[Value]) -> &Value {
    let mut checkpoints = rows.iter().filter(|row| row["kind"] == "checkpoint");
    let checkpoint = checkpoints.next().expect("one midnight crossed");
    assert!(checkpoints.next().is_none());
    assert_eq!(checkpoint["cutoff_ns"], MIDNIGHT.to_string());
    // The first BBO placed both quotes. Only those two actions precede M.
    assert_eq!(checkpoint["last_seq"], "1");
    // Header, connecting, connected, two subscriptions, then the first BBO.
    assert_eq!(
        checkpoint["last_raw"],
        json!({"file_index":"0","record_index":"5"})
    );
    assert_eq!(
        checkpoint["late_print_misses"],
        json!({"trades":0,"qty":"0"})
    );
    assert_eq!(checkpoint["manifest"].as_array().unwrap().len(), 1);
    assert_eq!(checkpoint["manifest"][0]["file_seq"], "0");
    checkpoint
}

fn run_midnight(
    name: &str,
    running: impl FnOnce(&Fixture, &mut WebSocket<TcpStream>),
    sealed: impl FnOnce(&[Value]),
) -> ReplayTrace {
    let retained = (name == "data")
        .then(|| std::env::var_os("HL_TEST_MIDNIGHT_SESSION").map(PathBuf::from))
        .flatten();
    let root = retained.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("hl-live-midnight-{name}-{}", std::process::id()))
    });
    fs::create_dir(&root).expect("new test output directory");
    let listener = listener();
    let config = PaperConfig::from_toml(&config_text(&root, listener.local_addr().unwrap().port()))
        .expect("loopback settings");
    let stamps = Arc::new(Mutex::new(Stamp {
        wall_ns: ANCHOR,
        mono_ns: 0,
    }));
    let clock = PaperClock::controlled(ANCHOR, Arc::clone(&stamps));
    let shutdown = AtomicBool::new(false);
    let mut retained_trace = ReplayTrace::default();
    let session = thread::scope(|scope| {
        let worker = scope.spawn(|| {
            run_paper_with_clock(&config, &shutdown, clock, |trace| {
                retained_trace.clone_from(trace)
            })
        });
        let _stop_on_unwind = StopReader(&shutdown);
        let mut socket = connect(&listener);
        let directory = fs::read_dir(&root).unwrap().next().unwrap().unwrap().path();
        let fixture = Fixture {
            stamps,
            partial: directory.join("session.jsonl.part"),
        };
        bbo(&mut socket, (ANCHOR / 1_000_000) as u64, "98", "102");
        fixture.wait_rows(|rows| count(rows, "action", "place") == 2);
        running(&fixture, &mut socket);
        shutdown.store(true, Ordering::Relaxed);
        worker
            .join()
            .expect("paper thread")
            .expect("clean stop")
            .join("session.jsonl")
    });
    let rows = read_rows(&session);
    assert_checkpoint(&rows);
    assert_eq!(rows.last().unwrap()["kind"], "end");
    assert!(check_session(&session).starts_with("session matches"));
    sealed(&rows);
    if retained.is_none() {
        fs::remove_dir_all(root).expect("remove synthetic test directory");
    }
    retained_trace
}

fn with_rules_paper(
    anchor: i64,
    exercise: impl FnOnce(&Fixture, &mut WebSocket<TcpStream>, &AtomicBool),
    inspect: impl FnOnce(&Fixture, std::io::Result<PathBuf>),
) {
    let root = std::env::temp_dir().join(format!("hl-live-rules-{anchor}-{}", std::process::id()));
    fs::create_dir(&root).expect("new rules test directory");
    let listener = listener();
    let out_dir = root.join("runs");
    let port = listener.local_addr().unwrap().port();
    let settings = support::config_text_for_coin(&out_dir, port, "SYNTH")
        .replace("qty_base = \"1\"", "qty_base = \"1.001\"");
    let rules = root.join("rules.json");
    fs::write(&rules, support::SYNTH_RULES).unwrap();
    let config_path = root.join("paper.toml");
    fs::write(
        &config_path,
        format!("rules_file = \"rules.json\"\n{settings}"),
    )
    .unwrap();
    let config = PaperConfig::from_file(&config_path).expect("paper configuration");
    let stamps = Arc::new(Mutex::new(Stamp {
        wall_ns: anchor,
        mono_ns: 0,
    }));
    let clock = PaperClock::controlled(anchor, Arc::clone(&stamps));
    let shutdown = AtomicBool::new(false);
    thread::scope(|scope| {
        let worker = scope.spawn(|| run_paper_with_clock(&config, &shutdown, clock, |_| {}));
        let _stop_on_unwind = StopReader(&shutdown);
        let mut socket = support::connect_for_coin(&listener, "SYNTH");
        let directory = fs::read_dir(&out_dir)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let fixture = Fixture {
            stamps,
            partial: directory.join("session.jsonl.part"),
        };
        fs::remove_file(rules).expect("remove the rules before the first order");
        exercise(&fixture, &mut socket, &shutdown);
        let deadline = Instant::now() + TIMEOUT;
        while !worker.is_finished() {
            assert!(Instant::now() < deadline, "paper did not stop");
            thread::sleep(Duration::from_millis(5));
        }
        inspect(&fixture, worker.join().expect("paper thread"));
    });
    fs::remove_dir_all(root).expect("remove the synthetic session");
}

#[test]
fn dated_rules_check_open_and_sealed_paper_after_the_file_is_deleted() {
    with_rules_paper(
        199,
        |fixture, socket, shutdown| {
            // At 199 ns the size needs three decimals and the first version permits two.
            support::bbo_for_coin(socket, "SYNTH", 0, "98", "102");
            fixture.wait_rows(|rows| count(rows, "action", "place") == 2);
            support::trade_for_coin(socket, "SYNTH", 1, 1, "0.5");
            support::bbo_for_coin(socket, "SYNTH", 2, "98", "102");
            let rows = fixture.wait_rows(|rows| count(rows, "report", "rejected") == 2);
            let file: Value = serde_json::from_str(support::SYNTH_RULES).unwrap();
            assert_eq!(rows[0]["schema_version"], 2);
            assert_eq!(rows[0]["rules"], file["instruments"][0]["versions"]);
            for row in rows.iter().filter(|row| row["variant"] == "rejected") {
                assert_eq!(row["reason"], "invalid_order");
                assert_eq!(row["ts_exch_ns"], "199");
            }
            fixture.set_time(MIDNIGHT, (MIDNIGHT - 199) as u64);
            fixture.wait_rows(|rows| rows.iter().any(|row| row["kind"] == "checkpoint"));
            assert!(
                check_session(&fixture.partial)
                    .starts_with("checkpoint 1970-01-02T00:00:00Z matches")
            );
            shutdown.store(true, Ordering::Relaxed);
        },
        |_, result| {
            let session = result.expect("sealed run").join("session.jsonl");
            assert!(check_session(&session).starts_with("session matches"));
        },
    );
}

#[test]
fn loopback_midnight_data_waits_for_sealed_raw_and_checks_open_copy() {
    run_midnight(
        "data",
        |fixture, socket| {
            // Exchange time closes the old day while raw wall time stays in its old hour.
            let rows = fixture.fill_at_midnight(socket);
            assert!(
                rows.iter()
                    .any(|r| r["kind"] == "report" && r["ts_local_ns"] == "86400000000000")
            );
            assert!(rows.iter().all(|r| r["kind"] != "checkpoint"));
            let day = fixture.partial.parent().unwrap().join("loopback/19700101");
            assert!(
                fs::read_dir(day)
                    .unwrap()
                    .any(|p| p.unwrap().path().extension() == Some(OsStr::new("part")))
            );
            fixture.set_time(MIDNIGHT + 2_000_000, 2_002_000_000);
            fixture.check_open_copy();
        },
        |rows| {
            let end = rows.last().unwrap();
            assert_eq!(end["manifest"].as_array().unwrap().len(), 2);
            assert_eq!(end["pnl"]["position"], "0.5");
        },
    );
}

#[test]
fn loopback_paper_trace_retains_only_fills() {
    let trace = run_midnight(
        "trace",
        |fixture, socket| {
            fixture.fill_at_midnight(socket);
            fixture.set_time(MIDNIGHT + 2_000_000, 2_002_000_000);
        },
        |rows| {
            assert_eq!(count(rows, "action", "place"), 2);
            assert_eq!(count(rows, "report", "accepted"), 2);
            assert_eq!(count(rows, "report", "filled"), 1);
        },
    );
    let fills = trace
        .order_events
        .iter()
        .filter(|report| matches!(report.kind, OrderEventKind::Filled(_)))
        .count();
    assert_eq!(
        (trace.actions.len(), trace.order_events.len() - fills, fills),
        (0, 0, 1),
        "retained actions, non-fill reports and fills"
    );
}

#[test]
fn loopback_quiet_midnight_publishes_without_another_frame() {
    run_midnight(
        "quiet",
        |fixture, _| {
            fixture.set_time(MIDNIGHT, 2_000_000_000);
            fixture.check_open_copy();
        },
        |rows| assert_eq!(count(rows, "report", "accepted"), 0),
    );
}

#[test]
fn loopback_stop_after_midnight_seals_the_due_checkpoint_before_end() {
    run_midnight(
        "stop",
        |fixture, _| {
            // Shutdown crosses midnight on the process clock. The old wall hour's
            // raw file can only seal in the finalizer.
            fixture.set_time(ANCHOR, 2_000_000_001);
        },
        |rows| {
            let end = rows.last().unwrap();
            assert_eq!(end["stop_ns"], (MIDNIGHT + 1).to_string());
            assert_eq!(end["manifest"], assert_checkpoint(rows)["manifest"]);
        },
    );
}

#[test]
fn trade_proving_a_99_ns_placement_stops_paper_when_rules_start_at_100_ns() {
    with_rules_paper(
        99,
        |fixture, socket, _| {
            support::bbo_for_coin(socket, "SYNTH", 0, "98", "102");
            fixture.wait_rows(|rows| count(rows, "action", "place") == 2);
            support::trade_for_coin(socket, "SYNTH", 1, 1, "0.5");
        },
        |fixture, result| {
            let error = result.expect_err("placement takes effect before the first version");
            assert_eq!(
                error.to_string(),
                "testnet SYNTH: instrument 3509668803 at effect time 99 ns: rule coverage starts at 100 ns"
            );
            let directory = fixture.partial.parent().expect("paper run directory");
            assert!(!directory.join("session.jsonl").exists());
            let rows = read_rows(&fixture.partial);
            assert!(
                rows.iter()
                    .all(|row| row["kind"] != "end" && row["kind"] != "report")
            );
            let day = directory.join("loopback/19700101");
            assert!(fs::read_dir(day).expect("raw source").any(|entry| {
                entry
                    .expect("raw file")
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".hlrec.zst.part")
            }));
        },
    );
}

#[test]
fn module_checkpoint_replays_after_a_fill_and_later_failure_or_clean_seal() {
    use crate::run_session;

    const MS: i64 = 1_000_000;
    let original = support::wasm::example("paper_probe");
    for mode in ["panic", "seal"] {
        let root =
            std::env::temp_dir().join(format!("hl-live-module-{mode}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let runs = root.join("runs");
        let module = root.join("paper.wasm");
        fs::copy(&original, &module).unwrap();
        let path = root.join("paper.toml");
        let listener = listener();
        fs::write(
            &path,
            support::module_settings(&runs, listener.local_addr().unwrap().port(), mode),
        )
        .unwrap();
        let stamps = Arc::new(Mutex::new(Stamp {
            wall_ns: ANCHOR,
            mono_ns: 0,
        }));
        let clock = PaperClock::controlled(ANCHOR, Arc::clone(&stamps));
        let shutdown = AtomicBool::new(false);
        thread::scope(|scope| {
            let worker = thread::Builder::new()
                .stack_size(8 << 20)
                .spawn_scoped(scope, || {
                    let mut config = PaperConfig::read(&path)?;
                    let strategy = config.build_module()?;
                    let identity = strategy.identity().clone();
                    run_session(
                        &config,
                        strategy,
                        SessionStrategy::Module(&identity),
                        &shutdown,
                        clock,
                        |_| {},
                    )
                })
                .unwrap();
            let _stop_on_unwind = StopReader(&shutdown);
            let mut socket = connect(&listener);
            let dir = fs::read_dir(&runs).unwrap().next().unwrap().unwrap().path();
            let fixture = Fixture {
                stamps,
                partial: dir.join("session.jsonl.part"),
            };

            // Only the original bytes in memory may serve subsequent callbacks.
            fs::write(&module, b"replacement").unwrap();
            bbo(&mut socket, (ANCHOR / MS) as u64, "98", "102");
            fixture.wait_rows(|rows| count(rows, "action", "place") == 1);
            let before = support::check_module(&fixture.partial, &original);
            assert_eq!(before.status.code(), Some(1));
            assert!(String::from_utf8_lossy(&before.stderr).contains("nothing to check yet"));
            trade(&mut socket, (ANCHOR / MS + 1) as u64, 1, "0.5");
            bbo(&mut socket, (ANCHOR / MS + 2) as u64, "98", "102");
            fixture.wait_rows(|rows| count(rows, "report", "filled") == 1);
            fixture.set_time(MIDNIGHT + MS, (MIDNIGHT + MS - ANCHOR) as u64);
            let rows = fixture.wait_rows(|rows| rows.iter().any(|row| row["kind"] == "checkpoint"));
            let cp = rows.iter().find(|r| r["kind"] == "checkpoint").unwrap();
            let manifest_path = cp["manifest"][0]["path"].as_str().unwrap();
            assert!(dir.join(manifest_path).is_file());
            let open = support::check_module(&fixture.partial, &original);
            assert!(
                open.status.success(),
                "{}",
                String::from_utf8_lossy(&open.stderr)
            );
            assert!(
                String::from_utf8_lossy(&open.stdout)
                    .starts_with("checkpoint 1970-01-02T00:00:00Z matches")
            );

            bbo(&mut socket, (MIDNIGHT / MS + 2) as u64, "97", "103");
            if mode == "seal" {
                fixture.wait_rows(|rows| {
                    rows.iter()
                        .any(|r| r["kind"] == "timer_set" && r["timer_id"] == "1234")
                });
                shutdown.store(true, Ordering::Relaxed);
            }
            let result = worker.join().expect("paper thread");
            if mode == "panic" {
                let error = result.expect_err("failed market callback");
                assert!(
                    matches!(
                        error
                            .get_ref()
                            .and_then(|e| e.downcast_ref::<hl_run::ReplayError>()),
                        Some(hl_run::ReplayError::Strategy(_))
                    ),
                    "{error}"
                );
                let rows = read_rows(&fixture.partial);
                assert_eq!(count(&rows, "report", "filled"), 1);
                assert_eq!(rows.iter().filter(|r| r["kind"] == "checkpoint").count(), 1);
                assert!(
                    rows.iter()
                        .all(|r| r["kind"] != "end" && r["kind"] != "timer_set")
                );
                assert!(!dir.join("session.jsonl").exists());
                let part = fs::read_dir(dir.join("loopback/19700102"))
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .find(|p| p.extension() == Some(OsStr::new("part")))
                    .unwrap();
                assert!(
                    hl_recorder::open_recording(&part)
                        .unwrap()
                        .map_while(Result::ok)
                        .any(|r| String::from_utf8_lossy(&r.payload).contains("\"97\""))
                );
                let checked = support::check_module(&fixture.partial, &original);
                assert!(
                    checked.status.success(),
                    "{}",
                    String::from_utf8_lossy(&checked.stderr)
                );
                assert_eq!(checked.stdout, open.stdout);
            } else {
                let sealed = result.unwrap().join("session.jsonl");
                let checked = support::check_module(&sealed, &original);
                assert!(
                    checked.status.success(),
                    "{}",
                    String::from_utf8_lossy(&checked.stderr)
                );
                assert!(String::from_utf8_lossy(&checked.stdout).starts_with("session matches"));
            }
        });
        fs::remove_dir_all(root).unwrap();
    }
}
