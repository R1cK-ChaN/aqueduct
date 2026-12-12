mod previous;

use super::*;
use crate::recording::GapCause;
use hl_types::{ClientOrderId, Fill, OrderId, OrderSpec, Px, Qty, TradeId, Usd};

const SPECIAL: &str = "\"\\\0\u{8}\t\n\u{c}\r\u{1f}雪🦀";

fn sample(index: u64) -> u64 {
    match index / 4 {
        0 => 0,
        1 => 1,
        2 => u64::MAX,
        3 => i64::MIN as u64,
        4 => i64::MAX as u64,
        5 => 100_000_000,
        6 => 12_340_000,
        _ => index.wrapping_mul(0x9e37_79b9_7f4a_7c15),
    }
}

fn sessions(index: u64, raw: u64, other: u64) -> (Session, previous::Session) {
    let present = index.is_multiple_of(2);
    let start = SessionStart {
        commit: format!("commit{SPECIAL}"),
        dirty: present,
        driver: if present { "paper" } else { "backtest" }.into(),
        network: if present {
            Network::Testnet
        } else {
            Network::Mainnet
        },
        source: present.then(|| SPECIAL.into()),
        coin: format!("SYNTH{SPECIAL}"),
        instrument: InstrumentId::new(raw as u32),
        process_start_wall_ns: present.then_some(raw as i64),
        strategy_name: format!("strategy{SPECIAL}"),
        strategy_tag: raw as u8,
        strategy: match index {
            0 => vec![
                (SPECIAL.into(), SPECIAL.repeat(256)),
                (SPECIAL.into(), "".into()),
            ],
            1 => vec![],
            _ => vec![
                (SPECIAL.into(), format!("{index}{SPECIAL}")),
                ("".into(), "".into()),
            ],
        },
        sim_model: format!("model{SPECIAL}"),
        sim: vec![(format!("key{SPECIAL}"), SPECIAL.into())],
        rules: if present {
            vec![
                RuleVersion::new(Timestamp::from_nanos(i64::MIN), 0, raw).unwrap(),
                RuleVersion::new(Timestamp::from_nanos(i64::MAX), 6, other).unwrap(),
            ]
        } else {
            vec![]
        },
    };
    let identity = ModuleIdentity {
        module_sha256: BinarySha256::parse(&"a".repeat(64)).unwrap(),
        module_abi: raw as u32,
        wasm_profile: SPECIAL,
        wasmtime_version: "1.2.3",
        runtime_target: "synthetic",
        build_fuel: raw,
        event_fuel: other,
        memory_bytes: raw as usize,
    };
    let strategy = if index % 4 < 2 {
        SessionStrategy::BuiltIn
    } else {
        SessionStrategy::Module(&identity)
    };
    (
        Session::with_strategy(&start, strategy),
        previous::Session::with_strategy(&start, strategy),
    )
}

fn orders(index: u64, session: &mut Session, reference: &mut previous::Session) {
    let raw = sample(index);
    let other = sample(index ^ 4);
    let now = Timestamp::from_nanos(raw as i64);
    let exchange = Timestamp::from_nanos(other as i64);
    let instrument = InstrumentId::new(raw as u32);
    let present = index.is_multiple_of(2);
    let cloid = ClientOrderId::from_u128(match raw {
        1 => 1,
        _ => u128::from(raw) << 64 | u128::from(raw.rotate_left(23)),
    });
    let side = if present { Side::Buy } else { Side::Sell };
    let px = Px::from_e8(raw as i64);
    let qty = Qty::from_e8(other as i64);
    let order = OrderSpec {
        instrument,
        side,
        px,
        qty,
        tif: [TimeInForce::Alo, TimeInForce::Gtc, TimeInForce::Ioc][index as usize % 3],
        reduce_only: index % 4 < 2,
    };
    for action in [
        OrderAction::Place { cloid, order },
        OrderAction::Modify {
            instrument,
            cloid,
            px,
            qty,
        },
        OrderAction::Cancel { instrument, cloid },
        OrderAction::CancelAll {
            instrument: present.then_some(instrument),
        },
    ] {
        session.action(now, &action);
        reference.action(now, &action);
    }

    let reason = [
        RejectReason::WouldCross,
        RejectReason::BelowMinNotional,
        RejectReason::InvalidOrder,
        RejectReason::DuplicateClientOrderId,
        RejectReason::UnknownOrder,
        RejectReason::Unsupported,
    ][index as usize % 6];
    let oid = OrderId(raw);
    let fee = Usd::from_e8(sample(index ^ 8) as i64);
    for kind in [
        OrderEventKind::Accepted { oid },
        OrderEventKind::Rejected { reason },
        OrderEventKind::Filled(Fill {
            tid: TradeId(other),
            oid,
            side,
            px,
            qty,
            liquidity: if index % 4 < 2 {
                Liquidity::Maker
            } else {
                Liquidity::Taker
            },
            fee,
        }),
        OrderEventKind::Modified { px, qty },
        OrderEventKind::ModifyRejected { reason },
        OrderEventKind::Canceled {
            reason: if present {
                CancelReason::Requested
            } else {
                CancelReason::Venue
            },
        },
        OrderEventKind::CancelRejected { reason },
    ] {
        let report = OrderEvent {
            instrument,
            cloid,
            ts_exch: exchange,
            ts_local: now,
            kind,
        };
        session.report(&report);
        reference.report(&report);
    }
}

#[test]
fn generated_rows_match_previous_encoder() {
    let mut rows = 0;
    for index in 0..6_000 {
        let raw = sample(index);
        let other = sample(index ^ 4);
        let present = index.is_multiple_of(2);
        let now = Timestamp::from_nanos(raw as i64);
        let exchange = Timestamp::from_nanos(other as i64);
        let instrument = InstrumentId::new(raw as u32);
        let (mut session, mut reference) = sessions(index, raw, other);
        orders(index, &mut session, &mut reference);
        let position = RawPosition {
            file_index: raw as usize,
            record_index: other,
        };
        let cause = [
            GapCause::Disconnected,
            GapCause::Shutdown,
            GapCause::Dropped,
            GapCause::ProcessChange,
            GapCause::Truncated,
            GapCause::L2DecodeError,
        ][index as usize % 6];
        let origin = EventOrigin {
            position,
            gap_cause: Some(cause),
        };
        session.gap(instrument, now, origin);
        reference.gap(instrument, now, origin);
        session.timer_set(TimerId(raw), now, exchange, other);
        reference.timer_set(TimerId(raw), now, exchange, other);
        session.timer_fired(TimerId(raw), now);
        reference.timer_fired(TimerId(raw), now);

        let qty = Qty::from_e8(other as i64);
        let late_print_misses = LatePrintMisses {
            trades: raw as usize,
            qty,
        };
        let boundary = CheckpointBoundary {
            cutoff: now,
            last_seq: present.then_some(raw),
            late_print_misses,
        };
        let last_raw = present.then_some(position);
        let manifest = if present {
            vec![
                ManifestEntry {
                    path: format!("{SPECIAL}/{index}"),
                    file_seq: Some(raw),
                    sha256: "a".repeat(64),
                },
                ManifestEntry {
                    path: "other".into(),
                    file_seq: None,
                    sha256: "b".repeat(64),
                },
            ]
        } else {
            vec![]
        };
        assert_eq!(
            checkpoint_line(boundary, last_raw, &manifest),
            previous::checkpoint_line(boundary, last_raw, &manifest),
        );
        let end = SessionEnd {
            stop: now,
            last_raw,
            manifest,
            pnl: PnlSummary {
                cash: Usd::from_e8(other as i64),
                position: qty,
                mark_px: present.then_some(Px::from_e8(raw as i64)),
                mark_ts_exch: present.then_some(exchange),
                notional: Usd::from_e8(index as i64),
                fees: Usd::from_e8(raw as i64),
                gross: Usd::from_e8(1),
                net: Usd::from_e8(-1),
                max_abs_position: Qty::from_e8(raw as i64),
                min_net: Usd::from_e8(-10),
                min_net_ts_exch: present.then_some(now),
            },
            open_orders: raw as usize,
            pending: PendingAtEnd {
                actions: other as usize,
                reports: index as usize,
                timers: 7,
            },
            late_print_misses,
        };
        session.finish(&end);
        reference.finish(&end);
        assert_eq!(session.lines().len(), reference.lines.len());
        for (line, expected) in session.lines().iter().zip(&reference.lines) {
            assert_eq!(line, expected, "sample {index}");
        }
        rows += session.lines().len() + 1;
    }
    assert!(rows >= 100_000);
}
