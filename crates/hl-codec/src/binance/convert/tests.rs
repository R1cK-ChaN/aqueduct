use hl_types::{Level, TradeId};
use serde_json::{Value, json};

use super::*;
use crate::binance::{Frame, decode_frame};

fn level(price: &str, quantity: &str) -> Level {
    Level {
        px: price.parse().expect("test price"),
        qty: quantity.parse().expect("test quantity"),
        orders: 0,
    }
}

fn depth(bids: Value, asks: Value) -> DepthUpdate {
    let text = json!({
        "e": "depthUpdate", "s": "TESTPAIR", "E": 19, "T": 11,
        "U": 4, "u": 5, "pu": 3, "b": bids, "a": asks,
    })
    .to_string();
    let Frame::DepthUpdate(record) = decode_frame(&text).expect("synthetic depth") else {
        panic!("expected a depth update");
    };
    record
}

#[test]
fn book_ticker_converts_both_quotes_and_transaction_time() {
    // BN-10, BN-14, BN-19, BN-27.
    let text = r#"{"e":"bookTicker","s":"TESTPAIR","u":4,"E":19,"T":11,"b":"2.5","B":"7","a":"3","A":"0.25"}"#;
    let Frame::BookTicker(record) = decode_frame(text).expect("synthetic book ticker") else {
        panic!("expected a book ticker");
    };
    assert_eq!(
        record.bbo(),
        Bbo {
            bid: Some(level("2.5", "7")),
            ask: Some(level("3", "0.25")),
        }
    );
    assert_eq!(
        exchange_timestamp(record.transaction_time_ms)
            .expect("T")
            .as_nanos(),
        11_000_000
    );
}

#[test]
fn depth_retains_every_level_and_finds_best_prices_in_any_order() {
    // BN-11, BN-14, BN-20, BN-21, BN-25, BN-27.
    for count in [1, 5, 20] {
        let ascending: Vec<_> = (0..count).collect();
        let descending: Vec<_> = (0..count).rev().collect();
        let shuffled: Vec<_> = (0..count).map(|i| (3 * i + 1) % count).collect();
        for (bid_order, ask_order) in [
            (&ascending, &descending),
            (&descending, &ascending),
            (&shuffled, &shuffled),
        ] {
            let side = |order: &[usize], offset: usize| -> Vec<[String; 2]> {
                order
                    .iter()
                    .map(|i| [(offset + i).to_string(), (i + 1).to_string()])
                    .collect()
            };
            let bids = side(bid_order, 1);
            let asks = side(ask_order, 30);
            let record = depth(json!(bids), json!(asks));
            let levels = |pairs: &[[String; 2]]| -> Vec<Level> {
                pairs.iter().map(|[px, qty]| level(px, qty)).collect()
            };
            assert_eq!(record.bids, levels(&bids));
            assert_eq!(record.asks, levels(&asks));
            let best = count.to_string();
            assert_eq!(
                record.bbo(),
                Some(Bbo {
                    bid: Some(level(&best, &best)),
                    ask: Some(level("30", "1")),
                })
            );
            assert_eq!(
                exchange_timestamp(record.transaction_time_ms)
                    .expect("T")
                    .as_nanos(),
                11_000_000
            );
        }
    }
}

#[test]
fn depth_with_an_empty_side_has_no_bbo() {
    // BN-20, BN-21, BN-25.
    let one = json!([["3", "4"]]);
    for (bids, asks) in [
        (json!([]), one.clone()),
        (one, json!([])),
        (json!([]), json!([])),
    ] {
        assert_eq!(depth(bids, asks).bbo(), None);
    }
}

#[test]
fn equal_best_prices_keep_the_first_quantity_including_zero() {
    // BN-20, BN-25.
    let record = depth(
        json!([["2", "9"], ["4", "0"], ["4", "3"]]),
        json!([["7", "5"], ["6", "8"], ["6", "2"]]),
    );
    assert_eq!(
        record.bbo(),
        Some(Bbo {
            bid: Some(level("4", "0")),
            ask: Some(level("6", "8")),
        })
    );
}

#[test]
fn trade_uses_aggregate_id_full_quantity_and_the_taking_side() {
    // BN-12, BN-14, BN-22, BN-23, BN-24, BN-27.
    for (maker, aggressor) in [(true, Side::Sell), (false, Side::Buy)] {
        let text = json!({
            "e": "aggTrade", "s": "TESTPAIR", "E": 32, "T": 17, "a": 5,
            "p": "3.25", "q": "0.875", "nq": "0.125", "f": 8, "l": 9, "m": maker,
        })
        .to_string();
        let Frame::AggregateTrade(record) = decode_frame(&text).expect("synthetic trade") else {
            panic!("expected an aggregate trade");
        };
        assert_eq!(
            record.trade(),
            Trade {
                tid: TradeId(5),
                px: "3.25".parse().expect("test price"),
                qty: "0.875".parse().expect("test quantity"),
                aggressor,
            }
        );
        assert_eq!(
            exchange_timestamp(record.trade_time_ms)
                .expect("T")
                .as_nanos(),
            17_000_000
        );
    }
}

#[test]
fn transaction_time_must_fit_in_nonnegative_nanoseconds() {
    // BN-14, BN-27.
    assert_eq!(exchange_timestamp(0), Ok(Timestamp::EPOCH));
    let limit = i64::MAX / 1_000_000;
    assert_eq!(
        exchange_timestamp(limit)
            .expect("last millisecond")
            .as_nanos(),
        9_223_372_036_854_000_000
    );
    for millis in [i64::MIN, -1, limit + 1, i64::MAX] {
        assert!(matches!(
            exchange_timestamp(millis),
            Err(DecodeError::Field { field: "T", .. })
        ));
    }
}
