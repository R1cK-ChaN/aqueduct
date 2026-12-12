//! Decoded recordings must be interchangeable with their raw inputs.

use super::*;
use hl_backtest::recording::read_recordings_decoded;
use std::collections::BTreeMap;
use std::fs::{File, FileTimes};

fn chain(fixture: &Fixture) -> Vec<PathBuf> {
    let write = |name, records: &[Record], truncated| {
        write_recording(&fixture.directory, name, records, truncated)
    };
    let mut second = header(20);
    edit_header(&mut second, "process_start_wall_ns", json!(0));
    edit_header(&mut second, "file_seq", json!(1));
    let mut legacy = header(60);
    let mut payload: Value = serde_json::from_slice(&legacy.payload).expect("header");
    payload
        .as_object_mut()
        .expect("header fields")
        .remove("file_seq");
    legacy.payload = serde_json::to_vec(&payload).expect("legacy header");

    let mut mixed = sell_trade(21, "98");
    let mut payload: Value = serde_json::from_slice(&mixed.payload).expect("trades");
    let trades = payload["data"].as_array_mut().expect("trade array");
    let mut other = trades[0].clone();
    other["coin"] = json!("OTHER");
    other["px"] = json!("97.99999999999999");
    trades.push(other);
    let mut next = trades[0].clone();
    next["tid"] = json!(42);
    trades.push(next);
    mixed.payload = serde_json::to_vec(&payload).expect("mixed frame");
    let failed = |time, coin: &str| {
        record(
            RecordKind::RecvText,
            time,
            json!({"channel":"l2","data":{"u":{"c":coin,"t":time,"l":"invalid"}}}),
        )
    };
    let first = write(
        "first.zst",
        &[
            header(0),
            metadata(10, "connected"),
            bbo(11, "98", "102"),
            sell_trade(12, "100"),
        ],
        false,
    );
    let second = write(
        "second.zst",
        &[
            second,
            sell_trade(9, "100"),
            mixed,
            metadata(22, "disconnected"),
            metadata(23, "connected"),
            sell_trade(22, "99"),
            sell_trade(24, "98"),
            metadata(25, "dropped"),
            failed(26, "OTHER"),
            failed(27, "BTC"),
            record(RecordKind::RecvText, 28, json!({"channel":"l2","data":{}})),
            bbo(29, "97", "101"),
            record(RecordKind::SentText, 30, json!("ignored")),
        ],
        false,
    );
    let cut = write("cut.zst", &[header(40), bbo(41, "99", "101")], true);
    let last = write(
        "legacy.zst",
        &[
            legacy,
            metadata(61, "connected"),
            bbo(62, "98", "102"),
            record(RecordKind::RecvBinary, 90, json!("ignored")),
        ],
        false,
    );
    vec![first, second, cut, last]
}

#[test]
fn mixed_files_preserve_events_and_recompute_the_cutoff_for_each_run() {
    let fixture = Fixture::empty();
    let paths = chain(&fixture);
    let directory = fixture.directory.join("decoded");
    for saved in [1, 2, 4] {
        decode(&directory, &paths[..saved]);
        for files in [&paths[..], &paths[1..2], &paths[..2], &paths[1..]] {
            let raw = read_recordings(files, Network::Mainnet, "BTC").unwrap();
            let result =
                read_recordings_decoded(files, Network::Mainnet, "BTC", &directory).unwrap();
            assert_eq!(result.events, raw.events);
            assert_eq!(result.origins, raw.origins);
            assert_eq!(result.last_position, raw.last_position);
            assert_eq!(result.stop_time, raw.stop_time);
            assert_eq!(result.stats, raw.stats);
            assert_eq!(
                result.stats.trades_replayed,
                if files[0] == paths[0] { 2 } else { 1 }
            );
            assert_eq!(result.stats.decode_errors, 3);
            assert_eq!(result.stats.gaps.l2_decode_error, 2);
            assert_eq!(result.stats.rounded_values, 1);
        }
    }
}

#[test]
fn replay_outputs_and_independent_session_checks_match_for_every_configuration() {
    let fixture = Fixture::empty();
    let paths = chain(&fixture);
    let directory = fixture.directory.join("decoded");
    decode(&directory, &paths);
    let rules = fixture.session(
        "rules.json",
        &include_str!("../fixtures/synth-rules.json")
            .replace("testnet", "mainnet")
            .replace("SYNTH", "BTC"),
    );
    let module = wasm::example("touch_quote");
    for model in [hl_sim::MODEL_NAME, hl_sim::QUEUE_MODEL_NAME] {
        for with_rules in [false, true] {
            for with_module in [true, false] {
                let run = |decoded: bool| {
                    let mut command = Command::new(env!("CARGO_BIN_EXE_hl-backtest"));
                    command.current_dir(&fixture.directory).args([
                        "run",
                        "--coin",
                        "BTC",
                        "--order-latency-ms",
                        "1",
                        "--report-latency-ms",
                        "2",
                        "--maker-fee-bps",
                        "0",
                        "--fill-model",
                        model,
                        "--session-out",
                        "session.jsonl",
                        "--account-out",
                        "account.csv",
                    ]);
                    if with_module {
                        command
                            .arg("--strategy-module")
                            .arg(&module)
                            .args(["--param.qty_base", "1"]);
                    } else {
                        command.args(["--half-spread", "1", "--qty", "1"]);
                    }
                    if with_rules {
                        command.arg("--rules-file").arg(&rules);
                    }
                    if decoded {
                        command.arg("--decoded").arg(&directory);
                    }
                    let output = command.args(&paths).output().unwrap();
                    assert_success(&output);
                    let stderr = String::from_utf8(output.stderr).unwrap();
                    assert_eq!(stderr.contains("decoded_files=3/4"), decoded, "{stderr}");
                    let files = ["session.jsonl", "account.csv"].map(|name| {
                        let path = fixture.directory.join(name);
                        let contents = fs::read(&path).unwrap();
                        fs::remove_file(path).unwrap();
                        contents
                    });
                    (output.stdout, files)
                };
                assert_eq!(run(false), run(true));
            }
        }
    }
    let session = fixture.directory.join("checked.jsonl");
    let output = cli_command()
        .arg("--decoded")
        .arg(&directory)
        .arg("--session-out")
        .arg(&session)
        .args(&paths)
        .output()
        .unwrap();
    assert_success(&output);
    fs::remove_dir_all(&directory).unwrap();
    let mut check = Command::new(env!("CARGO_BIN_EXE_hl-backtest"));
    check.args(["run", "--check-session"]).arg(session);
    assert_success(&check.output().unwrap());
    assert_eq!(
        check
            .arg("--decoded")
            .arg(directory)
            .output()
            .unwrap()
            .status
            .code(),
        Some(2)
    );
}

fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut results = BTreeMap::new();
    for entry in fs::read_dir(root).expect("decoded directory") {
        let entry = entry.expect("decoded entry");
        let kind = entry.file_type().expect("file type");
        if kind.is_dir() {
            for (path, bytes) in files(&entry.path()) {
                results.insert(PathBuf::from(entry.file_name()).join(path), bytes);
            }
        } else if kind.is_file() {
            results.insert(
                entry.file_name().into(),
                fs::read(entry.path()).expect("decoded file"),
            );
        }
    }
    results
}

#[test]
fn concurrent_and_individual_decodes_publish_identical_files() {
    let fixture = Fixture::empty();
    let paths = chain(&fixture);
    let one = fixture.directory.join("one");
    let many = fixture.directory.join("many");
    let mut command = Command::new(env!("CARGO_BIN_EXE_hl-backtest"));
    command
        .args([
            "decode", "--coin", "BTC", "--coin", "../OTHER", "--jobs", "3", "--out",
        ])
        .arg(&many)
        .arg("--")
        .args(&paths)
        .stderr(std::process::Stdio::piped());
    let first = command.spawn().unwrap();
    let second = command.output().unwrap();
    assert_success(&first.wait_with_output().unwrap());
    assert_success(&second);
    assert!(String::from_utf8_lossy(&second.stderr).contains("cut.zst"));
    for coin in ["BTC", "../OTHER"] {
        for path in &paths {
            let output = Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
                .args(["decode", "--coin", coin, "--out"])
                .arg(&one)
                .arg(path)
                .output()
                .unwrap();
            assert_success(&output);
        }
    }
    assert_eq!(files(&one).len(), 6);
    assert_eq!(files(&one), files(&many));
}

#[test]
fn one_changed_byte_or_a_short_file_cannot_publish_results() {
    let fixture = Fixture::empty();
    let paths = chain(&fixture);
    let directory = fixture.directory.join("decoded");
    decode(&directory, &paths[..1]);
    let (name, bytes) = files(&directory).pop_first().unwrap();
    let path = directory.join(name);
    for offset in [0, bytes.len() / 2, bytes.len() - 1] {
        let mut edited = bytes.clone();
        edited[offset] ^= 1;
        for damaged in [&edited[..], &bytes[..offset]] {
            fs::write(&path, damaged).unwrap();
            let output = cli_command()
                .current_dir(&fixture.directory)
                .arg("--decoded")
                .arg(&directory)
                .args(["--account-out", "account", "--session-out", "session"])
                .arg(&paths[0])
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1));
            assert!(String::from_utf8_lossy(&output.stderr).contains(path.to_str().unwrap()));
            assert!(output.stdout.is_empty());
            for name in ["account", "session", "account.part", "session.part"] {
                assert!(!fixture.directory.join(name).exists());
            }
        }
    }
}

#[test]
fn copied_and_touched_inputs_match_but_an_in_place_rewrite_does_not() {
    let fixture = Fixture::empty();
    let raw = write_recording(
        &fixture.directory,
        "raw.zst",
        &[header(0), bbo(1, "98", "102")],
        false,
    );
    let mut bytes = fs::read(&raw).unwrap();
    let append = |bytes: &mut Vec<u8>, event| {
        let mut tail = Vec::new();
        write_record(
            &mut tail,
            RecordKind::Meta,
            2,
            0,
            &metadata(2, event).payload,
        )
        .unwrap();
        bytes.extend(zstd::stream::encode_all(&tail[..], 1).unwrap());
    };
    let mut changed = bytes.clone();
    append(&mut bytes, "dropped");
    append(&mut changed, "ignored");
    assert_eq!(bytes.len(), changed.len());
    fs::write(&raw, &bytes).unwrap();
    let directory = fixture.directory.join("decoded");
    decode(&directory, std::slice::from_ref(&raw));
    let read = |file: &Path, coin| {
        read_recordings_decoded(&[file.to_owned()], Network::Mainnet, coin, &directory).unwrap()
    };
    assert_eq!(read(&raw, "BTC").decoded_files, 1);
    assert_eq!(read(&raw, "OTHER").decoded_files, 0);
    let copy = fixture.directory.join("copy.zst");
    fs::copy(&raw, &copy).unwrap();
    assert_eq!(read(&copy, "BTC").decoded_files, 1);
    let file = File::options().write(true).open(&raw).unwrap();
    let modified = file.metadata().unwrap().modified().unwrap();
    file.set_times(FileTimes::new().set_modified(modified + Duration::from_secs(1)))
        .unwrap();
    assert_eq!(read(&raw, "BTC").decoded_files, 1);
    fs::write(&raw, &changed).unwrap();
    file.set_times(FileTimes::new().set_modified(modified))
        .unwrap();
    let result = read(&raw, "BTC");
    assert_eq!(result.decoded_files, 0);
    assert_eq!(result.stats.gaps.dropped, 0);
}

#[test]
fn decoding_again_refreshes_the_stamp_after_an_identical_copy() {
    let fixture = Fixture::new();
    let raw = &fixture.files[0];
    let directory = fixture.directory.join("decoded");
    decode(&directory, std::slice::from_ref(raw));
    let original = files(&directory);
    let copy = fixture.directory.join("copy");
    fs::copy(raw, &copy).unwrap();
    fs::rename(copy, raw).unwrap();

    let mut run = cli_command();
    run.arg("--decoded").arg(&directory).arg(raw);
    let by_content = run.output().unwrap();
    assert_success(&by_content);
    assert!(String::from_utf8_lossy(&by_content.stderr).contains("decoded_files=1/1"));
    assert_eq!(files(&directory), original);
    run.env("PATH", &fixture.directory);
    assert_eq!(run.output().unwrap().status.code(), Some(1));

    decode(&directory, std::slice::from_ref(raw));
    let by_stamp = run.output().unwrap();
    assert_success(&by_stamp);
    assert!(String::from_utf8_lossy(&by_stamp.stderr).contains("decoded_files=1/1"));
    assert_eq!(by_stamp.stdout, by_content.stdout);
}

#[test]
fn a_wrong_hint_cannot_select_another_digest_and_a_changed_decoder_misses() {
    let fixture = Fixture::empty();
    let directory = fixture.directory.join("decoded");
    let paths = ["98", "96"].map(|price| {
        write_recording(
            &fixture.directory,
            price,
            &[header(0), bbo(1, price, "102")],
            false,
        )
    });
    decode(&directory, &paths);
    let digest = independent_hash(&paths[1]);
    let name = files(&directory).into_keys().next().unwrap();
    let parent = directory.join(name.parent().unwrap());
    for entry in fs::read_dir(&parent).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_symlink() {
            fs::remove_file(entry.path()).unwrap();
            std::os::unix::fs::symlink(&digest, entry.path()).unwrap();
        }
    }
    let read = |network| read_recordings_decoded(&paths[..1], network, "BTC", &directory);
    let original = read_recordings(&paths[..1], Network::Mainnet, "BTC").unwrap();
    let result = read(Network::Mainnet).unwrap();
    assert_eq!(result.decoded_files, 1);
    assert_eq!(result.events, original.events);
    assert!(
        read(Network::Testnet)
            .unwrap_err()
            .to_string()
            .contains("network")
    );
    let decoder = directory.join(name.iter().next().unwrap());
    fs::rename(decoder, directory.join("0".repeat(64))).unwrap();
    let result = read(Network::Mainnet).unwrap();
    assert_eq!(result.decoded_files, 0);
    assert_eq!(result.events, original.events);
}

#[test]
fn decode_rejects_even_an_ignored_frame_with_an_invalid_clock() {
    let fixture = Fixture::empty();
    let mut frame = record(RecordKind::SentText, 1, json!("ignored"));
    frame.recv_mono_ns = u64::MAX;
    let raw = write_recording(&fixture.directory, "overflow", &[header(0), frame], false);
    let error = read_recordings(std::slice::from_ref(&raw), Network::Mainnet, "BTC").unwrap_err();
    let output = Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
        .args(["decode", "--coin", "BTC", "--out"])
        .arg(fixture.directory.join("decoded"))
        .arg(raw)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stderr, format!("hl-backtest: {error}\n").as_bytes());
}
