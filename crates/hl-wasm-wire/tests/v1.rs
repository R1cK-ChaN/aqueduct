//! Byte-for-byte conformance vectors for RFC 0013 D3.
use hl_strategy::{RuleVersion, TimerRequest};
use hl_types::*;
use hl_wasm_wire::*;

const INST: InstrumentId = InstrumentId::new(0x01020304);
const ID: ClientOrderId = ClientOrderId::from_u128(0x100f0e0d0c0b0a090807060504030201);
const TS: Timestamp = Timestamp::from_nanos(-2);
const SEQ: u64 = 0x0807060504030201;
const PRICE: Px = Px::from_e8(-3);
const SIZE: Qty = Qty::from_e8(0x0807060504030201);
const LEVEL: Level = Level {
    px: PRICE,
    qty: SIZE,
    orders: 0x04030201,
};

fn hex(text: &str) -> Vec<u8> {
    let digits: String = text.split_whitespace().collect();
    assert_eq!(digits.len() % 2, 0);
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).expect("hex"))
        .collect()
}

#[test]
fn build_frames() {
    let pairs = vec![("x".into(), "λ".into())];
    let mut bytes = Vec::new();
    for (p, golden) in [
        (&[][..], "01 04030201 00000000"),
        (
            pairs.as_slice(),
            "01 04030201 01000000 01000000 78 02000000 cebb",
        ),
    ] {
        encode_build(&mut bytes, 1, INST, p).expect("build");
        assert_eq!(bytes, hex(golden));
        assert_eq!(decode_build(&bytes), Ok((1, INST, p.to_vec())));
    }
    for (reply, golden) in [
        (Ok(&[][..]), "00 00000000"),
        (
            Ok(pairs.as_slice()),
            "00 01000000 01000000 78 02000000 cebb",
        ),
        (Err("λ"), "01 02000000 cebb"),
    ] {
        encode_build_reply(&mut bytes, reply).expect("reply");
        assert_eq!(bytes, hex(golden));
        assert_eq!(
            decode_build_reply(&bytes),
            Ok(reply.map(|p| p.to_vec()).map_err(str::to_owned))
        );
    }
    assert!(decode_build_reply(&hex("01 01000000 ff")).is_err());
    assert!(decode_build_reply(&hex("00 ffffffff")).is_err());
    assert!(decode_build_reply(&hex("02")).is_err());
}

fn event_vector(delta: RuleDelta, event: Event, golden: &str) {
    let expected = hex(golden);
    let mut bytes = Vec::new();
    encode_event(&mut bytes, delta, &event).expect("encode event");
    assert_eq!(bytes, expected);
    assert_eq!(decode_event(&bytes), Ok((delta, event)));
    for end in 0..bytes.len() {
        assert!(decode_event(&bytes[..end]).is_err());
    }
    bytes.push(0);
    assert!(decode_event(&bytes).is_err());
}

#[test]
fn rule_delta_and_timer() {
    let timer = Event::Timer(TimerEvent {
        id: TimerId(SEQ),
        ts_local: TS,
    });
    let version = RuleVersion::new(TS, 6, SEQ).expect("version");
    for (delta, prefix) in [
        (RuleDelta::Unchanged, "00"),
        (RuleDelta::Clear, "01"),
        (
            RuleDelta::Replace(version),
            "02 feffffffffffffff 06 0102030405060708",
        ),
    ] {
        event_vector(
            delta,
            timer.clone(),
            &format!("{prefix} 00 0102030405060708 feffffffffffffff"),
        );
    }
    assert!(
        decode_event(&hex(
            "02 feffffffffffffff 07 0102030405060708 00 0102030405060708 feffffffffffffff"
        ))
        .is_err()
    );
}

#[test]
fn all_market_payloads() {
    let level = "fdffffffffffffff 0102030405060708 01020304";
    let cases = [
        (
            MarketEventKind::L2Snapshot(L2Snapshot {
                bids: vec![LEVEL],
                asks: vec![],
            }),
            format!("00 01000000 {level} 00000000"),
        ),
        (
            MarketEventKind::L2Diff(L2Diff {
                remove_bids: vec![0x10111213],
                remove_asks: vec![],
                set_bids: vec![],
                set_asks: vec![LEVEL],
            }),
            format!("01 01000000 13121110 00000000 00000000 01000000 {level}"),
        ),
        (
            MarketEventKind::Bbo(Bbo {
                bid: Some(LEVEL),
                ask: None,
            }),
            format!("02 01 {level} 00"),
        ),
        (
            MarketEventKind::Bbo(Bbo {
                bid: None,
                ask: Some(LEVEL),
            }),
            format!("02 00 01 {level}"),
        ),
        (
            MarketEventKind::Trade(Trade {
                tid: TradeId(SEQ),
                px: PRICE,
                qty: SIZE,
                aggressor: Side::Sell,
            }),
            "03 0102030405060708 fdffffffffffffff 0102030405060708 01".into(),
        ),
        (MarketEventKind::FeedGap, "04".into()),
    ];
    for (kind, suffix) in cases {
        let m = Event::Market(MarketEvent {
            instrument: INST,
            ts_exch: TS,
            ts_local: Timestamp::from_nanos(1),
            kind,
        });
        event_vector(
            RuleDelta::Clear,
            m,
            &format!("01 01 04030201 feffffffffffffff 0100000000000000 {suffix}"),
        );
    }
}

#[test]
fn all_order_reports_and_reasons() {
    use OrderEventKind::*;
    let check = |kind, suffix: &str| {
        let report = Event::Order(OrderEvent {
            instrument: INST,
            cloid: ID,
            ts_exch: TS,
            ts_local: Timestamp::from_nanos(1),
            kind,
        });
        event_vector(
            RuleDelta::Unchanged,
            report,
            &format!(
                "00 02 04030201 0102030405060708090a0b0c0d0e0f10 feffffffffffffff 0100000000000000 {suffix}"
            ),
        );
    };
    check(Accepted { oid: OrderId(SEQ) }, "00 0102030405060708");
    for (tag, reason) in [
        RejectReason::WouldCross,
        RejectReason::BelowMinNotional,
        RejectReason::InvalidOrder,
        RejectReason::DuplicateClientOrderId,
        RejectReason::UnknownOrder,
        RejectReason::Unsupported,
    ]
    .into_iter()
    .enumerate()
    {
        check(Rejected { reason }, &format!("01 {tag:02x}"));
    }
    for (tag, liquidity) in [(0, Liquidity::Maker), (1, Liquidity::Taker)] {
        check(
            Filled(Fill {
                tid: TradeId(SEQ),
                oid: OrderId(1),
                side: Side::Buy,
                px: PRICE,
                qty: SIZE,
                liquidity,
                fee: Usd::from_e8(-4),
            }),
            &format!(
                "02 0102030405060708 0100000000000000 00 fdffffffffffffff 0102030405060708 {tag:02x} fcffffffffffffff"
            ),
        );
    }
    check(
        Modified {
            px: PRICE,
            qty: SIZE,
        },
        "03 fdffffffffffffff 0102030405060708",
    );
    check(
        ModifyRejected {
            reason: RejectReason::Unsupported,
        },
        "04 05",
    );
    check(
        Canceled {
            reason: CancelReason::Requested,
        },
        "05 00",
    );
    check(
        Canceled {
            reason: CancelReason::Venue,
        },
        "05 01",
    );
    check(
        CancelRejected {
            reason: RejectReason::UnknownOrder,
        },
        "06 04",
    );
}

#[test]
fn orders_and_timers() {
    let mut bytes = Vec::new();
    encode_actions(&mut bytes, &[], &[]).expect("empty");
    assert_eq!(bytes, [0; 8]);
    for (tag, tif) in [
        (0, TimeInForce::Alo),
        (1, TimeInForce::Gtc),
        (2, TimeInForce::Ioc),
    ] {
        let orders = [
            OrderAction::Place {
                cloid: ID,
                order: OrderSpec {
                    instrument: INST,
                    side: Side::Sell,
                    px: PRICE,
                    qty: SIZE,
                    tif,
                    reduce_only: true,
                },
            },
            OrderAction::Modify {
                instrument: INST,
                cloid: ID,
                px: PRICE,
                qty: SIZE,
            },
            OrderAction::Cancel {
                instrument: INST,
                cloid: ID,
            },
            OrderAction::CancelAll { instrument: None },
            OrderAction::CancelAll {
                instrument: Some(INST),
            },
        ];
        let timers = [TimerRequest {
            at: TS,
            id: TimerId(SEQ),
        }];
        let id = "0102030405060708090a0b0c0d0e0f10";
        let price_qty = "fdffffffffffffff 0102030405060708";
        let golden = format!(
            "05000000 00 {id} 04030201 01 {price_qty} {tag:02x} 01
                               01 04030201 {id} {price_qty} 02 04030201 {id}
                               03 00 03 01 04030201 01000000 feffffffffffffff 0102030405060708"
        );
        encode_actions(&mut bytes, &orders, &timers).expect("encode actions");
        assert_eq!(bytes, hex(&golden));
        let (mut got_orders, mut got_timers) = (vec![], vec![]);
        decode_actions(&bytes, &mut got_orders, &mut got_timers).expect("decode");
        assert_eq!(
            (got_orders.as_slice(), got_timers.as_slice()),
            (&orders[..], &timers[..])
        );
        for end in 0..bytes.len() {
            assert!(decode_actions(&bytes[..end], &mut got_orders, &mut got_timers).is_err());
            assert!(got_orders.is_empty() && got_timers.is_empty());
        }
        bytes.push(0);
        assert!(decode_actions(&bytes, &mut got_orders, &mut got_timers).is_err());
    }
}

#[test]
fn bounded_lengths_and_unrecognized_tags_are_rejected() {
    let prefix = "01000000 00 00000000000000000000000000000000 00000000";
    let amounts = "0000000000000000 0000000000000000";
    for invalid in [
        "01000000 09 00 00000000".into(),
        "01000000 03 02 00000000".into(),
        "00000000 ffffffff".into(),
        format!("{prefix} 02 {amounts} 00 00 00000000"),
        format!("{prefix} 00 {amounts} 03 00 00000000"),
        format!("{prefix} 00 {amounts} 00 02 00000000"),
    ] {
        assert!(decode_actions(&hex(&invalid), &mut vec![], &mut vec![]).is_err());
    }
    let orders = vec![OrderAction::CancelAll { instrument: None }; MAX_REQUESTS];
    let mut bytes = Vec::new();
    encode_actions(&mut bytes, &orders, &[]).expect("limit inclusive");
    decode_actions(&bytes, &mut vec![], &mut vec![]).expect("limit inclusive");
    bytes.truncate(bytes.len() - 4);
    bytes.extend_from_slice(&1_u32.to_le_bytes());
    bytes.extend_from_slice(&[0; 16]);
    assert!(decode_actions(&bytes, &mut vec![], &mut vec![]).is_err());
    assert!(decode_actions(&vec![0; MAX_FRAME + 1], &mut vec![], &mut vec![]).is_err());
    let text = "x".repeat(MAX_FRAME - 5);
    encode_build_reply(&mut bytes, Err(&text)).expect("exact cap");
    assert_eq!(bytes.len(), MAX_FRAME);
    assert_eq!(decode_build_reply(&bytes), Ok(Err(text.clone())));
    assert!(encode_build_reply(&mut bytes, Err(&(text + "x"))).is_err());
}

#[test]
fn fixed_seed_arbitrary_and_mutated_replies_never_panic() {
    let mut rng = 0xe57d_0844_729a_49b3_u64;
    let mut draw = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };
    let (mut orders, mut timers) = (vec![], vec![]);
    let seed = hex("02000000 03 01 04030201 03 00 01000000 feffffffffffffff 0102030405060708");
    for iteration in 0..8192 {
        let mut bytes = if iteration % 2 == 0 {
            (0..draw() % 128).map(|_| draw() as u8).collect()
        } else {
            let mut b = seed.clone();
            let index = draw() as usize % b.len();
            b[index] = draw() as u8;
            b
        };
        if decode_actions(&bytes, &mut orders, &mut timers).is_ok() {
            let original = bytes.clone();
            encode_actions(&mut bytes, &orders, &timers).expect("decoded actions encode");
            assert_eq!(bytes, original);
        } else {
            assert!(orders.is_empty() && timers.is_empty());
        }
        let _ = decode_build_reply(&bytes);
    }
}
