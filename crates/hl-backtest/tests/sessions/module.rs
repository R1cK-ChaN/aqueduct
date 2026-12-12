//! Compare every engine decision and account entry across the native and Wasm ABIs.

use super::*;
use hl_codec::hyperliquid::instrument_id;
use hl_rules::RuleVersion;
use hl_run::ReplayTrace;
use hl_run::pnl::PnlSummary;
use hl_run::session::ModuleIdentity;
use hl_strategy::StrategyFactory;
use hl_wasm_host::ModuleStrategy;

#[path = "../../../../templates/strategy/quoter/src/lib.rs"]
mod template;

fn run<S: Strategy>(
    strategy: S,
    start: &SessionStart,
    identity: &ModuleIdentity,
    recording: &Recording,
    manifest: Vec<ManifestEntry>,
) -> (Session, ReplayTrace, PnlSummary) {
    let config = SimConfig::from_parameters(&start.sim).expect("test config");
    let (mut host, mut sim) = match start.rule_book().expect("test rules") {
        Some(book) => (
            StrategyHost::with_rules(strategy, start.strategy_tag, book.clone()),
            SimGateway::with_rules(config, book),
        ),
        None => (
            StrategyHost::new(strategy, start.strategy_tag),
            SimGateway::new(config),
        ),
    };
    let stop = recording.stop_time.expect("complete fixture");
    let mut session = Session::with_module(start, identity);
    let trace = replay_with_session(
        &mut host,
        &mut sim,
        &recording.events,
        &recording.origins,
        stop,
        &mut session,
    )
    .expect("template replay");
    let pnl = hl_run::pnl::summarize(start.instrument, &recording.events, &trace.order_events)
        .expect("fixture accounting");
    session.finish(&SessionEnd {
        stop,
        last_raw: recording.last_position,
        manifest,
        pnl,
        open_orders: host.orders().len(),
        pending: trace.pending_at_end,
        late_print_misses: trace.late_print_misses,
    });
    (session, trace, pnl)
}

fn compare_template(mut start: SessionStart, file: PathBuf, qty: &str) -> (Session, ReplayTrace) {
    let path = wasm::example("touch_quote");
    let parameters = vec![("qty_base".to_owned(), qty.to_owned())];
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            let recording =
                read_recordings(std::slice::from_ref(&file), start.network, &start.coin)
                    .expect("load recording");
            let manifest = vec![ManifestEntry {
                path: file
                    .file_name()
                    .expect("filename")
                    .to_str()
                    .expect("UTF-8 fixture name")
                    .into(),
                sha256: independent_hash(&file),
                file_seq: recording.files[0].1,
            }];
            let native = template::TouchQuoteFactory
                .build(start.instrument, &parameters)
                .expect("native template");
            let guest = ModuleStrategy::load(
                &path,
                Some(template::TouchQuoteFactory::NAME),
                start.strategy_tag,
                start.instrument,
                &parameters,
            )
            .expect("SDK template");
            assert_eq!(guest.parameters, native.parameters);
            start.strategy_name = template::TouchQuoteFactory::NAME.into();
            start.strategy = native.parameters;
            let identity = guest.strategy.identity().clone();
            let (native_session, native_trace, native_pnl) = run(
                native.strategy,
                &start,
                &identity,
                &recording,
                manifest.clone(),
            );
            let (module_session, module_trace, module_pnl) =
                run(guest.strategy, &start, &identity, &recording, manifest);
            assert_eq!(module_trace, native_trace);
            assert_eq!(module_pnl, native_pnl);
            assert_eq!(module_session.lines(), native_session.lines());
            let rows = rows(&module_session.lines().concat());
            assert!(rows.iter().any(|r| r["kind"] == "timer_set"));
            assert!(rows.iter().any(|r| r["kind"] == "timer_fired"));
            assert!(
                rows.iter()
                    .any(|r| r["kind"] == "action" && r["variant"] == "place")
            );
            (module_session, module_trace)
        })
        .expect("spawn module thread")
        .join()
        .expect("template replay")
}

#[test]
fn module_start_uses_the_shared_reader_fixture_bytes() {
    let path = wasm::example("touch_quote");
    let artifact = hl_wasm_host::ModuleArtifact::read(&path).expect("read the template module");
    let identity = artifact.identity();
    // The fixture has a fixed artifact digest and target so readers on
    // every architecture consume the same bytes.
    let expected = include_str!("../fixtures/v5-start.jsonl")
        .replace(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            identity.module_sha256.as_str(),
        )
        .replace("aarch64-apple-darwin", identity.runtime_target);
    assert_eq!(Session::with_module(&start(), identity).lines(), [expected]);
}

#[test]
fn template_module_matches_the_public_recording_row_for_row() {
    let directory = Fixture::empty();
    let file = directory.directory.join("sample.hlrec.zst");
    let raw = include_bytes!("../../../hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec");
    fs::write(
        &file,
        zstd::stream::encode_all(&raw[..], 1).expect("compress public fixture"),
    )
    .expect("write fixture");
    let build = hl_backtest::build_identity();
    let start = SessionStart {
        commit: build.commit,
        dirty: build.dirty,
        strategy_tag: 1,
        coin: "PONS".to_owned(),
        instrument: instrument_id(Network::Mainnet, "PONS"),
        sim: SimConfig {
            order_latency: Duration::from_millis(400),
            report_latency: Duration::from_millis(250),
            maker_fee: "0.00015".parse().expect("1.5 bps"),
            ..sim_config()
        }
        .parameters(),
        ..start()
    };
    let (reference, _) = compare_template(start, file, "500.00");
    let output = Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
        .current_dir(&directory.directory)
        .args(["run", "--coin", "PONS", "--strategy-module"])
        .arg(wasm::example("touch_quote"))
        .args([
            "--param.qty_base",
            "500.00",
            "--order-latency-ms",
            "400",
            "--report-latency-ms",
            "250",
            "--maker-fee-bps",
            "1.5",
            "--session-out",
            "session.jsonl",
            "sample.hlrec.zst",
        ])
        .output()
        .unwrap();
    assert_success(&output);
    let path = directory.directory.join("session.jsonl");
    let bytes = fs::read(&path).unwrap();
    assert_eq!(bytes, reference.lines().concat().as_bytes());
    let checked = Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
        .args(["run", "--check-session"])
        .arg(&path)
        .arg("--strategy-module")
        .arg(wasm::example("touch_quote"))
        .output()
        .unwrap();
    assert_success(&checked);
    assert_eq!(
        checked.stdout,
        format!("session matches ({} rows)\n", reference.lines().len()).as_bytes()
    );
}

#[test]
fn template_module_matches_dated_rejections_and_subsequent_fills() {
    let directory = Fixture::empty();
    let file = write_recording(
        &directory.directory,
        "dated.hlrec.zst",
        &[
            header(0),
            metadata(0, "connected"),
            bbo(1, "98", "102"),
            bbo(4, "98", "102"),
            bbo(7, "98", "102"),
            sell_trade(10, "97"),
            bbo(13, "98", "102"),
        ],
        false,
    );
    let start = SessionStart {
        rules: vec![
            RuleVersion::new(Timestamp::EPOCH, 2, 17).expect("first version"),
            RuleVersion::new(Timestamp::from_millis(6), 3, 21).expect("second version"),
        ],
        ..start()
    };
    let (_, trace) = compare_template(start, file, "1.001");
    assert!(trace.order_events.iter().any(|r| matches!(
        r.kind,
        OrderEventKind::Rejected {
            reason: hl_types::RejectReason::InvalidOrder
        }
    )));
    assert!(
        trace
            .order_events
            .iter()
            .any(|r| matches!(r.kind, OrderEventKind::Filled(_)))
    );
}

#[test]
fn rejected_module_callback_keeps_gateway_and_session_empty_and_stops_the_driver() {
    let path = wasm::example("state_probe");
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            let start = start();
            let built = ModuleStrategy::load(
                &path,
                None,
                start.strategy_tag,
                start.instrument,
                &[("invalid_suffix".to_owned(), "true".to_owned())],
            )
            .expect("load probe");
            let mut host = StrategyHost::new(built.strategy, start.strategy_tag);
            let mut sim = SimGateway::new(sim_config());
            let mut session = Session::new(&start);
            let mut driver =
                hl_run::IncrementalDriver::with_session(&mut host, &mut sim, &mut session);
            let at = Timestamp::from_nanos(1);
            let market = hl_types::MarketEvent {
                instrument: start.instrument,
                ts_exch: at,
                ts_local: at,
                kind: MarketEventKind::Bbo(hl_types::Bbo::default()),
            };
            let error = driver.on_market_event(&market).expect_err("invalid suffix");
            assert!(matches!(error, hl_run::ReplayError::Strategy(_)));
            assert!(error.to_string().contains("never issued"), "{error}");
            assert_eq!(driver.on_market_event(&market), Err(error.clone()));
            assert_eq!(driver.close_through(at), Err(error.clone()));
            assert_eq!(driver.checkpoint_before(at), Err(error.clone()));
            assert_eq!(driver.finish(at), Err(error));
            assert_eq!(session.lines().len(), 1, "only the start row");
            assert_eq!(sim.pending_actions(), 0);
            assert_eq!(sim.undelivered_reports(), 0);
            assert!(host.orders().is_empty());
        })
        .expect("execution thread")
        .join()
        .expect("probe run");
}
