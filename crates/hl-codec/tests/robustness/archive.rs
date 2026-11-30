use hl_codec::hyperliquid::{DecodeError, decode_fill_block};
use hl_types::ParseFixedError;
use serde_json::Value;

const FILL_LINES: &str = include_str!("../fixtures/archive_fills_20260601.jsonl");

fn populated_block() -> Value {
    let line = FILL_LINES.lines().nth(1).expect("fixture has a filled block");
    serde_json::from_str(line).expect("fixture is JSON")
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
