use hl_codec::hyperliquid::{Network, RulesFileError, instrument_id, parse_rules_file};
use serde_json::{Value, json};

use super::{Cases, I64_LIMITS, U64_LIMITS, text_boundary};

// The single-instrument, two-version example used by the rules-file tests.
fn example() -> Value {
    json!({"instruments": [{
        "network": "testnet", "coin": "SYNTH",
        "versions": [
            {"effective_from": "100", "sz_decimals": 2, "asset_id": "17"},
            {"effective_from": "200", "sz_decimals": 3, "asset_id": "21"}
        ]
    }]})
}

fn accepts(input: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(input) else {
        return false;
    };
    let Ok(file) = parse_rules_file(text) else {
        return false;
    };
    let source: Value = serde_json::from_str(text).expect("accepted rules JSON");
    let instruments = source["instruments"].as_array().expect("instruments array");
    assert!(!instruments.is_empty());
    for entry in instruments {
        let coin = entry["coin"].as_str().expect("coin name");
        assert!(!coin.trim().is_empty());
        let name = entry["network"].as_str().expect("network name");
        let network = Network::from_short_name(name).expect("supported network");
        let selected = file.select(network, coin).expect("exact pair");
        let id = instrument_id(network, coin);
        assert_eq!(selected.instrument_id, id);
        let wire = entry["versions"].as_array().expect("versions array");
        assert!(!wire.is_empty());
        assert_eq!(wire.len(), selected.versions.len());
        assert!(
            selected
                .versions
                .windows(2)
                .all(|v| v[0].effective_from() < v[1].effective_from())
        );
        for (row, version) in wire.iter().zip(&selected.versions) {
            let start = version.effective_from();
            assert_eq!(row["effective_from"], start.as_nanos().to_string());
            assert_eq!(row["asset_id"], version.asset_id().to_string());
            assert_eq!(row["sz_decimals"], version.sz_decimals());
            assert!(version.sz_decimals() <= 6);
            assert_eq!(selected.book.at(id, start), Ok(version));
        }
    }
    true
}

#[test]
fn dated_rules_survive_damage() {
    let mut cases = Cases::new("parse_rules_file");
    let history = example();
    let mut pair = history["instruments"][0].clone();
    pair["network"] = json!("mainnet");
    let both = json!({"instruments": [pair, history["instruments"][0]]});
    for (name, seed) in [("two versions", &history), ("two networks", &both)] {
        let seed = seed.to_string();
        let bytes = seed.as_bytes();
        assert!(accepts(bytes));
        cases.bytes(name, bytes, &[], |damaged| {
            accepts(damaged);
        });
        cases.json(name, bytes, |damaged| {
            accepts(damaged);
        });
    }

    // One version leaves both signed timestamp endpoints free of order constraints.
    let mut single = history;
    single["instruments"][0]["versions"]
        .as_array_mut()
        .expect("versions")
        .truncate(1);
    let version = "/instruments/0/versions/0";
    let long = "9".repeat(64 * 1024);
    let strings = [(long.as_str(), false)];
    for (field, limits) in [
        ("effective_from", I64_LIMITS.as_slice()),
        ("asset_id", &U64_LIMITS),
        (
            "sz_decimals",
            &[
                ("-1", false),
                ("0", true),
                ("6", true),
                ("7", false),
                ("255", false),
                ("256", false),
            ][..],
        ),
        ("effective_from", &strings),
        ("asset_id", &strings),
        ("sz_decimals", &strings),
    ] {
        cases.field(&single, &format!("{version}/{field}"), limits, accepts);
    }
    cases.field(&single, "/instruments/0/coin", &[(&long, true)], accepts);
    cases.finish();
}

#[test]
fn select_requires_the_exact_pair() {
    let file = parse_rules_file(&example().to_string()).expect("valid rules");
    let mut cases = Cases::new("RulesFile::select");
    let coin = "SYNTH";
    for network in [Network::Testnet, Network::Mainnet] {
        let check = |text: &str| match file.select(network, text) {
            Ok(selected) => {
                assert_eq!((network, text), (Network::Testnet, coin));
                assert_eq!(selected.instrument_id, instrument_id(network, text));
                assert_eq!(selected.versions.len(), 2);
            }
            Err(RulesFileError::MissingPair {
                network: missing,
                coin: name,
            }) => {
                assert_ne!((network, text), (Network::Testnet, coin));
                assert_eq!((missing, name.as_str()), (network, text));
            }
            Err(error) => panic!("unexpected selection error: {error}"),
        };
        check(coin);
        cases.bytes(network.short_name(), coin.as_bytes(), &[], |bytes| {
            text_boundary(bytes, check)
        });
    }
    cases.finish();
}
