use hl_codec::hyperliquid::{Network, TradeCutoff, dex, instrument_id};
use hl_codec::rawlog::{FileOpen, RecordReader};
use hl_types::{InstrumentId, Timestamp};

use super::{Cases, text_boundary};

const NETWORKS: [Network; 2] = [Network::Mainnet, Network::Testnet];
const COINS: [&str; 4] = ["SYNTH", "desk:SYNTH", "one:two:three", "desk:\u{3b1}"];

fn damage_strings(reader: &'static str, seeds: &[&str], check: impl Fn(&str)) {
    let mut cases = Cases::new(reader);
    for (index, &seed) in seeds.iter().enumerate() {
        check(seed);
        cases.bytes(&format!("seed {index}"), seed.as_bytes(), &[], |bytes| {
            text_boundary(bytes, &check);
        });
    }
    for (name, text) in [
        ("long string", "x".repeat(64 * 1024)),
        ("long number", "9".repeat(16 * 1024)),
    ] {
        cases.case(name, || check(&text));
    }
    cases.finish();
}

fn network_names(
    reader: &'static str,
    spelling: fn(Network) -> &'static str,
    lookup: fn(&str) -> Option<Network>,
) {
    damage_strings(reader, &NETWORKS.map(spelling), |text| {
        let expected = NETWORKS
            .into_iter()
            .find(|network| spelling(*network) == text);
        assert_eq!(lookup(text), expected);
    });
}

#[test]
fn venue_names_survive_damage() {
    network_names("Network::from_venue", Network::venue, Network::from_venue);
}

#[test]
fn network_short_names_survive_damage() {
    network_names(
        "Network::from_short_name",
        Network::short_name,
        Network::from_short_name,
    );
}

pub(super) fn matches_recording_host(text: &str, host: &str) -> bool {
    let Some(scheme_end) = text.find([':', '/', '?', '#', '@']) else {
        return false;
    };
    let Some(rest) = text[scheme_end..].strip_prefix("://") else {
        return false;
    };
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    scheme_end > 0
        && !authority.contains('@')
        && authority
            .strip_prefix(host)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with(':'))
}

#[test]
fn recording_urls_survive_damage() {
    let fixture = include_bytes!("../fixtures/hl_ws_pons_20261124.hlrec");
    let record = RecordReader::new(fixture.as_slice())
        .next()
        .expect("recording has a header")
        .expect("intact record");
    let open = FileOpen::parse(&record).expect("file_open");
    let mainnet = open.url().expect("recorded endpoint");
    let testnet = mainnet.replace("hyperliquid.", "hyperliquid-testnet.");
    let urls = [mainnet, testnet.as_str()];
    let hosts = urls.map(|url| {
        url.strip_prefix("wss://")
            .and_then(|rest| rest.split_once('/'))
            .expect("WebSocket endpoint with a path")
            .0
    });
    for (url, network) in urls.into_iter().zip(NETWORKS) {
        assert_eq!(Network::from_url(url), Some(network));
    }
    let seeds = [mainnet, &testnet, "api.hyperliquid.xyz:443"];
    damage_strings("Network::from_url", &seeds, |text| {
        let expected = hosts
            .iter()
            .zip(NETWORKS)
            .find_map(|(&host, network)| matches_recording_host(text, host).then_some(network));
        assert_eq!(Network::from_url(text), expected);
    });
}

#[test]
fn dex_names_survive_damage() {
    damage_strings("dex", &COINS, |coin| {
        assert_eq!(dex(coin), coin.find(':').map(|end| &coin[..end]));
    });
}

#[test]
fn instrument_names_survive_damage() {
    damage_strings("instrument_id", &COINS, |coin| {
        for network in NETWORKS {
            assert_eq!(
                instrument_id(network, coin),
                InstrumentId::derive(network.venue(), coin)
            );
        }
    });
}

#[test]
fn trade_cutoff_events_survive_damage() {
    let events = [
        "connected",
        "disconnected",
        "shutdown",
        "dropped",
        "file_open",
        "connecting",
        "connect_failed",
    ];
    let receipt = Timestamp::from_nanos(10);
    damage_strings("TradeCutoff::observe_meta", &events, |event| {
        for initial in [
            TradeCutoff::UnknownStart,
            TradeCutoff::ConnectedSince(Timestamp::EPOCH),
            TradeCutoff::Disconnected,
        ] {
            let mut cutoff = initial;
            cutoff.observe_meta(event, receipt);
            let expected = match event {
                "connected" => TradeCutoff::ConnectedSince(receipt),
                "disconnected" | "shutdown" => TradeCutoff::Disconnected,
                _ => initial,
            };
            assert_eq!(cutoff, expected);
        }
    });
}
