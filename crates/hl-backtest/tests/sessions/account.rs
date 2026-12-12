use super::*;
use hl_types::{Qty, Usd};

fn check_account(csv: &str, summary: &Value, interval_ms: i64) {
    let mut lines = csv.lines();
    assert_eq!(
        lines.next().expect("CSV header"),
        "interval_start_ms,marks,fills,bought_qty,sold_qty,mark_px,position,low_position,high_position,cash,fees,net,low_net,high_net"
    );
    let mut previous = None;
    let mut fills = 0;
    let mut bought = Qty::ZERO;
    let mut sold = Qty::ZERO;
    let mut low = Usd::ZERO;
    let mut peak = 0;
    let mut last = Vec::new();
    for line in lines {
        let row: Vec<_> = line.split(',').collect();
        assert_eq!(row.len(), 14);
        let start = row[0].parse::<i64>().expect("interval start");
        assert_eq!(start % interval_ms, 0);
        assert!(previous < Some(start));
        previous = Some(start);
        let count = row[2].parse::<u64>().expect("fill count");
        assert!(count + row[1].parse::<u64>().expect("mark count") > 0);
        fills += count;
        bought += row[3].parse::<Qty>().expect("bought quantity");
        sold += row[4].parse::<Qty>().expect("sold quantity");
        for position in &row[7..=8] {
            peak = peak.max(position.parse::<Qty>().expect("position").as_e8().abs());
        }
        if !row[12].is_empty() {
            low = low.min(row[12].parse().expect("lowest net"));
        }
        last = row;
    }
    assert_eq!(summary["fills"]["count"], fills);
    assert_eq!(summary["fills"]["bought_qty"], bought.to_string());
    assert_eq!(summary["fills"]["sold_qty"], sold.to_string());
    let pnl = &summary["pnl"];
    assert_eq!(pnl["min_net"], low.to_string());
    assert_eq!(pnl["max_abs_position"], Qty::from_e8(peak).to_string());
    for (index, key) in [(5, "mark_px"), (6, "position"), (10, "fees"), (11, "net")] {
        assert_eq!(pnl[key], last[index], "{key}");
    }
}

#[test]
fn public_recording_matches_summary_and_preserves_session_bytes() {
    let module = wasm::example("touch_quote");
    for strategy in [
        ["--half-spread", "0.00002", "--qty", "500"],
        [
            "--strategy-module",
            module.to_str().unwrap(),
            "--param.qty_base",
            "500",
        ],
    ] {
        let fixture = Fixture::empty();
        let recording = fixture.public_recording();
        let directory = &fixture.directory;
        let run = |flags: &[&str]| {
            let output = Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
                .current_dir(directory)
                .args(["run", "--coin", "PONS"])
                .args(["--order-latency-ms", "400", "--report-latency-ms", "250"])
                .args(["--maker-fee-bps", "1.5"])
                .args(strategy)
                .args(flags)
                .arg(&recording)
                .output()
                .unwrap();
            assert_success(&output);
            eprint!(
                "{} {flags:?} {}",
                strategy[0],
                String::from_utf8_lossy(&output.stderr)
            );
            output.stdout
        };
        let plain = run(&[]);
        assert_eq!(plain, run(&["--account-out", "minute.csv"]));
        assert_eq!(plain, run(&["--session-out", "plain.jsonl"]));
        assert_eq!(
            plain,
            run(&[
                "--session-out",
                "both.jsonl",
                "--account-out",
                "second.csv",
                "--account-interval-ms",
                "1000"
            ])
        );
        let summary = serde_json::from_slice(&plain).unwrap();
        let read = |path| fs::read_to_string(directory.join(path)).unwrap();
        assert_eq!(read("plain.jsonl"), read("both.jsonl"));
        let minute = read("minute.csv");
        let second = read("second.csv");
        check_account(&minute, &summary, 60_000);
        check_account(&second, &summary, 1000);
        assert!(second.lines().count() > minute.lines().count());
        assert_eq!(
            plain,
            run(&[
                "--account-out",
                "repeat.csv",
                "--account-interval-ms",
                "60000"
            ])
        );
        assert_eq!(minute, read("repeat.csv"));
    }
}

#[test]
fn invalid_settings_and_existing_outputs_are_refused_before_replay() {
    let fixture = Fixture::empty();
    let reject = |flags: &[&str], code| {
        let output = cli_command()
            .current_dir(&fixture.directory)
            .args(flags)
            .arg("missing.hlrec.zst")
            .output()
            .unwrap();
        let message = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(code), "{flags:?} {message}");
        assert!(output.stdout.is_empty());
        assert!(!message.contains("missing.hlrec.zst"), "{message}");
        message
    };
    for value in ["0", "-1", "0.5", "7", "86400001"] {
        reject(&["--account-out", "out", "--account-interval-ms", value], 2);
    }
    reject(&["--account-interval-ms", "1000"], 2);
    for path in ["out", "./out", "out.part"] {
        reject(&["--account-out", "out", "--session-out", path], 2);
    }
    for flag in ["--account-out", "--session-out"] {
        for name in ["out", "out.part"] {
            let existing = fixture.session(name, "keep");
            let message = reject(&[flag, "out"], 1);
            assert!(
                message.contains(&format!("{name} already exists")),
                "{message}"
            );
            assert_eq!(fs::read_to_string(&existing).unwrap(), "keep");
            fs::remove_file(existing).unwrap();
        }
    }
}

#[test]
fn failed_output_keeps_both_destinations_unpublished() {
    let fixture = Fixture::new();
    for failure in ["stdout", "account.csv.part", "session.jsonl.part"] {
        let mut command = cli_command();
        command
            .current_dir(&fixture.directory)
            .args(["--account-out", "account.csv"])
            .args(["--session-out", "session.jsonl"])
            .args(&fixture.files);
        if failure == "stdout" {
            let (reader, writer) = std::io::pipe().unwrap();
            drop(reader);
            command.stdout(writer);
        } else {
            fixture.session(failure, "keep");
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(!fixture.directory.join("session.jsonl").exists());
        assert!(!fixture.directory.join("account.csv").exists());
        if failure != "stdout" {
            let part = fixture.directory.join(failure);
            assert_eq!(fs::read_to_string(&part).unwrap(), "keep");
            fs::remove_file(part).unwrap();
        }
        assert!(!fixture.directory.join("account.csv.part").exists());
        assert!(!fixture.directory.join("session.jsonl.part").exists());
    }
}
