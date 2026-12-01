use hl_codec::binance::{
    self, Frame, StreamKind, SubscriptionMethod, decode_frame, exchange_timestamp, is_futures_url,
    parse_subscription_request,
};
use hl_types::{InstrumentId, Side, Timestamp};
use serde_json::{Value, json};

use super::{Cases, U64_LIMITS, text_boundary};

const TICKER: &str =
    r#"{"e":"bookTicker","s":"LAB","E":31,"T":28,"u":5,"b":"1.5","B":"7","a":"3","A":"4"}"#;
const DEPTH: &str = r#"{"e":"depthUpdate","s":"LAB","E":39,"T":36,"U":18,"u":24,"pu":17,"b":[["1","4"],["2","6"]],"a":[["5","8"],["3","9"]]}"#;
const TRADE: &str =
    r#"{"e":"aggTrade","s":"LAB","E":43,"T":41,"a":6,"p":"3","q":"2.5","f":27,"l":29,"m":false}"#;

fn damage_json(cases: &mut Cases, name: &str, seed: &str, accepts: fn(&[u8]) -> bool) {
    assert!(accepts(seed.as_bytes()), "valid {name} seed");
    let check = |bytes: &[u8]| {
        accepts(bytes);
    };
    cases.bytes(name, seed.as_bytes(), &[], check);
    cases.json(name, seed.as_bytes(), check);
}

fn frame_accepts(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let Ok(frame) = decode_frame(text) else {
        return false;
    };

    let millis = match frame {
        Frame::BookTicker(record) => {
            let bbo = record.bbo();
            assert_eq!((bbo.bid, bbo.ask), (Some(record.bid), Some(record.ask)));
            record.transaction_time_ms
        }
        Frame::DepthUpdate(record) => {
            if let Some(bbo) = record.bbo() {
                let bid = bbo.bid.expect("best bid");
                let ask = bbo.ask.expect("best ask");
                assert!(record.bids.contains(&bid) && record.bids.iter().all(|l| l.px <= bid.px));
                assert!(record.asks.contains(&ask) && record.asks.iter().all(|l| l.px >= ask.px));
            } else {
                assert!(record.bids.is_empty() || record.asks.is_empty());
            }
            record.transaction_time_ms
        }
        Frame::AggregateTrade(record) => {
            let trade = record.trade();
            assert_eq!(
                (trade.tid, trade.px, trade.qty),
                (record.aggregate_trade_id, record.px, record.qty)
            );
            let side = if record.buyer_is_maker {
                Side::Sell
            } else {
                Side::Buy
            };
            assert_eq!(trade.aggressor, side);
            record.trade_time_ms
        }
        Frame::Acknowledgement => return true,
        Frame::UnknownEvent(name) => {
            assert!(!matches!(
                name.as_str(),
                "bookTicker" | "depthUpdate" | "aggTrade"
            ));
            return true;
        }
    };
    assert!(millis >= 0);
    assert_eq!(
        exchange_timestamp(millis).ok().map(Timestamp::as_nanos),
        millis.checked_mul(1_000_000)
    );
    true
}

// BN-8, BN-10, BN-13, BN-14, BN-18 through BN-25, BN-27.
#[test]
fn frames_survive_damage() {
    let mut cases = Cases::new("binance::decode_frame");
    for (name, seed) in [
        ("ticker", TICKER),
        ("depth", DEPTH),
        ("trade", TRADE),
        ("acknowledgement", r#"{"id":8,"result":null}"#),
        (
            "error acknowledgement",
            r#"{"id":9,"error":{"code":-7,"msg":"synthetic"}}"#,
        ),
        ("unknown event", r#"{"e":"labEvent","extra":{"flags":[]}}"#),
    ] {
        damage_json(&mut cases, name, seed, frame_accepts);
    }

    let millis = [
        ("-1", false),
        ("0", true),
        ("9223372036854", true),
        ("9223372036855", true),
        ("9223372036854775807", true),
        ("9223372036854775808", false),
    ];
    let decimals = [
        ("-0.00000001", false),
        ("0", true),
        ("0.000000010", true),
        ("0.000000001", false),
        ("92233720368.54775807", true),
        ("92233720368.54775808", false),
    ];
    let ticker = serde_json::from_str(TICKER).expect("ticker seed");
    let depth = serde_json::from_str(DEPTH).expect("depth seed");
    let trade = serde_json::from_str(TRADE).expect("trade seed");
    for (seed, paths, limits) in [
        (&ticker, &["/b", "/B", "/a", "/A"][..], decimals.as_slice()),
        (&depth, &["/b/0/0", "/b/0/1", "/a/0/0", "/a/0/1"], &decimals),
        (&trade, &["/p", "/q"], &decimals),
        (&ticker, &["/u"], U64_LIMITS.as_slice()),
        (&depth, &["/U", "/u", "/pu"], &U64_LIMITS),
        (&trade, &["/a", "/f", "/l"], &U64_LIMITS),
    ] {
        for path in paths {
            cases.field(seed, path, limits, frame_accepts);
        }
    }
    for seed in [&ticker, &depth, &trade] {
        for path in ["/E", "/T"] {
            cases.field(seed, path, &millis, frame_accepts);
        }
    }
    let digits = "9".repeat(16 * 1024);
    for field in ["p", "a", "E"] {
        cases.field(&trade, &format!("/{field}"), &[(&digits, false)], |bytes| {
            let text = std::str::from_utf8(bytes).expect("generated JSON");
            let error = decode_frame(text).expect_err("number out of range");
            assert!(
                matches!(error, binance::DecodeError::Field { field: name, .. } if name == field)
            );
            false
        });
    }
    cases.finish();
}

fn request_accepts(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let Some(request) = parse_subscription_request(text) else {
        return false;
    };
    let wire: Value = serde_json::from_str(text).expect("subscription request");
    let method = match request.method {
        SubscriptionMethod::Subscribe => "SUBSCRIBE",
        SubscriptionMethod::Unsubscribe => "UNSUBSCRIBE",
    };
    assert_eq!(wire["method"], method);
    let params = wire["params"].as_array().expect("stream array");
    assert_eq!(params.len(), request.streams.len());
    for (name, stream) in params.iter().zip(request.streams) {
        let (symbol, _) = name
            .as_str()
            .expect("stream name")
            .split_once('@')
            .expect("stream separator");
        assert_eq!(stream.symbol, symbol.to_lowercase());
        if let StreamKind::PartialDepth(levels) = stream.kind {
            assert!(matches!(levels, 5 | 10 | 20));
        }
    }
    true
}

// BN-8 through BN-12, BN-20 and BN-21.
#[test]
fn subscription_requests_survive_damage() {
    let mut cases = Cases::new("binance::parse_subscription_request");
    for seed in [
        r#"{"method":"SUBSCRIBE","params":["LAB@bookTicker","Lab@depth5@100ms","lab@aggTrade"],"id":4}"#,
        r#"{"params":["lab@depth","!lab@arr","lab@extra"],"method":"UNSUBSCRIBE","id":7}"#,
    ] {
        damage_json(&mut cases, "request", seed, request_accepts);
    }

    for count in [
        "0",
        "255",
        "256",
        "18446744073709551616",
        &"9".repeat(16 * 1024),
    ] {
        cases.case(format_args!("depth level count {count:.32}"), || {
            let wire =
                json!({"method": "SUBSCRIBE", "params": [format!("lab@depth{count}")], "id": 1});
            let request = parse_subscription_request(&wire.to_string()).expect("stream request");
            assert_eq!(request.streams[0].kind, StreamKind::Other);
        });
        cases.case(format_args!("numeric parameter {count:.32}"), || {
            let wire = format!(r#"{{"method":"UNSUBSCRIBE","params":[{count}],"id":1}}"#);
            assert!(parse_subscription_request(&wire).is_none());
        });
    }
    cases.finish();
}

// BN-6 and BN-7.
#[test]
fn recording_urls_survive_damage() {
    const HOST: &str = "fstream.binance.com";
    let mut cases = Cases::new("binance::is_futures_url");
    let check = |text: &str| {
        let rest = text.split_once("://").map_or(text, |(_, rest)| rest);
        let authority = rest.split(['/', '?']).next().expect("authority");
        let matches_host = authority
            .strip_prefix(HOST)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with(':'));
        assert_eq!(
            is_futures_url(text),
            matches_host && !authority.contains('@')
        );
    };
    for url in [
        "wss://fstream.binance.com/public/ws",
        "wss://fstream.binance.com:443/market/ws",
        "fstream.binance.com/ws?stream=lab",
        "wss://fstream.binance.com:443@invalid.example/ws",
    ] {
        check(url);
        cases.bytes(url, url.as_bytes(), &[], |bytes| {
            text_boundary(bytes, check)
        });
    }
    for number in ["0", "65535", "65536", &"9".repeat(16 * 1024)] {
        cases.case(format_args!("port {number:.32}"), || {
            check(&format!("wss://{HOST}:{number}/ws"))
        });
    }
    cases.case("long host label", || {
        check(&format!("{}.{}", "x".repeat(64 * 1024), HOST))
    });
    cases.finish();
}

// BN-9, BN-18 and RFC 0009 D5.
#[test]
fn instrument_names_survive_damage() {
    let mut cases = Cases::new("binance::instrument_id");
    let check = |text: &str| {
        assert_eq!(
            binance::instrument_id(text),
            InstrumentId::derive(binance::VENUE, text)
        );
    };
    for symbol in ["Lab", "LAB:β", "lab@depth"] {
        check(symbol);
        cases.bytes(symbol, symbol.as_bytes(), &[], |bytes| {
            text_boundary(bytes, check)
        });
    }
    for (label, text) in [
        ("long symbol", "x".repeat(64 * 1024)),
        ("long number", "9".repeat(16 * 1024)),
    ] {
        cases.case(label, || check(&text));
    }
    cases.finish();
}
