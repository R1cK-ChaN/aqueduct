use hl_codec::hyperliquid::{DecodeError, MarketKind, decode_archive_l2_line, decode_fill_block};
use hl_types::{ParseFixedError, Timestamp};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Value, json};

use super::{Cases, FIXED_LIMITS, MILLIS_LIMITS, U32_LIMITS, U64_LIMITS, text_boundary};

const L2_LINES: &str = include_str!("../fixtures/archive_l2_jup_20260601.jsonl");
const FILL_LINES: &str = include_str!("../fixtures/archive_fills_20260601.jsonl");

fn populated_block() -> Value {
    let line = FILL_LINES
        .lines()
        .nth(1)
        .expect("fixture has a filled block");
    serde_json::from_str(line).expect("fixture is JSON")
}

// Check the fields that establish row counts and identity independently of the codec.
fn book_accepts(input: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Line {
        raw: Raw,
    }
    #[derive(Deserialize)]
    struct Raw {
        data: Book,
    }
    #[derive(Deserialize)]
    struct Book {
        coin: String,
        time: u64,
        levels: [Vec<IgnoredAny>; 2],
    }
    let Ok(line) = decode_archive_l2_line(input) else {
        return false;
    };
    let source: Line = serde_json::from_slice(input).expect("decoded archive book");
    let source = source.raw.data;
    assert_eq!(line.book.coin, source.coin);
    assert_eq!(
        i128::from(line.book.time.as_nanos()),
        i128::from(source.time) * 1_000_000
    );
    assert_eq!(line.book.bids.len(), source.levels[0].len());
    assert_eq!(line.book.asks.len(), source.levels[1].len());
    true
}

fn block_accepts(input: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct Block {
        events: Vec<(IgnoredAny, Fill)>,
    }
    #[derive(Deserialize)]
    struct Fill {
        coin: String,
        time: u64,
        oid: u64,
        tid: u64,
    }
    let Ok(block) = decode_fill_block(input) else {
        return false;
    };
    let source: Block = serde_json::from_slice(input).expect("decoded archive block");
    let mut fills = block.fills.iter();
    let (mut spots, mut outcomes) = (0, 0);
    for (_, row) in source.events {
        match MarketKind::of(&row.coin) {
            MarketKind::Perp => {
                let fill = fills.next().expect("each perpetual row has a fill");
                assert_eq!(fill.coin, row.coin);
                assert_eq!(
                    i128::from(fill.time.as_nanos()),
                    i128::from(row.time) * 1_000_000
                );
                assert_eq!((fill.oid.0, fill.tid.0), (row.oid, row.tid));
            }
            MarketKind::Spot => spots += 1,
            MarketKind::Outcome => outcomes += 1,
        }
    }
    assert!(fills.next().is_none());
    assert_eq!((block.spot_rows, block.outcome_rows), (spots, outcomes));
    true
}

fn damage_lines(cases: &mut Cases, lines: &str, accepts: fn(&[u8]) -> bool) {
    for (index, line) in lines.lines().enumerate() {
        assert!(
            accepts(line.as_bytes()),
            "invalid fixture line {}",
            index + 1
        );
        cases.bytes(
            &format!("line {}", index + 1),
            line.as_bytes(),
            &[],
            |bytes| {
                accepts(bytes);
            },
        );
    }
}

// Splice a JSON token so even one more than u64::MAX reaches the parser exactly.
fn field_cases(
    cases: &mut Cases,
    seed: &Value,
    path: &str,
    limits: &[(&str, bool)],
    accepts: fn(&[u8]) -> bool,
) {
    let mut template = seed.clone();
    let field = template.pointer_mut(path).expect("fixture field exists");
    let quoted = field.is_string();
    *field = Value::from("FIELD_VALUE");
    let template = template.to_string();
    let (prefix, suffix) = template
        .split_once(r#""FIELD_VALUE""#)
        .expect("field marker");
    for &(value, valid) in limits {
        let token = if quoted {
            Value::from(value).to_string()
        } else {
            value.to_owned()
        };
        let input = format!("{prefix}{token}{suffix}");
        cases.case(format_args!("{path} = {value:.48}"), || {
            assert_eq!(accepts(input.as_bytes()), valid);
        });
    }
}

fn node_time_limits(
    cases: &mut Cases,
    seed: &Value,
    path: &str,
    read: impl Fn(&[u8]) -> Option<Timestamp>,
) {
    for (text, nanos) in [
        ("1677-09-21T00:12:43.145224191Z", None),
        ("1677-09-21T00:12:43.145224192Z", Some(i64::MIN)),
        ("2262-04-11T23:47:16.854775807Z", Some(i64::MAX)),
        ("2262-04-11T23:47:16.854775808Z", None),
    ] {
        let mut input = seed.clone();
        *input.pointer_mut(path).expect("fixture timestamp") = Value::from(text);
        cases.case(format_args!("{path} = {text}"), || {
            if let Some(time) = read(input.to_string().as_bytes()) {
                assert_eq!(Some(time.as_nanos()), nanos);
            }
        });
    }
}

#[test]
fn archive_books() {
    let mut cases = Cases::new("decode_archive_l2_line");
    damage_lines(&mut cases, L2_LINES, book_accepts);
    let line = L2_LINES.lines().next().expect("book fixture line");
    cases.json("book", line.as_bytes(), |bytes| {
        book_accepts(bytes);
    });
    let book: Value = serde_json::from_str(line).expect("fixture is JSON");
    let mut check = |path: &str, limits: &[(&str, bool)]| {
        field_cases(&mut cases, &book, path, limits, book_accepts);
    };
    for field in ["px", "sz"] {
        check(&format!("/raw/data/levels/0/0/{field}"), &FIXED_LIMITS);
    }
    check("/raw/data/levels/0/0/n", &U32_LIMITS);
    check("/raw/data/time", &MILLIS_LIMITS);
    check("/ver_num", &U32_LIMITS.map(|(n, _)| (n, false)));
    let digits = "9".repeat(16 * 1024);
    check("/raw/data/coin", &[(&digits, true)]);
    check("/raw/data/levels/0/0/px", &[(&digits, false)]);
    check("/raw/data/levels/0/0/n", &[(&digits, false)]);
    node_time_limits(&mut cases, &book, "/time", |bytes| {
        decode_archive_l2_line(bytes)
            .ok()
            .map(|line| line.node_time)
    });
    cases.finish();
}

#[test]
fn archive_fill_blocks() {
    let mut cases = Cases::new("decode_fill_block");
    damage_lines(&mut cases, FILL_LINES, block_accepts);
    let mut block = populated_block();
    let event = &mut block["events"][0];
    event[1]["liquidation"] =
        json!({"liquidatedUser": event[0], "method": "market", "markPx": "1"});
    for field in ["builderFee", "deployerFee", "priorityGas"] {
        event[1][field] = Value::from("0");
    }
    event[1]["cloid"] = Value::from(format!("0x{:032x}", 1));
    assert!(block_accepts(block.to_string().as_bytes()));
    cases.json("fill", block.to_string().as_bytes(), |bytes| {
        block_accepts(bytes);
    });

    let mut check = |path: &str, limits: &[(&str, bool)]| {
        field_cases(&mut cases, &block, path, limits, block_accepts);
    };
    for field in [
        "px",
        "sz",
        "startPosition",
        "closedPnl",
        "fee",
        "builderFee",
        "deployerFee",
        "priorityGas",
        "liquidation/markPx",
    ] {
        check(&format!("/events/0/1/{field}"), &FIXED_LIMITS);
    }
    check(
        "/events/0/1/startPosition",
        &[
            ("-92233720368.547758084", true),
            ("-92233720368.547758085", false),
            ("92233720368.547758074", true),
            ("92233720368.547758075", false),
        ],
    );
    for path in [
        "/block_number",
        "/events/0/1/oid",
        "/events/0/1/tid",
        "/events/0/1/twapId",
    ] {
        check(path, &U64_LIMITS);
    }
    check("/events/0/1/time", &MILLIS_LIMITS);
    let digits = "9".repeat(16 * 1024);
    check("/events/0/1/coin", &[(&digits, true)]);
    check("/events/0/1/startPosition", &[(&digits, false)]);
    check("/block_number", &[(&digits, false)]);
    check(
        "/events/0/1/cloid",
        &[
            ("-1", false),
            ("0x00000000000000000000000000000000", true),
            ("0xffffffffffffffffffffffffffffffff", true),
            ("0x100000000000000000000000000000000", false),
        ],
    );
    node_time_limits(&mut cases, &block, "/local_time", |bytes| {
        decode_fill_block(bytes).ok().map(|b| b.local_time)
    });
    node_time_limits(&mut cases, &block, "/block_time", |bytes| {
        decode_fill_block(bytes).ok().map(|b| b.block_time)
    });
    cases.finish();
}

#[test]
fn market_kinds() {
    let mut cases = Cases::new("MarketKind::of");
    for (coin, kind) in [
        ("UNIT", MarketKind::Perp),
        ("lab:UNIT", MarketKind::Perp),
        ("@7", MarketKind::Spot),
        ("UNIT/QUOTE", MarketKind::Spot),
        ("#8", MarketKind::Outcome),
        ("+9", MarketKind::Outcome),
    ] {
        assert_eq!(MarketKind::of(coin), kind);
        cases.bytes(coin, coin.as_bytes(), &[], |bytes| {
            text_boundary(bytes, |name| {
                let kind = MarketKind::of(name);
                let spot = name.starts_with('@') || name.contains('/');
                assert_eq!(kind == MarketKind::Spot, spot);
                assert_eq!(
                    kind == MarketKind::Outcome,
                    !spot && name.starts_with(['#', '+'])
                );
            });
        });
    }
    cases.finish();
}

#[test]
fn rounded_start_position_rejects_a_split_utf8_character() {
    let mut block = populated_block();
    block["events"][0][1]["startPosition"] = Value::from("0.1234567é");
    let result = decode_fill_block(block.to_string().as_bytes());
    assert!(matches!(
        result,
        Err(DecodeError::Number {
            field: "startPosition",
            error: ParseFixedError::InvalidCharacter,
            ..
        })
    ));
}
