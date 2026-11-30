use hl_codec::hyperliquid::{DecodeError, WsFrame, decode_ws_frame};
use hl_codec::rawlog::{RecordKind, RecordReader};
use hl_types::Timestamp;
use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;

use super::{Cases, FIXED_LIMITS, MILLIS_LIMITS, U32_LIMITS, U64_LIMITS};

// Compact versions of the book, diff, BBO and trade shapes in the WS unit tests.
const BOOK_DATA: &str = r#"{"coin":"SYNTH","time":17,"levels":[[{"px":"2","sz":"1","n":3}],[]]}"#;
const DIFF: &str = r#"{"channel":"l2","data":{"u":{"c":"SYNTH","t":17,"l":[[{"p":"2","s":"1"}],[]],"r":[[],[14]]}}}"#;
const BBO: &str = r#"{"channel":"bbo","data":{"coin":"SYNTH","time":17,"bbo":[null,{"px":"2.25","sz":"1.75","n":13}]}}"#;

fn recorded_compressed_diff() -> Vec<u8> {
    let recording = include_bytes!("../fixtures/hl_ws_pons_20261124.hlrec");
    for record in RecordReader::new(recording.as_slice()) {
        let record = record.expect("intact recording fixture");
        if record.kind == RecordKind::RecvText {
            let wire: Value = serde_json::from_slice(&record.payload).expect("recorded JSON");
            if wire["channel"] == "l2" && wire["data"]["c"].is_string() {
                return record.payload;
            }
        }
    }
    panic!("recording fixture must contain a compressed diff");
}

fn check_time(time: Timestamp) {
    assert!(time.as_nanos() >= 0);
    assert_eq!(time.as_nanos() % 1_000_000, 0);
}

fn decode_and_check(payload: &[u8]) -> Result<(), DecodeError> {
    #[derive(Deserialize)]
    struct Envelope<'a> {
        channel: String,
        #[serde(borrow, default)]
        data: Option<&'a RawValue>,
    }

    let frame = decode_ws_frame(payload)?;
    let envelope: Envelope<'_> =
        serde_json::from_slice(payload).expect("accepted frame has a channel");
    let channel = envelope.channel.as_str();
    match frame {
        WsFrame::Book(book) => {
            assert!(matches!(channel, "l2" | "l2Book"));
            check_time(book.time);
            assert!(book.bids.len() + book.asks.len() <= payload.len());
        }
        WsFrame::BookDiff(change) => {
            assert_eq!(channel, "l2");
            check_time(change.time);
            for level in change.diff.set_bids.iter().chain(&change.diff.set_asks) {
                assert_eq!(level.orders, 0);
            }
        }
        WsFrame::Bbo(bbo) => {
            assert_eq!(channel, "bbo");
            check_time(bbo.time);
        }
        WsFrame::Trades(trades) => {
            assert_eq!(channel, "trades");
            assert!(trades.len() <= payload.len());
            for trade in trades {
                check_time(trade.time);
            }
        }
        WsFrame::SubscriptionResponse => assert_eq!(channel, "subscriptionResponse"),
        WsFrame::Pong => assert_eq!(channel, "pong"),
        WsFrame::Error(message) => {
            assert_eq!(channel, "error");
            let data = envelope.data.expect("error frame has a message");
            let expected: String = serde_json::from_str(data.get()).expect("error message string");
            assert_eq!(message, expected);
        }
        WsFrame::Other { channel: name } => {
            assert_eq!(channel, name);
            assert!(!matches!(
                channel,
                "l2" | "l2Book" | "bbo" | "trades" | "subscriptionResponse" | "pong" | "error"
            ));
        }
    }
    Ok(())
}

#[test]
fn websocket_frames_survive_damage() {
    let mut cases = Cases::new("decode_ws_frame");
    let snapshot = format!(r#"{{"channel":"l2","data":{{"s":{BOOK_DATA}}}}}"#);
    let book = format!(r#"{{"channel":"l2Book","data":{BOOK_DATA}}}"#);
    let compressed = recorded_compressed_diff();
    let trade = serde_json::json!({
        "channel": "trades",
        "data": [{
            "coin": "SYNTH", "time": 17, "side": "B", "px": "2", "sz": "1", "tid": 73,
            "hash": format!("0x{}", "00".repeat(32)),
            "users": [format!("0x{}", "11".repeat(20)), format!("0x{}", "22".repeat(20))]
        }]
    })
    .to_string();
    for (name, payload) in [
        ("snapshot", snapshot.as_bytes()),
        ("book", book.as_bytes()),
        ("plain diff", DIFF.as_bytes()),
        ("compressed diff", &compressed),
        ("one-sided BBO", BBO.as_bytes()),
        ("trade", trade.as_bytes()),
        ("ack", br#"{"channel":"subscriptionResponse","data":{}}"#),
        ("pong", br#"{"channel":"pong"}"#),
        ("error", br#"{"channel":"error","data":"bad request"}"#),
        ("unknown", br#"{"channel":"extra","data":{}}"#),
    ] {
        decode_and_check(payload).expect("valid seed");
        let check = |bytes: &[u8]| {
            let _ = decode_and_check(bytes);
        };
        cases.bytes(name, payload, &[], check);
        cases.json(name, payload, check);
    }

    // Each token occurs once, so exactly one field changes per case.
    let precision = [("0.00000001", true), ("0.000000001", false)];
    for (field, seed, token, limits) in [
        ("price", BBO, "2.25", FIXED_LIMITS.as_slice()),
        ("size", BBO, "1.75", &FIXED_LIMITS),
        ("price precision", BBO, "2.25", &precision),
        ("size precision", BBO, "1.75", &precision),
        ("order count", BBO, "13", &U32_LIMITS),
        ("removal position", DIFF, "14", &U32_LIMITS),
        ("trade id", trade.as_str(), "73", &U64_LIMITS),
        ("time", BBO, "17", &MILLIS_LIMITS),
        ("diff time", DIFF, "17", &MILLIS_LIMITS),
    ] {
        assert_eq!(seed.matches(token).count(), 1);
        for &(value, accepted) in limits {
            cases.case(format_args!("{field} {value}"), || {
                let text = seed.replace(token, value);
                assert_eq!(decode_and_check(text.as_bytes()).is_ok(), accepted);
            });
        }
    }
    let digits = "9".repeat(16 * 1024);
    for (field, token) in [("price", "2.25"), ("time", "17"), ("order count", "13")] {
        cases.case(format_args!("long {field}"), || {
            assert!(decode_ws_frame(BBO.replace(token, &digits).as_bytes()).is_err());
        });
    }
    cases.case("deep ignored BBO field", || {
        let nested = format!("{}0{}", "[".repeat(256), "]".repeat(256));
        let text = BBO.replace(r#""coin":"#, &format!(r#""extra":{nested},"coin":"#));
        let bbo = decode_ws_frame(BBO.as_bytes()).expect("valid BBO");
        assert_eq!(
            decode_ws_frame(text.as_bytes()).expect("ignored field"),
            bbo
        );
    });
    cases.finish();
}
