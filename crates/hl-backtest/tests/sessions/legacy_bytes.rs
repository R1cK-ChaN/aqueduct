//! Output from the built-in CLI at 2144eed on the public PONS recording.

use super::*;

#[test]
fn builtin_summary_session_and_check_match_the_pre_module_writer() {
    let fixture = Fixture::empty();
    let raw = include_bytes!("../../../hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec");
    let recording = fixture.directory.join("sample.hlrec.zst");
    fs::write(&recording, zstd::stream::encode_all(&raw[..], 1).unwrap()).unwrap();
    let recording_digest = independent_hash(&recording);
    fixture.session(
        "rules.json",
        r#"{"instruments":[{"network":"mainnet","coin":"PONS","versions":[{"effective_from":"0","sz_decimals":0,"asset_id":"17"}]}]}"#,
    );
    let build = hl_backtest::build_identity();
    let local = format!(r#""commit":"{}","dirty":{}"#, build.commit, build.dirty);
    let fixed = format!(r#""commit":"{COMMIT}","dirty":false"#);
    for (session, summary_digest, session_digest, success) in [
        (
            "v1.jsonl",
            "95a8e87a95f78eb8e3246078532b12ad42db8adf5853b30880f6b9b3debb164f",
            "f6ca98589c38f51ad60b23f0b1c206aedc5dc52baa2196040ba8f04464f3b828",
            "session matches (202 rows)\n",
        ),
        (
            "v2.jsonl",
            "088d18bf9f9da62f053adf782153389fca3108870f9cc58676e5f013e286d3bf",
            "c9e2a38bca17f048cb851b0b37479885a82f147aac02595f70749b9c96b9c285",
            "session matches (200 rows)\n",
        ),
    ] {
        let mut run = Command::new(env!("CARGO_BIN_EXE_hl-backtest"));
        run.current_dir(&fixture.directory).args([
            "run",
            "--coin",
            "PONS",
            "--half-spread",
            "0.00002",
            "--qty",
            "500",
            "--order-latency-ms",
            "400",
            "--report-latency-ms",
            "250",
            "--maker-fee-bps",
            "1.5",
            "--session-out",
            session,
        ]);
        if session == "v2.jsonl" {
            run.args(["--rules-file", "rules.json"]);
        }
        let output = run.arg("sample.hlrec.zst").output().unwrap();
        assert_success(&output);
        let summary = fixture.directory.join("summary.json");
        fs::write(&summary, output.stdout).unwrap();
        assert_eq!(
            independent_hash(&summary),
            summary_digest,
            "{session} summary"
        );

        // Substitute only the build identity and the hash of the compressed
        // fixture: zstd versions can produce different frames for the same input.
        // Preserve every other byte, including field order and line endings.
        let bytes = fs::read_to_string(fixture.directory.join(session)).unwrap();
        let normalized =
            bytes
                .replacen(&local, &fixed, 1)
                .replacen(&recording_digest, "RECORDING_SHA256", 1);
        let golden = fixture.session("normalized.jsonl", &normalized);
        assert_eq!(
            independent_hash(&golden),
            session_digest,
            "{session} session"
        );

        let check = Command::new(env!("CARGO_BIN_EXE_hl-backtest"))
            .current_dir(&fixture.directory)
            .args(["run", "--check-session", session])
            .output()
            .unwrap();
        assert_success(&check);
        assert_eq!(check.stdout, success.as_bytes());
        let warning = if build.dirty {
            "warning: both builds are dirty; equal dirty flags do not prove equal code\n"
        } else {
            ""
        };
        assert_eq!(check.stderr, warning.as_bytes());
    }
}
