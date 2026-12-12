//! Removing or changing later input must leave every earlier session row intact.

use super::*;

fn synthetic_recording(price_shift: i64) -> Vec<Record> {
    let mut records = vec![header(0)];
    for round in 0..11 {
        let base = round * 30;
        let bid = 50 + round * 3 + price_shift;
        let ask = bid + 2;
        let level = |px: i64| json!([{"px":px.to_string(),"sz":"0.25","n":1}]);
        records.push(record(
            RecordKind::RecvText,
            base + 1,
            json!({"channel":"l2","data":{"s":{"coin":"BTC","time":base+1,
                "levels":[level(bid),level(ask)]}}}),
        ));
        records.push(bbo(base + 4, &bid.to_string(), &ask.to_string()));
        // First prove the placements. An at-price print exercises queue
        // depletion, then a through print can fill under either model.
        // The last print arrives late, with an earlier exchange timestamp.
        for (received, exchanged, price) in [
            (8, 8, bid + 1),
            (16, 15, bid),
            (21, 20, bid - 1),
            (25, 13, bid - 2),
        ] {
            let mut trade = sell_trade(base + exchanged, &price.to_string());
            trade.recv_wall_ns = Timestamp::from_millis(base + received).as_nanos();
            records.push(trade);
        }
    }
    records
}

// Stratify the deterministic sample so there are early, middle and late
// cuts, with at least one complete round on either side of every cut.
fn cuts(records: usize) -> [usize; 3] {
    let width = records / 5;
    let mut seed = 86_u32;
    std::array::from_fn(|band| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (band + 1) * width + seed as usize % width
    })
}

fn first_difference(prefix: &[String], candidate: &[String]) -> Option<usize> {
    prefix
        .iter()
        .enumerate()
        .position(|(i, row)| Some(row) != candidate.get(i))
}

fn module_session(
    fixture: &Fixture,
    records: &[Record],
    module: &Path,
    model: &str,
    order_ms: &str,
    report_ms: &str,
    decoded: bool,
) -> (Vec<String>, Value) {
    let recording = write_recording(&fixture.directory, "input.hlrec.zst", records, false);
    let session = fixture.directory.join("run.jsonl");
    let mut command = Command::new(env!("CARGO_BIN_EXE_hl-backtest"));
    command.arg("run");
    if decoded {
        let directory = fixture.directory.join("decoded");
        decode(&directory, std::slice::from_ref(&recording));
        command.arg("--decoded").arg(directory);
    }
    let output = command
        .arg("--strategy-module")
        .arg(module)
        .args([
            "--coin",
            "BTC",
            "--fill-model",
            model,
            "--order-latency-ms",
            order_ms,
            "--report-latency-ms",
            report_ms,
            "--maker-fee-bps",
            "0",
            "--session-out",
        ])
        .arg(&session)
        .arg(recording)
        .output()
        .expect("execute shipped backtester");
    assert_success(&output);
    if decoded {
        assert!(String::from_utf8_lossy(&output.stderr).contains("decoded_files=1/1"));
    }
    let text = fs::read_to_string(&session).expect("read sealed session");
    fs::remove_file(session).expect("clear output between runs");
    // The end row commits to the whole input (stop, digest, terminal P&L).
    // Keep every other byte, including the v5 start and line terminators.
    let mut lines: Vec<_> = text.split_inclusive('\n').map(str::to_owned).collect();
    let end: Value = serde_json::from_str(&lines.pop().expect("end row")).expect("JSON end");
    assert_eq!(end["kind"], "end");
    assert_eq!(
        end["stop_ns"],
        records
            .last()
            .expect("nonempty recording")
            .recv_wall_ns
            .to_string()
    );
    let summary = serde_json::from_slice(&output.stdout).expect("backtest summary");
    (lines, summary)
}

fn assert_activity(lines: &[String]) {
    let rows = rows(&lines.concat());
    assert_eq!(rows[0]["schema_version"], 5);
    for (kind, variant) in [
        ("action", "place"),
        ("action", "modify"),
        ("action", "cancel"),
        ("report", "accepted"),
        ("report", "modified"),
        ("report", "canceled"),
        ("report", "filled"),
    ] {
        assert!(
            rows.iter()
                .any(|r| r["kind"] == kind && r["variant"] == variant),
            "missing {kind} {variant}"
        );
    }
    for kind in ["timer_set", "timer_fired"] {
        assert!(rows.iter().any(|r| r["kind"] == kind), "missing {kind}");
    }
}

#[test]
fn module_decisions_are_independent_of_the_recording_suffix() {
    for decoded in [false, true] {
        compare_suffixes(decoded);
    }
}

fn compare_suffixes(decoded: bool) {
    let fixture = Fixture::empty();
    let module = wasm::example("receipt_probe");
    let original = synthetic_recording(0);
    let different_prices = synthetic_recording(37);
    for model in [hl_sim::MODEL_NAME, hl_sim::QUEUE_MODEL_NAME] {
        for (order_ms, report_ms) in [("0", "0"), ("2", "3")] {
            let run = |input: &[Record]| {
                module_session(
                    &fixture, input, &module, model, order_ms, report_ms, decoded,
                )
            };
            let (full, summary) = run(&original);
            assert_activity(&full);
            assert_eq!(summary["fill_model"], model);
            if model == hl_sim::QUEUE_MODEL_NAME {
                assert!(
                    summary["queue"]["at_price_fills"].as_u64().expect("count") > 0,
                    "no at-price fill after consuming displayed depth",
                );
            }
            for cut in cuts(original.len()) {
                let (prefix, _) = run(&original[..cut]);
                let mut altered = original[..cut].to_vec();
                altered.extend_from_slice(&different_prices[cut..]);
                let (changed, _) = run(&altered);
                let case = format!("{model}, latency {order_ms}/{report_ms} ms, cut {cut}");
                assert_eq!(first_difference(&prefix, &full), None, "{case}: full");
                assert_eq!(first_difference(&prefix, &changed), None, "{case}: altered");
                assert!(prefix.len() > 1 && prefix.len() < full.len(), "{case}");
                // Prove the replacement changes actual decisions after the cut.
                assert!(first_difference(&full, &changed).is_some(), "{case}");
            }
        }
    }
}

// A negative control constructed entirely in this test. Its first order
// uses the final trade price supplied by the test before replay starts.
struct KnownClose(Px);

impl Strategy for KnownClose {
    fn on_event(&mut self, _ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        if matches!(event, Event::Market(m) if matches!(m.kind, MarketEventKind::Bbo(_))) {
            actions.place(order(Side::Buy, self.0, "1"));
        }
    }
}

fn preview_session(
    fixture: &Fixture,
    records: &[Record],
    decoded: bool,
    queue: bool,
) -> Vec<String> {
    let file = write_recording(&fixture.directory, "preview.hlrec.zst", records, false);
    let recording = if decoded {
        let directory = fixture.directory.join("decoded");
        decode(&directory, std::slice::from_ref(&file));
        let result = hl_backtest::recording::read_recordings_decoded(
            &[file],
            Network::Mainnet,
            "BTC",
            &directory,
        )
        .expect("read decoded fixture");
        assert_eq!(result.decoded_files, 1);
        result
    } else {
        read_recordings(&[file], Network::Mainnet, "BTC").expect("read fixture")
    };
    let last = recording
        .events
        .iter()
        .rev()
        .find_map(|event| match &event.kind {
            MarketEventKind::Trade(trade) => Some(trade.px),
            _ => None,
        })
        .expect("at least one trade before cut");
    let mut sim = SimGateway::new(sim_config());
    if queue {
        sim = sim.with_queue(hl_sim::QueueSettings::F0);
    }
    let mut start = start();
    start.sim_model = sim.model_name().into();
    start.sim = sim.parameters();
    let mut host = StrategyHost::new(KnownClose(last), start.strategy_tag);
    let mut session = Session::new(&start);
    replay_with_session(
        &mut host,
        &mut sim,
        &recording.events,
        &recording.origins,
        recording.stop_time.expect("stop"),
        &mut session,
    )
    .expect("replay negative control");
    session.take_lines()
}

#[test]
fn the_prefix_check_catches_a_native_strategy_given_the_last_price_at_every_cut() {
    for decoded in [false, true] {
        for queue in [false, true] {
            check_negative_control(decoded, queue);
        }
    }
}

fn check_negative_control(decoded: bool, queue: bool) {
    let fixture = Fixture::empty();
    let records = synthetic_recording(0);
    let full = preview_session(&fixture, &records, decoded, queue);
    for cut in cuts(records.len()) {
        let prefix = preview_session(&fixture, &records[..cut], decoded, queue);
        let i = first_difference(&prefix, &full).expect("look-ahead escaped prefix check");
        let a: Value = serde_json::from_str(&prefix[i]).expect("prefix decision");
        let b: Value = serde_json::from_str(&full[i]).expect("full decision");
        assert_eq!(a["variant"], "place");
        assert_eq!(b["variant"], "place");
        assert_ne!(a["px"], b["px"], "cut {cut}");
    }
}
