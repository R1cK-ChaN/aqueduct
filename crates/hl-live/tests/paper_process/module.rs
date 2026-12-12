//! Exercise admission, signal interruption and strategy failure at the CLI boundary.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use tungstenite::Message;

use super::support::{
    bbo, check_module, connect, count, listener, module_settings, read_rows, wasm,
};
use super::{Fixture, after_last_callback, now_ms};

fn cli(command: &str, path: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_hl-live"))
        .args([command, "--config"])
        .arg(path)
        .output()
        .expect("run the paper CLI")
}

#[test]
fn paper_and_check_validate_before_opening_the_run() {
    let fixture = Fixture::new(false);
    let listener = listener();
    let config_path = fixture.directory.join("paper.toml");
    let valid = module_settings(
        &fixture.out_dir(),
        listener.local_addr().unwrap().port(),
        "seal",
    );
    let module = fixture.directory.join("paper.wasm");
    fs::write(&module, b"invalid module").unwrap();
    fs::write(&config_path, &valid).unwrap();
    for command in ["paper", "check"] {
        let result = cli(command, &config_path);
        assert_eq!(result.status.code(), Some(3));
        assert!(result.stdout.is_empty());
        let stderr = String::from_utf8(result.stderr).unwrap();
        assert!(
            stderr.starts_with("strategy failure ") && stderr.contains("admission"),
            "{stderr}"
        );
        assert_eq!(stderr.lines().count(), 1);
    }

    fs::copy(wasm::example("paper_probe"), &module).unwrap();
    let digest = data_encoding::HEXLOWER.encode(&Sha256::digest(fs::read(&module).unwrap()));
    for (text, expected) in [
        (valid.replace("paper.wasm", ""), "nonempty path"),
        (valid.replace("paper.wasm", "missing.wasm"), "No such file"),
        (
            valid.replace("paper_probe", "different"),
            "unknown strategy_name",
        ),
        (
            valid.replace("mode = \"seal\"", "mode = \"bad\""),
            "unknown paper probe mode",
        ),
        (
            format!("rules_file = \"absent.json\"\n{valid}"),
            "absent.json",
        ),
        (
            valid.replace("order_latency_ns = \"0\"", "order_latency_ns = \"-1\""),
            "order_latency_ns",
        ),
    ] {
        fs::write(&config_path, text).unwrap();
        for command in ["check", "paper"] {
            let result = cli(command, &config_path);
            assert_eq!(result.status.code(), Some(1));
            assert!(result.stdout.is_empty());
            let stderr = String::from_utf8(result.stderr).unwrap();
            assert!(stderr.contains(expected), "{stderr}");
        }
    }
    fs::write(&config_path, &valid).unwrap();
    let ok = cli("check", &config_path);
    assert!(ok.status.success());
    assert_eq!(
        String::from_utf8(ok.stdout).unwrap(),
        format!("paper config OK\nmodule_sha256 {digest}\n")
    );
    assert!(!fixture.out_dir().exists());
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn in_flight_module_leaves_source_responsive_and_signal_keeps_the_partial_session() {
    let fixture = Fixture::new(false);
    let listener = listener();
    let config = fixture.directory.join("paper.toml");
    fs::write(
        &config,
        module_settings(
            &fixture.out_dir(),
            listener.local_addr().unwrap().port(),
            "slow",
        ),
    )
    .unwrap();
    let module = fixture.directory.join("paper.wasm");
    fs::copy(wasm::example("paper_probe"), &module).unwrap();
    let mut paper = fixture.command("paper", &config);
    let mut socket = connect(&listener);
    bbo(&mut socket, now_ms(), "98", "102");
    let rows = paper.wait_rows(|rows| count(rows, "action", "place") == 1);
    let sha = rows[0]["module_sha256"].as_str().unwrap();
    assert!(paper.log_text().contains(&format!("module_sha256 {sha}")));
    let partial = paper.partial().unwrap();
    bbo(&mut socket, after_last_callback(&rows), "97", "103");
    paper.wait_rows(|rows| {
        rows.iter()
            .any(|r| r["kind"] == "timer_set" && r["timer_id"] == "1234")
    });
    // Reading Pong after each BBO proves the source admitted the preceding
    // data frame. Probe repeatedly while the scheduler drains the timer chain.
    for _ in 0..4 {
        bbo(&mut socket, now_ms(), "98", "102");
        socket
            .send(Message::Ping(b"paper".to_vec().into()))
            .unwrap();
        assert_eq!(
            socket.read().unwrap(),
            Message::Pong(b"paper".to_vec().into())
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    let begin = Instant::now();
    let pid = paper.child.as_ref().unwrap().id().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        paper.wait_for_exit().code(),
        Some(1),
        "{}",
        paper.log_text()
    );
    assert!(
        fs::read(config.with_extension("stdout"))
            .unwrap()
            .is_empty()
    );
    let elapsed = begin.elapsed();
    eprintln!("interrupted paper module and joined the source in {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(5),
        "signal to exit: {elapsed:?}"
    );
    assert!(
        paper.log_text().contains("interrupt"),
        "{}",
        paper.log_text()
    );
    let rows = read_rows(&partial);
    assert!(rows.iter().any(|r| r["kind"] == "timer_fired"));
    assert!(rows.iter().all(|r| r["kind"] != "end"));
    assert!(!partial.with_file_name("session.jsonl").exists());
    assert_eq!(check_module(&partial, &module).status.code(), Some(1));
}

#[test]
fn failed_paper_callback_exits_three_with_one_diagnostic_and_no_failed_requests() {
    for (mode, diagnostic) in [("panic", "paper callback failed"), ("fuel", "fuel")] {
        let fixture = Fixture::new(false);
        let listener = listener();
        let config = fixture.directory.join("paper.toml");
        fs::write(
            &config,
            module_settings(
                &fixture.out_dir(),
                listener.local_addr().unwrap().port(),
                mode,
            ),
        )
        .unwrap();
        fs::copy(
            wasm::example("paper_probe"),
            fixture.directory.join("paper.wasm"),
        )
        .unwrap();
        let mut paper = fixture.command("paper", &config);
        let mut socket = connect(&listener);
        bbo(&mut socket, now_ms(), "98", "102");
        let rows = paper.wait_rows(|rows| count(rows, "action", "place") == 1);
        let partial = paper.partial().unwrap();
        let begin = Instant::now();
        bbo(&mut socket, after_last_callback(&rows), "97", "103");
        assert_eq!(
            paper.wait_for_exit().code(),
            Some(3),
            "{}",
            paper.log_text()
        );
        eprintln!(
            "paper {mode} callback: trigger to exit in {:?}",
            begin.elapsed()
        );
        assert!(
            fs::read(config.with_extension("stdout"))
                .unwrap()
                .is_empty()
        );
        let log = paper.log_text();
        let failures: Vec<_> = log
            .lines()
            .filter(|line| line.starts_with("strategy failure"))
            .collect();
        assert_eq!(failures.len(), 1, "{log}");
        for field in ["paper_probe", "event (market at ", " ns)", diagnostic] {
            assert!(failures[0].contains(field), "{}", failures[0]);
        }
        let rows = read_rows(&partial);
        assert_eq!(count(&rows, "action", "place"), 1);
        assert!(
            rows.iter()
                .all(|r| r["kind"] != "end" && r["kind"] != "timer_set")
        );
    }
}
