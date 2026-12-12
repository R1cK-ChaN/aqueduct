use super::*;
use hl_book::{DiffOutcome, L2Book};
use hl_types::Level;

fn export(fixture: &Fixture, coin: &str, out: &str, flags: &[&str], files: &[PathBuf]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
        .current_dir(&fixture.directory)
        .args(["market", "--coin", coin, "--out", out])
        .args(flags)
        .args(files)
        .output()
        .expect("run market export");
    assert_success(&output);
    let path = fixture.directory.join(out).join("index.json");
    serde_json::from_slice(&fs::read(path).expect("read market index")).expect("JSON index")
}

fn rows(directory: &Path, chunk: &Value) -> Vec<Value> {
    let path = directory.join(chunk["file"].as_str().expect("chunk file name"));
    let text = fs::read_to_string(&path).expect("read UTF-8 chunk");
    assert!(text.ends_with('\n'));
    assert_eq!(chunk["bytes"], text.len());
    assert_eq!(chunk["sha256"], independent_hash(&path));
    let rows: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("JSON market row"))
        .collect();
    for kind in ["depth", "quote", "trade", "gap"] {
        let count = rows
            .iter()
            .filter(|row| row["kind"] == kind && row["carried"] != true)
            .count();
        assert_eq!(chunk["counts"][kind], count);
    }
    rows
}

fn check_levels(actual: &Value, expected: &[Level]) {
    let levels = actual.as_array().expect("array of price levels");
    assert_eq!(levels.len(), expected.len());
    for (level, expected) in levels.iter().zip(expected) {
        assert_eq!(level.as_array().expect("price level").len(), 3);
        assert_eq!(level[0], expected.px.to_string());
        assert_eq!(level[1], expected.qty.to_string());
        if expected.orders == 0 {
            assert!(level[2].is_null());
        } else {
            assert_eq!(level[2], expected.orders);
        }
    }
}

#[test]
fn public_recording_matches_the_run_summary_and_every_book_update() {
    let fixture = Fixture::empty();
    let files = [fixture.public_recording()];
    let index = export(&fixture, "PONS", "market", &[], &files);
    assert_eq!(index["chunk_ms"], 300_000);
    assert_eq!(index["coin"], "PONS");
    assert_eq!(index["network"], "mainnet");
    assert_eq!(index["commit"], hl_backtest::build_identity().commit);
    assert_eq!(
        index["recordings"],
        json!([{"name": "sample.hlrec.zst", "sha256": independent_hash(&files[0])}])
    );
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
        .args(["--maker-fee-bps", "1.5"])
        .args(&files)
        .output()
        .unwrap();
    assert_success(&run);
    let summary: Value = serde_json::from_slice(&run.stdout).unwrap();
    let chunks = index["chunks"].as_array().unwrap();
    let total = |kind: &str| {
        chunks
            .iter()
            .map(|chunk| chunk["counts"][kind].as_u64().unwrap())
            .sum::<u64>()
    };
    assert_eq!(total("quote"), summary["events"]["bbo"]);
    assert_eq!(total("trade"), summary["events"]["trades_live"]);
    assert_eq!(total("gap"), summary["events"]["feed_gaps"]);
    assert_eq!(
        total("depth"),
        summary["book"]["snapshots"].as_u64().unwrap()
            + summary["book"]["diffs_applied"].as_u64().unwrap()
    );

    let recording = read_recordings(&files, Network::Mainnet, "PONS").unwrap();
    let mut book = L2Book::new();
    let mut depths = chunks
        .iter()
        .flat_map(|chunk| rows(&fixture.directory.join("market"), chunk))
        .filter(|row| row["kind"] == "depth" && row["carried"] != true);
    for event in &recording.events {
        let outcome = book.apply(event).unwrap();
        if matches!(event.kind, MarketEventKind::L2Snapshot(_))
            || outcome == Some(DiffOutcome::Applied)
        {
            let row = depths.next().expect("one full book per update");
            assert_eq!(row["ts_exch_ns"], event.ts_exch.as_nanos().to_string());
            assert_eq!(row["ts_local_ns"], event.ts_local.as_nanos().to_string());
            check_levels(&row["bids"], book.bids());
            check_levels(&row["asks"], book.asks());
        }
    }
    assert!(depths.next().is_none());
}

#[test]
fn files_in_replay_order_and_quotes_without_depth() {
    let fixture = Fixture::new();
    let files = [fixture.files[1].clone(), fixture.files[0].clone()];
    let index = export(
        &fixture,
        "BTC",
        "market/",
        &["--network", "mainnet", "--"],
        &files,
    );
    assert_eq!(
        index["recordings"],
        json!([
            {"name":"first.hlrec.zst", "sha256":fixture.hashes[0]},
            {"name":"second.hlrec.zst", "sha256":fixture.hashes[1]}
        ])
    );
    assert_eq!(index["depth_spans"], json!([]));
    let chunk = &index["chunks"][0];
    assert_eq!(
        chunk["counts"],
        json!({"depth":0, "quote":6, "trade":1, "gap":5})
    );
    let events = rows(&fixture.directory.join("market"), chunk);
    assert_eq!(events.last().unwrap()["cause"], "truncated");
}

#[test]
fn each_chunk_matches_the_same_window_of_the_full_recording() {
    let fixture = Fixture::empty();
    check_chunk_windows(&fixture, "PONS", &[fixture.public_recording()], 10_000);
    let without_depth = Fixture::new();
    check_chunk_windows(&without_depth, "BTC", &without_depth.files, 10);
}

fn check_chunk_windows(fixture: &Fixture, coin: &str, files: &[PathBuf], chunk_ms: i64) {
    let whole = export(fixture, coin, "whole", &["--chunk-ms", "86400000"], files);
    let all = rows(&fixture.directory.join("whole"), &whole["chunks"][0]);
    let flags = ["--chunk-ms", &chunk_ms.to_string()];
    let index = export(fixture, coin, "short", &flags, files);
    export(fixture, coin, "repeat", &flags, files);
    let short = fixture.directory.join("short");
    for entry in fs::read_dir(&short).expect("short export") {
        let entry = entry.expect("export entry");
        let other = fixture.directory.join("repeat").join(entry.file_name());
        assert_eq!(
            fs::read(entry.path()).expect("first export"),
            fs::read(other).expect("repeat export")
        );
    }
    assert_eq!(index["depth_spans"], whole["depth_spans"]);
    let chunks = index["chunks"].as_array().expect("chunk list");
    assert!(chunks.len() > 1);
    let time = |row: &Value| {
        row["ts_exch_ns"]
            .as_str()
            .expect("timestamp")
            .parse::<i64>()
            .expect("nanoseconds")
    };
    let width = chunk_ms * 1_000_000;
    let mut previous = None;
    let mut seen = 0;
    for chunk in chunks {
        let start = chunk["start_ms"].as_i64().expect("chunk start") * 1_000_000;
        assert_eq!(start % width, 0);
        let file = chunk["file"].as_str().expect("chunk name");
        assert!(previous.is_none_or(|(last, name)| last < start && name < file));
        previous = Some((start, file));

        let window = rows(&short, chunk);
        let carried = window.partition_point(|row| row["carried"] == true);
        let mut expected = Vec::new();
        for kind in ["depth", "quote"] {
            if let Some(row) = all
                .iter()
                .filter(|row| (row["kind"] == kind || row["kind"] == "gap") && time(row) < start)
                .max_by_key(|row| time(row))
                .filter(|row| row["kind"] != "gap")
            {
                let mut copy = row.clone();
                copy["carried"] = json!(true);
                expected.push(copy);
            }
        }
        assert_eq!(window[..carried], expected);
        let events: Vec<_> = all
            .iter()
            .filter(|row| (start..start + width).contains(&time(row)))
            .cloned()
            .collect();
        assert_eq!(window[carried..], events);
        seen += events.len();
    }
    assert_eq!(seen, all.len());
}

fn snapshot(time: i64) -> Record {
    record(
        RecordKind::RecvText,
        time,
        json!({"channel":"l2", "data":{"s":{
            "coin":"BTC", "time":time,
            "levels":[[{"px":"99","sz":"3","n":2}], [{"px":"101","sz":"4","n":1}]]
        }}}),
    )
}

fn diff(time: i64, bid: &str) -> Record {
    record(
        RecordKind::RecvText,
        time,
        json!({"channel":"l2", "data":{"u":{
            "c":"BTC", "t":time, "l":[[{"p":bid,"s":"2"}],[]], "r":[[],[]]
        }}}),
    )
}

#[test]
fn late_quotes_and_boundary_events_preserve_both_orders() {
    let mut late = record(
        RecordKind::RecvText,
        13,
        json!({"channel":"bbo","data":{
            "coin":"BTC","time":9,"bbo":[null,{"px":"102.25","sz":"0.5","n":1}]
        }}),
    );
    late.recv_wall_ns += 1;
    let mut older = bbo(7, "98", "100");
    older.recv_wall_ns = 14_000_000;
    let (_, [first, next, last]) = three_chunks(&[
        header(0),
        snapshot(1),
        bbo(6, "99", "101"),
        diff(10, "99"),
        sell_trade(10, "99"),
        late,
        older,
        bbo(20, "97", "101"),
    ]);
    assert_eq!(first.len(), 4);
    assert_eq!(first[2]["ts_exch_ns"], "9000000");
    assert_eq!(first[3]["ts_exch_ns"], "7000000");
    assert_eq!(next.len(), 4);
    assert_eq!(next[0]["ts_exch_ns"], "1000000");
    assert_eq!(
        next[1],
        json!({
            "kind":"quote","ts_exch_ns":"9000000","ts_local_ns":"13000001",
            "bid":null,"ask":["102.25","0.5"],"carried":true
        })
    );
    assert_eq!(next[2]["ts_exch_ns"], "10000000");
    assert_eq!(next[2]["bids"], json!([["99", "2", null]]));
    assert_eq!(
        next[3],
        json!({
            "kind":"trade","ts_exch_ns":"10000000","ts_local_ns":"10000000",
            "aggressor":"sell","tid":"41","px":"99","qty":"1"
        })
    );
    assert_eq!(last.len(), 3);
    assert_eq!(last[0]["ts_exch_ns"], "10000000");
    assert_eq!(last[1], next[1]);
    assert_eq!(last[2]["ts_exch_ns"], "20000000");
}

fn three_chunks(records: &[Record]) -> (Value, [Vec<Value>; 3]) {
    let fixture = Fixture::empty();
    let file = write_recording(&fixture.directory, "input.zst", records, false);
    let index = export(&fixture, "BTC", "market", &["--chunk-ms", "10"], &[file]);
    let chunks = index["chunks"].as_array().expect("chunk list");
    let directory = fixture.directory.join("market");
    assert_eq!(chunks.len(), 3);
    let windows = std::array::from_fn(|position| rows(&directory, &chunks[position]));
    (index, windows)
}

#[test]
fn missing_snapshot_stale_diff_gap_and_rejected_update_limit_depth() {
    let (index, [first, second, third]) = three_chunks(&[
        header(0),
        diff(1, "99"),
        snapshot(2),
        diff(2, "99"),
        bbo(3, "99", "101"),
        metadata(5, "dropped"),
        diff(6, "99"),
        diff(11, "99"),
        snapshot(12),
        diff(14, "102"),
        diff(15, "99"),
        snapshot(20),
        diff(21, "99"),
    ]);
    assert_eq!(
        index["depth_spans"],
        json!([
            {"start_ns":"2000000", "end_ns":"5000000"},
            {"start_ns":"12000000", "end_ns":"14000000"},
            {"start_ns":"20000000", "end_ns":"21000001"}
        ])
    );
    assert_eq!(first.len(), 3);
    assert_eq!(first[0]["ts_exch_ns"], "2000000");
    assert_eq!(first[2]["cause"], "dropped");
    assert_eq!(second.len(), 2);
    assert_eq!(second[0]["ts_exch_ns"], "12000000");
    assert_eq!(second[1]["cause"], "book_error");
    assert_eq!(third.len(), 2);
    assert_eq!(third[0]["ts_exch_ns"], "20000000");
    assert_eq!(third[1]["ts_exch_ns"], "21000000");
}

#[test]
fn invalid_arguments_and_existing_directories_are_refused() {
    let fixture = Fixture::empty();
    let reject = |flags: &[&str], code| {
        let output = Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
            .current_dir(&fixture.directory)
            .args(["market", "--coin", "BTC", "--out", "market"])
            .args(flags)
            .arg("missing.zst")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(code));
        String::from_utf8(output.stderr).unwrap()
    };
    for value in ["0", "-1", "0.5", "7", "86400001"] {
        assert!(reject(&["--chunk-ms", value], 2).contains("--chunk-ms"));
    }
    assert!(reject(&["--network", "unknown"], 2).contains("--network"));
    assert!(reject(&["--coin", "other"], 2).contains("duplicate"));
    assert!(reject(&["--qty", "1"], 2).contains("unknown"));
    assert!(reject(&[], 1).contains("missing.zst"));
    for name in ["market.part", "market"] {
        let path = fixture.directory.join(name);
        fs::create_dir(&path).unwrap();
        assert!(reject(&[], 1).contains(&format!("{name} already exists")));
        fs::remove_dir(path).unwrap();
    }
}
