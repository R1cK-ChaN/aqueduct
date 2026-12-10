//! The recording driver selects frames, applies the trade cutoff and sets delivery time.

use hl_codec::hyperliquid::{Network, instrument_id};
use hl_codec::rawlog::{Record, RecordKind};
use hl_run::recording::{
    EventOrigin, GapCause, GapCounts, RawPosition, ReaderStats, RecordConverter,
};
use hl_sim::{BookCounts, SimConfig, SimGateway};
use hl_types::{
    Bbo, L2Diff, L2Snapshot, Level, MarketEvent, MarketEventKind, Side, Timestamp, Trade, TradeId,
};
use serde_json::{Value, json};

fn record(kind: RecordKind, wall_ms: i64, mono_ms: u64, payload: Value) -> Record {
    Record {
        kind,
        recv_wall_ns: Timestamp::from_millis(wall_ms).as_nanos(),
        recv_mono_ns: mono_ms * 1_000_000,
        payload: serde_json::to_vec(&payload).expect("encode synthetic record"),
    }
}

fn trade(coin: &str, time: u64, tid: u64) -> Value {
    json!({
        "coin": coin, "time": time, "tid": tid, "side": "A", "px": "98", "sz": "0.5",
        "hash": format!("0x{}", "00".repeat(32)),
        "users": [format!("0x{}", "01".repeat(20)), format!("0x{}", "02".repeat(20))]
    })
}

fn trades(wall_ms: i64, mono_ms: u64, rows: &[Value]) -> Record {
    record(
        RecordKind::RecvText,
        wall_ms,
        mono_ms,
        json!({"channel": "trades", "data": rows}),
    )
}

#[test]
fn checkpoint_raw_time_includes_a_frame_with_trades_on_both_sides_of_midnight() {
    const MIDNIGHT_MS: i64 = 86_400_000;
    let mut reader = RecordConverter::new(Network::Testnet, "BTC");
    let mut events = Vec::new();
    let anchor = Timestamp::from_millis(MIDNIGHT_MS - 10);
    reader
        .file_start(
            anchor.as_nanos(),
            0,
            Some(anchor.as_nanos()),
            false,
            &mut events,
        )
        .unwrap();
    assert_eq!(reader.checkpoint_record_time(&events), Some(anchor));

    let frame = trades(
        MIDNIGHT_MS - 1,
        8,
        &[trade("BTC", 86_399_998, 1), trade("BTC", 86_400_000, 2)],
    );
    reader.record(&frame, &mut events).unwrap();
    let before = Timestamp::from_millis(MIDNIGHT_MS - 1);
    let midnight = Timestamp::from_millis(MIDNIGHT_MS);
    assert_eq!([events[0].ts_local, events[1].ts_local], [before, midnight]);
    assert_eq!(reader.checkpoint_record_time(&events), Some(before));
    assert_eq!(reader.stop_time(), Some(midnight));
    events.clear();
    let control = record(RecordKind::SentText, MIDNIGHT_MS + 2, 9, json!({}));
    reader.record(&control, &mut events).unwrap();
    assert_eq!(
        reader.checkpoint_record_time(&events),
        Some(Timestamp::from_millis(MIDNIGHT_MS + 2))
    );
}

#[test]
fn mixed_trades_keep_frame_order_and_follow_the_connection_cutoff() {
    let mut reader = RecordConverter::new(Network::Testnet, "BTC");
    let mut events = Vec::new();
    reader
        .file_start(0, 0, Some(0), false, &mut events)
        .expect("start file");
    for input in [
        trades(8, 8, &[trade("BTC", 7, 1)]),
        record(RecordKind::Meta, 10, 11, json!({"event": "connected"})),
        trades(
            11,
            13,
            &[
                trade("BTC", 9, 2),
                trade("BTC", 12, 8),
                trade("btc", 9, 3),
                trade("ETH", 11, 4),
                trade("BTC", 10, 5),
            ],
        ),
        record(RecordKind::Meta, 15, 15, json!({"event": "disconnected"})),
        trades(16, 16, &[trade("BTC", 16, 9)]),
    ] {
        reader.record(&input, &mut events).expect("convert record");
    }

    let instrument = instrument_id(Network::Testnet, "BTC");
    let expected_trade = |tid, exchange_ms, local_ms| MarketEvent {
        instrument,
        ts_exch: Timestamp::from_millis(exchange_ms),
        ts_local: Timestamp::from_millis(local_ms),
        kind: MarketEventKind::Trade(Trade {
            tid: TradeId(tid),
            px: "98".parse().expect("valid price"),
            qty: "0.5".parse().expect("valid size"),
            aggressor: Side::Sell,
        }),
    };
    assert_eq!(
        events,
        [
            expected_trade(1, 7, 8),
            expected_trade(8, 12, 13),
            expected_trade(5, 10, 13),
            MarketEvent {
                instrument,
                ts_exch: Timestamp::from_millis(15),
                ts_local: Timestamp::from_millis(15),
                kind: MarketEventKind::FeedGap,
            },
        ]
    );
    assert_eq!(
        reader.stats(),
        &ReaderStats {
            trades_live: 3,
            trades_replayed: 2,
            feed_gaps: 1,
            gaps: GapCounts {
                disconnected: 1,
                ..GapCounts::default()
            },
            negative_latency: 1,
            exchange_time_out_of_order: 1,
            process_clock_raised: 2,
            process_clock_max_raise_ns: 2_000_000,
            ..ReaderStats::default()
        }
    );
}

#[test]
fn process_changes_and_truncation_suppress_trades_until_reconnect() {
    for (cause, anchor_ns, mono_ns) in [
        (GapCause::ProcessChange, 1_000_000, 0),
        (GapCause::Truncated, 0, 1_000_000),
    ] {
        let mut reader = RecordConverter::new(Network::Testnet, "BTC");
        let mut events = Vec::new();
        reader
            .file_start(0, 0, Some(0), false, &mut events)
            .unwrap();
        if cause == GapCause::Truncated {
            reader.truncated(&mut events).unwrap();
        }
        reader
            .file_start(
                1_000_000,
                mono_ns,
                Some(anchor_ns),
                cause == GapCause::ProcessChange,
                &mut events,
            )
            .unwrap();
        assert_eq!(reader.origins()[0].gap_cause, Some(cause));
        events.clear();
        reader
            .record(&trades(2, 1, &[trade("BTC", 2, 1)]), &mut events)
            .unwrap();
        assert!(events.is_empty(), "{cause:?}");
        for input in [
            record(RecordKind::Meta, 3, 2, json!({"event": "connected"})),
            trades(4, 3, &[trade("BTC", 3, 2)]),
        ] {
            reader.record(&input, &mut events).unwrap();
        }
        assert_eq!(events.len(), 1);
        assert!(
            matches!(&events[0].kind, MarketEventKind::Trade(trade) if trade.tid == TradeId(2))
        );
        assert_eq!(reader.stats().trades_replayed, 1);
        assert_eq!(reader.stats().trades_live, 1);
    }
}

#[test]
fn other_coins_leave_counters_unchanged_and_the_selected_depth_is_converted() {
    let mut reader = RecordConverter::new(Network::Mainnet, "BTC");
    let mut events = Vec::new();
    reader
        .file_start(0, 0, Some(0), false, &mut events)
        .expect("start file");
    let bbo = |coin| {
        json!({"channel": "bbo", "data": {
            "coin": coin, "time": 4, "bbo": [null, {"px": "103", "sz": "2", "n": 3}]
        }})
    };
    reader
        .record(&record(RecordKind::RecvText, 5, 5, bbo("BTC")), &mut events)
        .expect("convert selected BBO");
    let malformed = json!({"channel": "bbo", "data": {}});
    reader
        .record(&record(RecordKind::RecvText, 6, 6, malformed), &mut events)
        .expect("count decode error");
    let stats = ReaderStats {
        bbo: 1,
        decode_errors: 1,
        ..ReaderStats::default()
    };
    assert_eq!(reader.stats(), &stats);

    let book = |coin: &str, time: u64| json!({"channel": "l2Book", "data": {"coin": coin, "time": time, "levels": [[], []]}});
    let diff =
        |coin: &str, time: u64| json!({"channel": "l2", "data": {"u": {"c": coin, "t": time}}});
    for (wall, mono, frame) in [
        (7, 7, bbo("btc")),
        (8, 8, book("ETH", 8)),
        (9, 12, diff("ETH", 9)),
    ] {
        reader
            .record(
                &record(RecordKind::RecvText, wall, mono, frame),
                &mut events,
            )
            .expect("convert ignored frame");
        assert_eq!(reader.stats(), &stats);
    }
    assert_eq!(reader.stop_time(), Some(Timestamp::from_millis(12)));

    // The selected coin's books and diffs become events.
    for (wall, frame) in [(13, book("BTC", 13)), (14, diff("BTC", 14))] {
        reader
            .record(
                &record(RecordKind::RecvText, wall, wall as u64, frame),
                &mut events,
            )
            .expect("convert selected depth");
    }
    let stats = ReaderStats {
        l2_snapshots: 1,
        l2_diffs: 1,
        ..stats
    };
    assert_eq!(reader.stats(), &stats);
    let instrument = instrument_id(Network::Mainnet, "BTC");
    let at = |time| Timestamp::from_millis(time);
    assert_eq!(
        events,
        [
            MarketEvent {
                instrument,
                ts_exch: at(4),
                ts_local: at(5),
                kind: MarketEventKind::Bbo(Bbo {
                    bid: None,
                    ask: Some(Level {
                        px: "103".parse().expect("valid price"),
                        qty: "2".parse().expect("valid size"),
                        orders: 3,
                    }),
                }),
            },
            MarketEvent {
                instrument,
                ts_exch: at(13),
                ts_local: at(13),
                kind: MarketEventKind::L2Snapshot(L2Snapshot::default()),
            },
            MarketEvent {
                instrument,
                ts_exch: at(14),
                ts_local: at(14),
                kind: MarketEventKind::L2Diff(L2Diff::default()),
            },
        ]
    );
}

fn convert_depth_records(
    records: &[Record],
    split: usize,
) -> (Vec<MarketEvent>, Vec<EventOrigin>, ReaderStats) {
    let mut converter = RecordConverter::new(Network::Testnet, "A");
    let mut events = Vec::new();
    converter
        .file_start(0, 0, Some(0), false, &mut events)
        .expect("start synthetic recording");
    for (index, record) in records.iter().enumerate() {
        if index == split {
            converter
                .file_start(
                    record.recv_wall_ns,
                    record.recv_mono_ns,
                    Some(0),
                    false,
                    &mut events,
                )
                .expect("rotate synthetic recording");
        }
        converter
            .record(record, &mut events)
            .expect("convert record");
    }
    (events, converter.take_origins(), converter.stats().clone())
}

#[test]
fn failed_l2_frames_emit_gaps_for_the_selected_or_unknown_coin_at_every_split() {
    let snapshot = |time| {
        json!({"channel": "l2", "data": {"s": {
            "coin": "A", "time": time, "levels": [[], []]
        }}})
    };
    let diff = |time| json!({"channel": "l2", "data": {"u": {"c": "A", "t": time}}});
    let bad_diff = |coin| {
        json!({"channel": "l2", "data": {"u": {
            "c": coin, "t": 7, "l": [[{"p": "1", "s": "invalid"}], []]
        }}})
    };
    for failed in [bad_diff("A"), json!({"channel": "l2", "data": {"c": "!"}})] {
        let records: Vec<_> = [
            snapshot(1),
            bad_diff("B"),
            json!({"channel": "bbo", "data": {"coin": "A"}}),
            json!({"channel": "trades", "data": [{"coin": "A"}]}),
            json!({"channel": "l2Book", "data": {"coin": "A"}}),
            diff(6),
            failed,
            diff(8),
            diff(9),
            snapshot(10),
            diff(11),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, frame)| {
            let ms = index as i64 + 1;
            record(RecordKind::RecvText, ms, ms as u64, frame)
        })
        .collect();
        let (whole, _, stats) = convert_depth_records(&records, records.len());
        assert_eq!(stats.decode_errors, 5);
        assert_eq!(stats.feed_gaps, 1);
        assert_eq!(stats.gaps.l2_decode_error, 1);
        let gap = &whole[2];
        assert_eq!(gap.kind, MarketEventKind::FeedGap);
        assert_eq!(gap.instrument, instrument_id(Network::Testnet, "A"));
        assert_eq!(gap.ts_local, Timestamp::from_millis(7));

        let mut sim = SimGateway::new(SimConfig {
            order_latency: std::time::Duration::ZERO,
            report_latency: std::time::Duration::ZERO,
            maker_fee: "0".parse().unwrap(),
            min_order_notional: "0".parse().unwrap(),
        });
        for event in &whole {
            sim.on_market_event(event).unwrap();
        }
        assert_eq!(
            sim.book_counts(),
            BookCounts {
                snapshots: 2,
                diffs_applied: 2,
                diffs_unsynced: 2,
                gap_desyncs: 1,
                ..BookCounts::default()
            }
        );
        for split in 0..=records.len() {
            let (events, origins, split_stats) = convert_depth_records(&records, split);
            assert_eq!(events, whole, "split at {split}");
            assert_eq!(split_stats, stats);
            let origin = origins[2];
            assert_eq!(
                origin.gap_cause.map(GapCause::as_str),
                Some("l2_decode_error")
            );
            let expected = if split < 7 {
                RawPosition {
                    file_index: 1,
                    record_index: (7 - split) as u64,
                }
            } else {
                RawPosition {
                    file_index: 0,
                    record_index: 7,
                }
            };
            assert_eq!(origin.position, expected);
        }
    }
}
