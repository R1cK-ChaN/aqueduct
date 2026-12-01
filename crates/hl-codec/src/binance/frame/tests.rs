//! Synthetic frames assembled from the field descriptions in the venue register.

use serde_json::{Value, json};

use super::*;

fn ticker() -> Value {
    json!({
        "e": "bookTicker", "s": "ToyQuote", "u": 37, "E": 19, "T": 17,
        "b": "1.25", "B": "0.375", "a": "1.5", "A": "0.625"
    })
}

fn depth() -> Value {
    json!({
        "e": "depthUpdate", "s": "ToyDepth", "E": 57, "T": 53,
        "U": 32, "u": 36, "pu": 31,
        "b": [["3", "8"], ["5", "1"]], "a": [["9", "6"], ["7", "4"]]
    })
}

fn trade() -> Value {
    json!({
        "e": "aggTrade", "s": "ToyTrade", "E": 73, "T": 71, "a": 9,
        "p": "4.25", "q": "8.125", "f": 27, "l": 29, "m": true
    })
}

fn level(px: &str, qty: &str) -> Level {
    Level {
        px: px.parse().expect("test price"),
        qty: qty.parse().expect("test quantity"),
        orders: 0,
    }
}

fn field_error(input: &str, expected: &str) {
    let error = decode_frame(input).expect_err("invalid field");
    assert!(
        matches!(&error, DecodeError::Field { field, .. } if *field == expected),
        "expected field {expected}, got {error}"
    );
}

// BN-10, BN-13, BN-14, BN-18, BN-19, BN-23 and BN-27.
#[test]
fn decodes_both_quotes_and_the_update_id() {
    let mut input = ticker();
    input["ps"] = json!("extra symbol");
    input["st"] = json!("extra kind");
    input["toyExtension"] = json!({"levels": [null, {"more": [2, 9]}]});
    assert_eq!(
        decode_frame(&input.to_string()),
        Ok(Frame::BookTicker(BookTicker {
            symbol: "ToyQuote".into(),
            event_time_ms: 19,
            transaction_time_ms: 17,
            update_id: 37,
            bid: level("1.25", "0.375"),
            ask: level("1.5", "0.625"),
        }))
    );
}

// BN-11, BN-13, BN-14, BN-18, BN-20, BN-21, BN-23, BN-25 and BN-27.
#[test]
fn decodes_every_depth_field_in_wire_order() {
    let mut input = depth();
    input["ps"] = json!("auxiliary");
    input["st"] = json!("auxiliary kind");
    assert_eq!(
        decode_frame(&input.to_string()),
        Ok(Frame::DepthUpdate(DepthUpdate {
            symbol: "ToyDepth".into(),
            event_time_ms: 57,
            transaction_time_ms: 53,
            first_update_id: 32,
            final_update_id: 36,
            previous_final_update_id: 31,
            bids: vec![level("3", "8"), level("5", "1")],
            asks: vec![level("9", "6"), level("7", "4")],
        }))
    );
}

// BN-12, BN-13, BN-14, BN-18, BN-22, BN-23, BN-24 and BN-27.
#[test]
fn decodes_trade_ids_price_full_quantity_and_maker() {
    let mut input = trade();
    input["nq"] = json!("0.03125");
    assert_eq!(
        decode_frame(&input.to_string()),
        Ok(Frame::AggregateTrade(AggregateTrade {
            symbol: "ToyTrade".into(),
            event_time_ms: 73,
            trade_time_ms: 71,
            aggregate_trade_id: TradeId(9),
            px: Px::from_e8(425_000_000),
            qty: Qty::from_e8(812_500_000),
            first_trade_id: 27,
            last_trade_id: 29,
            buyer_is_maker: true,
        }))
    );
}

// BN-13, BN-18, BN-19, BN-20 and BN-22. An empty ticker side lacks a required quote field.
#[test]
fn missing_and_mistyped_fields_name_the_wire_key() {
    for input in [ticker(), depth(), trade()] {
        for key in input.as_object().expect("test object").keys() {
            let mut damaged = input.clone();
            damaged.as_object_mut().expect("test object").remove(key);
            field_error(&damaged.to_string(), key);
            damaged[key] = Value::Null;
            field_error(&damaged.to_string(), key);
        }
    }
    for name in ["a", "b"] {
        let mut input = depth();
        for malformed in [
            json!({}),
            json!([["1"]]),
            json!([["1", "2", "3"]]),
            json!([[4, "1"]]),
            json!([["1", 4]]),
            json!([["2", "-1"]]),
        ] {
            input[name] = malformed;
            field_error(&input.to_string(), name);
        }
    }
}

// BN-10, BN-19 and BN-22.
#[test]
fn only_exact_nonnegative_prices_and_quantities_decode() {
    for (input, fields) in [
        (ticker(), &["a", "A", "b", "B"][..]),
        (trade(), &["p", "q"]),
    ] {
        for &field in fields {
            let mut input = input.clone();
            for bad in [
                json!(""),
                json!("+1"),
                json!("8e-1"),
                json!("0.000000001"),
                json!("-0.00000001"),
                json!("-92233720368.54775808"),
                json!("-92233720368.54775809"),
                json!("92233720368.54775808"),
                json!(3),
            ] {
                input[field] = bad;
                field_error(&input.to_string(), field);
            }
        }
    }

    let mut input = ticker();
    input["b"] = json!("0");
    input["B"] = json!("0.000000000");
    input["a"] = json!("92233720368.54775807000");
    input["A"] = json!("92233720368.54775807");
    let Frame::BookTicker(book) = decode_frame(&input.to_string()).expect("exact endpoints") else {
        panic!("expected book ticker");
    };
    assert_eq!((book.bid.px.as_e8(), book.bid.qty.as_e8()), (0, 0));
    assert_eq!(
        (book.ask.px.as_e8(), book.ask.qty.as_e8()),
        (i64::MAX, i64::MAX)
    );
}

// BN-14, BN-19, BN-20, BN-22 and BN-27.
#[test]
fn integer_fields_reject_strings_fractions_exponents_and_overflow() {
    for (input, fields) in [
        (depth(), &["E", "T", "U", "u", "pu"][..]),
        (trade(), &["a", "f", "l"]),
    ] {
        for &field in fields {
            let mut input = input.clone();
            input[field] = json!("integer-token");
            let template = input.to_string();
            let (maximum, overflow) = if matches!(field, "E" | "T") {
                ("9223372036854775807", "9223372036854775808")
            } else {
                ("18446744073709551615", "18446744073709551616")
            };
            for token in [r#""2""#, "2.25", "2e0", "-1", overflow] {
                field_error(&template.replace(r#""integer-token""#, token), field);
            }
            for token in ["0", maximum] {
                let text = template.replace(r#""integer-token""#, token);
                decode_frame(&text).expect("exact integer endpoint");
            }
        }
    }
}

// BN-8 and BN-13.
#[test]
fn recognizes_null_results_and_structured_subscription_errors() {
    for input in [
        json!({"id": 4, "result": null}),
        json!({"id": 4, "code": -7, "msg": "test response"}),
        json!({"id": 4, "error": {"code": -7, "msg": "test response", "extra": [1, 2]}}),
        json!({"id": 4, "error": {"detail": {"reasons": ["toy error"]}}}),
        json!({"id": 4, "result": {"code": -7, "msg": "test response"}}),
    ] {
        assert_eq!(decode_frame(&input.to_string()), Ok(Frame::Acknowledgement));
    }
    for input in [
        "",
        "[",
        "7",
        "null",
        r#""text""#,
        "[]",
        "{}",
        r#"{"result":null}"#,
        r#"{"id":4}"#,
        r#"{"id":4,"error":"bad"}"#,
        r#"{"id":4,"result":{}}"#,
        r#"{"id":4,"code":"-7","msg":"bad"}"#,
        r#"{"id":4,"result":{"code":-7}}"#,
    ] {
        assert!(decode_frame(input).is_err(), "{input}");
    }
}

// BN-8, BN-13, BN-19 and BN-23.
#[test]
fn event_tag_takes_precedence_over_acknowledgement_fields() {
    let text = r#"{"id":1,"result":null,"e":"toy\u0045vent","T":{},"extra":[3]}"#;
    assert_eq!(
        decode_frame(text),
        Ok(Frame::UnknownEvent("toyEvent".into()))
    );
    field_error(r#"{"e":"bookTicker","id":1,"result":null}"#, "s");
    field_error(r#"{"e":null,"id":1,"result":null}"#, "e");
}
