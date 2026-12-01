use hl_types::{L2Diff, L2Snapshot};

use super::*;

fn level(price: &str, size: &str) -> Level {
    Level {
        px: px(price),
        qty: qty(size),
        orders: 0,
    }
}

fn depth(instrument: InstrumentId, at_ms: i64, kind: MarketEventKind) -> MarketEvent {
    MarketEvent {
        instrument,
        ts_exch: ms(at_ms),
        ts_local: ms(at_ms),
        kind,
    }
}

fn snapshot(
    instrument: InstrumentId,
    at_ms: i64,
    bids: &[(&str, &str)],
    asks: &[(&str, &str)],
) -> MarketEvent {
    let side = |levels: &[(&str, &str)]| {
        levels
            .iter()
            .map(|&(price, size)| level(price, size))
            .collect()
    };
    depth(
        instrument,
        at_ms,
        MarketEventKind::L2Snapshot(L2Snapshot {
            bids: side(bids),
            asks: side(asks),
        }),
    )
}

fn diff(instrument: InstrumentId, at_ms: i64, diff: L2Diff) -> MarketEvent {
    depth(instrument, at_ms, MarketEventKind::L2Diff(diff))
}

fn gap(instrument: InstrumentId, at_ms: i64) -> MarketEvent {
    depth(instrument, at_ms, MarketEventKind::FeedGap)
}

fn feed(sim: &mut SimGateway, events: &[MarketEvent]) {
    for event in events {
        sim.on_market_event(event).unwrap();
    }
}

fn sides(sim: &SimGateway, instrument: InstrumentId) -> (Vec<Level>, Vec<Level>) {
    let book = sim.book(instrument).expect("book exists");
    (book.bids().to_vec(), book.asks().to_vec())
}

#[test]
fn snapshots_and_diffs_rebuild_each_instruments_visible_book() {
    let mut sim = sim(0, 0);
    assert!(sim.book(MON).is_none());
    feed(
        &mut sim,
        &[
            snapshot(MON, 10, &[("100", "10"), ("99", "5")], &[("101", "4")]),
            snapshot(JUP, 11, &[("2", "7")], &[("3", "8")]),
            diff(
                MON,
                12,
                L2Diff {
                    // Positions refer to the book before the diff.
                    remove_bids: vec![0],
                    set_bids: vec![level("99.5", "3")],
                    set_asks: vec![level("101", "6"), level("102", "1")],
                    ..L2Diff::default()
                },
            ),
        ],
    );
    assert_eq!(
        sides(&sim, MON),
        (
            vec![level("99.5", "3"), level("99", "5")],
            vec![level("101", "6"), level("102", "1")],
        )
    );
    assert_eq!(
        sides(&sim, JUP),
        (vec![level("2", "7")], vec![level("3", "8")])
    );
    assert_eq!(
        sim.book_counts(),
        BookCounts {
            snapshots: 2,
            diffs_applied: 1,
            ..BookCounts::default()
        }
    );
}

#[test]
fn a_diff_at_or_before_its_snapshot_time_is_skipped() {
    let mut sim = sim(0, 0);
    let unchanged = (vec![level("100", "10")], vec![level("101", "4")]);
    let change = L2Diff {
        set_bids: vec![level("100", "1")],
        ..L2Diff::default()
    };
    feed(
        &mut sim,
        &[
            snapshot(MON, 10, &[("100", "10")], &[("101", "4")]),
            diff(MON, 9, change.clone()),
            diff(MON, 10, change.clone()),
        ],
    );
    assert_eq!(sides(&sim, MON), unchanged);
    assert!(sim.book(MON).unwrap().is_synced());
    feed(&mut sim, &[diff(MON, 11, change)]);
    assert_eq!(sides(&sim, MON).0, [level("100", "1")]);
    assert_eq!(
        sim.book_counts(),
        BookCounts {
            snapshots: 1,
            diffs_stale: 2,
            diffs_applied: 1,
            ..BookCounts::default()
        }
    );
}

#[test]
fn diffs_wait_for_a_snapshot_after_a_gap_or_an_inconsistent_diff() {
    let mut sim = sim(0, 0);
    let any = || L2Diff {
        set_asks: vec![level("105", "1")],
        ..L2Diff::default()
    };
    let synced = |sim: &SimGateway| sim.book(MON).unwrap().is_synced();

    // Before the first snapshot.
    feed(&mut sim, &[diff(MON, 1, any())]);
    assert!(!synced(&sim));
    assert_eq!(sides(&sim, MON), (vec![], vec![]));

    // A removal past the end of the side drops the book out of sync.
    feed(
        &mut sim,
        &[
            snapshot(MON, 2, &[("100", "1")], &[("101", "1")]),
            diff(
                MON,
                3,
                L2Diff {
                    remove_bids: vec![5],
                    ..L2Diff::default()
                },
            ),
            diff(MON, 4, any()),
        ],
    );
    assert!(!synced(&sim));
    assert_eq!(sides(&sim, MON), (vec![], vec![]));

    // A gap on another instrument leaves this book alone. A gap on this one
    // drops it until the next snapshot, and a repeated gap counts once.
    feed(
        &mut sim,
        &[
            snapshot(MON, 5, &[("100", "1")], &[("101", "1")]),
            snapshot(JUP, 5, &[("2", "1")], &[("3", "1")]),
            gap(JUP, 6),
        ],
    );
    assert!(synced(&sim));
    feed(&mut sim, &[gap(MON, 7), gap(MON, 8), diff(MON, 9, any())]);
    assert!(!synced(&sim));
    feed(&mut sim, &[snapshot(MON, 10, &[("100", "2")], &[])]);
    assert_eq!(sides(&sim, MON), (vec![level("100", "2")], vec![]));

    assert_eq!(
        sim.book_counts(),
        BookCounts {
            snapshots: 4,
            diffs_unsynced: 3,
            diffs_rejected: 1,
            gap_desyncs: 2,
            ..BookCounts::default()
        }
    );
}

#[test]
fn an_inconsistent_snapshot_leaves_the_book_out_of_sync() {
    let mut sim = sim(0, 0);
    feed(
        &mut sim,
        &[
            snapshot(MON, 1, &[("100", "1")], &[("101", "1")]),
            snapshot(MON, 2, &[("101", "1")], &[("100", "1")]),
        ],
    );
    assert!(!sim.book(MON).unwrap().is_synced());
    assert_eq!(
        sim.book_counts(),
        BookCounts {
            snapshots: 1,
            snapshots_rejected: 1,
            ..BookCounts::default()
        }
    );
}

/// RFC 0007 D2 will read the book. Until then a diff changes neither the
/// post-only check nor matching.
#[test]
fn diffs_change_neither_validation_nor_fills_yet() {
    let mut sim = sim(0, 0);
    feed(
        &mut sim,
        &[
            bbo(1, "100", "101"),
            snapshot(MON, 1, &[("100", "10")], &[("101", "10")]),
            diff(
                MON,
                2,
                L2Diff {
                    set_asks: vec![level("100.5", "1")],
                    ..L2Diff::default()
                },
            ),
        ],
    );
    assert_eq!(
        sim.book(MON).unwrap().best_ask(),
        Some(&level("100.5", "1"))
    );
    sim.submit(ms(2), &[place(0, Side::Buy, "100.75", "1")]);
    sim.on_market_event(&bbo(3, "100", "101")).unwrap();
    assert_eq!(kinds(&mut sim, 3), [(0, accepted(1))]);

    // A trade at the order's price, behind the displayed queue, still does not fill it.
    sim.on_market_event(&trade(4, "100.75", "50", Side::Sell))
        .unwrap();
    assert!(poll(&mut sim, 4).is_empty());
}
