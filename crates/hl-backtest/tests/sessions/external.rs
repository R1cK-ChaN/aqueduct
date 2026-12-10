use super::*;
use hl_backtest::session::check_external_session;
use hl_run::session::BinarySha256;

const DIGEST: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn digest() -> BinarySha256 {
    BinarySha256::parse(DIGEST).expect("fixture digest")
}

// Change only the start in a known session, independently of the v4 writer.
fn external_session(legacy: &str) -> String {
    let (start, tail) = legacy.split_once('\n').expect("complete fixture start");
    let mut start = start.to_owned();
    if start.contains(r#""schema_version":1"#) {
        assert_eq!(start.pop(), Some('}'));
        start.push_str(r#","rules":[]}"#);
        start = start.replace(r#""schema_version":1"#, r#""schema_version":4"#);
    } else {
        assert!(start.contains(r#""schema_version":2"#));
        start = start.replace(r#""schema_version":2"#, r#""schema_version":4"#);
    }
    let start = start.replacen(
        r#","driver":"#,
        &format!(r#","binary_sha256":"{DIGEST}","driver":"#),
        1,
    );
    format!("{start}\n{tail}")
}

fn unexpected_factory(
    _: &SessionStart,
    _: &Recording,
) -> Result<ReplayComponents<FixtureStrategy>, String> {
    panic!("the checker must reject the start before calling the factory")
}

#[test]
fn external_backtest_replays_with_empty_and_populated_rules() {
    let fixture = Fixture::new();
    let legacy = fixture.expected();
    let (_, work_and_end) = legacy.split_once('\n').expect("complete fixture start");
    let text = format!(
        "{}{work_and_end}",
        include_str!("../fixtures/v4-start.jsonl")
    );
    let path = fixture.session("external.jsonl", &text);
    let checked = check_external_session(&path, &build(), &digest(), components)
        .expect("external backtest with empty rules");
    assert_eq!(checked.rows, text.lines().count());

    let text = external_session(&rules::dated_session(&fixture));
    let path = fixture.session("external-dated.jsonl", &text);
    let checked = check_external_session(
        &path,
        &hl_backtest::build_identity(),
        &digest(),
        |start, _| {
            assert_eq!(start.rules.len(), 2);
            rules::fixed_components(start)
        },
    )
    .expect("external backtest with both rule versions");
    assert_eq!(checked.rows, text.lines().count());
}

#[test]
fn external_start_uses_the_rebuilt_strategy_parameters() {
    let fixture = Fixture::new();
    let text =
        external_session(&fixture.expected()).replace(r#""bid_px":"99""#, r#""bid_px":"99.0""#);
    let path = fixture.session("noncanonical.jsonl", &text);
    let error = check_external_session(&path, &build(), &digest(), components)
        .expect_err("factory rebuilds bid_px in canonical spelling");
    assert_difference(&error.to_string(), "start", "strategy.bid_px");
}

#[test]
fn external_paper_replays_the_checkpoint_prefix_and_the_sealed_session() {
    let fixture = Fixture::new();
    let text = external_session(&checkpoints::across_two_midnights(&fixture));
    let prefix = text.split_inclusive('\n').take(7).collect::<String>();
    let path = fixture.session("external.jsonl.part", &prefix);
    let checked = check_external_session(&path, &build(), &digest(), components)
        .expect("external checkpoint matches");
    assert_eq!(checked.rows, 6);
    assert_eq!(
        checked.checkpoint,
        Some(Timestamp::from_nanos(172_800_000_000_000))
    );

    let changed = prefix.replace(r#""last_seq":"2""#, r#""last_seq":"1""#);
    let path = fixture.session("changed.jsonl.part", &changed);
    let error = check_external_session(&path, &build(), &digest(), components)
        .expect_err("changed checkpoint");
    assert_difference(&error.to_string(), "checkpoint", "last_seq");

    let path = fixture.session("external.jsonl", &text);
    let checked = check_external_session(&path, &build(), &digest(), components)
        .expect("sealed external paper session matches");
    assert_eq!(checked.rows, text.lines().count());
    assert_eq!(checked.checkpoint, None);
}

#[test]
fn first_external_identity_mismatch_precedes_strategy_construction() {
    let fixture = Fixture::new();
    let text = external_session(&fixture.expected());
    let path = fixture.session("identity.jsonl", &text);
    let other_commit = "2".repeat(40);
    let other_digest = BinarySha256::parse(&"f".repeat(64)).expect("different valid digest");
    for (commit, dirty, field, recorded, local) in [
        (
            other_commit.as_str(),
            true,
            "commit",
            COMMIT,
            other_commit.as_str(),
        ),
        (COMMIT, true, "dirty", "false", "true"),
        (
            COMMIT,
            false,
            "binary_sha256",
            DIGEST,
            other_digest.as_str(),
        ),
    ] {
        let build = BuildIdentity {
            commit: commit.to_owned(),
            dirty,
        };
        let error = check_external_session(&path, &build, &other_digest, unexpected_factory)
            .expect_err("different executable identity");
        assert_eq!(
            error.to_string(),
            format!("start.{field} mismatch: recorded {recorded}, local {local}")
        );
    }
}

#[test]
fn invalid_external_starts_fail_before_the_factory() {
    let fixture = Fixture::new();
    let text = external_session(&fixture.expected());
    let field = format!(r#","binary_sha256":"{DIGEST}""#);
    for (changed, location) in [
        (text.replacen(&field, "", 1), "binary_sha256"),
        (
            text.replacen(DIGEST, &DIGEST.to_uppercase(), 1),
            "binary_sha256",
        ),
        (text.replacen(DIGEST, &DIGEST[1..], 1), "binary_sha256"),
        (text.replacen(DIGEST, &"g".repeat(64), 1), "binary_sha256"),
        (text.replacen(r#","rules":[]"#, "", 1), "rules"),
        (
            text.replacen(r#""binary_sha256":"#, r#""binary_sha256": "#, 1),
            "encoding differs",
        ),
    ] {
        let path = fixture.session("invalid.jsonl", &changed);
        let error = check_external_session(&path, &build(), &digest(), unexpected_factory)
            .expect_err("invalid start row")
            .to_string();
        assert!(
            error.contains("start") && error.contains(location),
            "{error}"
        );
        assert!(!error.contains("mismatch"), "{error}");
    }
}

#[test]
fn builtin_and_external_checkers_require_their_own_layouts() {
    let fixture = Fixture::new();
    let v4 = fixture.session("external.jsonl", &external_session(&fixture.expected()));
    let error =
        check_session(&v4, &build(), unexpected_factory).expect_err("built-in path rejects v4");
    assert!(error.to_string().contains("schema_version"), "{error}");
    for (legacy, identity) in [
        (fixture.expected(), build()),
        (
            rules::dated_session(&fixture),
            hl_backtest::build_identity(),
        ),
    ] {
        let path = fixture.session("builtin.jsonl", &legacy);
        let error = check_external_session(&path, &identity, &digest(), unexpected_factory)
            .expect_err("external path rejects a legacy start");
        assert!(error.to_string().contains("schema_version"), "{error}");
    }
}
