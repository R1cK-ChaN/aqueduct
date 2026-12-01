//! Replays a real recording through the record converter into the simulator
//! and checks the simulator's visible book against an independent channel.
//!
//! The converter passes the selected coin's `l2` snapshot and diffs to the
//! simulator (HL-66, HL-71). For every block time at which both a book
//! update and a `bbo` message exist, the top of the simulator's book must
//! equal the `bbo` message (HL-137). This is the depth that RFC 0007 D2
//! reads.
//!
//! By default the test reads the PONS fixture shipped with `hl-codec`. Set
//! `HLMM_RAWLOG` and `HLMM_RAWLOG_COIN` to run the same check on any
//! decompressed recording of the Hyperliquid feed.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::time::Duration;

use hl_codec::hyperliquid::{Network, instrument_id};
use hl_codec::rawlog::{FileOpen, RecordReader};
use hl_run::recording::RecordConverter;
use hl_sim::{BookCounts, SimConfig, SimGateway};
use hl_types::{Level, MarketEventKind, Px, Qty, Timestamp};

type Top = (Option<(Px, Qty)>, Option<(Px, Qty)>);

fn top(bid: Option<&Level>, ask: Option<&Level>) -> Top {
    (
        bid.map(|level| (level.px, level.qty)),
        ask.map(|level| (level.px, level.qty)),
    )
}

#[test]
fn simulator_book_matches_the_bbo_channel() {
    let path = std::env::var_os("HLMM_RAWLOG").map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec")
        },
        PathBuf::from,
    );
    let coin = std::env::var("HLMM_RAWLOG_COIN").unwrap_or_else(|_| "PONS".to_owned());
    let instrument = instrument_id(Network::Mainnet, &coin);
    let file = File::open(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let mut records = RecordReader::new(BufReader::new(file)).map(|record| record.unwrap());

    let header = FileOpen::parse(&records.next().expect("file header")).unwrap();
    let anchor = header.chain_position().unwrap().process_start_wall_ns;
    let mut converter = RecordConverter::new(Network::Mainnet, &coin);
    let mut events = Vec::new();
    converter
        .file_start(
            header.opened_wall_ns,
            header.opened_mono_ns,
            anchor,
            false,
            &mut events,
        )
        .unwrap();
    // Later metadata records turn disconnects and shutdowns into feed gaps.
    for record in records {
        converter.record(&record, &mut events).unwrap();
    }

    let mut sim = SimGateway::new(SimConfig {
        order_latency: Duration::ZERO,
        report_latency: Duration::ZERO,
        maker_fee: "0".parse().unwrap(),
        min_order_notional: "0".parse().unwrap(),
    });
    let mut book_tops: BTreeMap<Timestamp, Top> = BTreeMap::new();
    let mut bbo_tops: BTreeMap<Timestamp, Top> = BTreeMap::new();
    for event in &events {
        sim.on_market_event(event).unwrap();
        match &event.kind {
            MarketEventKind::L2Snapshot(_) | MarketEventKind::L2Diff(_) => {
                let book = sim.book(instrument).expect("depth creates a book");
                assert!(
                    book.is_synced(),
                    "book fell out of sync at {:?}",
                    event.ts_exch
                );
                book_tops.insert(event.ts_exch, top(book.best_bid(), book.best_ask()));
            }
            MarketEventKind::Bbo(bbo) => {
                bbo_tops.insert(event.ts_exch, top(bbo.bid.as_ref(), bbo.ask.as_ref()));
            }
            MarketEventKind::Trade(_) | MarketEventKind::FeedGap => {}
        }
    }

    let mut compared = 0;
    for (time, bbo_top) in &bbo_tops {
        if let Some(book_top) = book_tops.get(time) {
            assert_eq!(book_top, bbo_top, "at {time:?}");
            compared += 1;
        }
    }
    let counts = sim.book_counts();
    let stats = converter.stats();
    println!(
        "{}: {coin} {counts:?}, {} bbo updates, {compared} compared",
        path.display(),
        bbo_tops.len()
    );
    assert_eq!(counts.snapshots, stats.l2_snapshots);
    assert_eq!(
        counts.diffs_applied + counts.diffs_stale,
        stats.l2_diffs,
        "every diff applies to a synced book"
    );
    assert_eq!(
        BookCounts {
            snapshots: 0,
            diffs_applied: 0,
            diffs_stale: 0,
            gap_desyncs: 0,
            ..counts
        },
        BookCounts::default(),
        "no unsynced or rejected input"
    );
    assert!(counts.diffs_applied >= 100, "only {counts:?}");
    assert!(compared >= 20, "only {compared} shared block times");
}
