use miniz_oxide::{deflate::compress_to_vec, inflate::decompress_to_vec_with_limit};

use super::*;
use crate::rawlog::RecordReader;

// The decoder at 7aa8a30, sharing the unchanged wire types and conversions.
fn previous(payload: &[u8]) -> Result<(WsFrame, u64), WsDecodeError> {
    #[derive(Deserialize)]
    struct Channel {
        channel: String,
    }
    let text =
        core::str::from_utf8(payload).map_err(|error| DecodeError::Json(error.to_string()))?;
    let envelope: Envelope<'_> = json(text).map_err(|error| WsDecodeError {
        channel: identifiers::<Channel>(text).map(|frame| frame.channel),
        ..error.into()
    })?;
    let mut rounded = 0;
    let frame = match (envelope.channel.as_ref(), envelope.data) {
        ("l2", Some(data)) => previous_l2(data.get(), &mut rounded),
        _ => decode_channel(&envelope, &mut rounded),
    }
    .map_err(|failure| WsDecodeError {
        channel: Some(envelope.channel.into_owned()),
        ..failure
    })?;
    Ok((frame, rounded))
}

fn previous_l2(data: &str, rounded: &mut u64) -> Result<WsFrame, WsDecodeError> {
    let scope_error = |error| WsDecodeError::with_coin(error, plain_l2_coin(data));
    let wire: WireL2<WireBook, WireDiff> = json(data).map_err(scope_error)?;
    match (wire.s, wire.u, wire.c) {
        (Some(snapshot), None, None) => book(&snapshot, rounded).map(WsFrame::Book),
        (None, Some(diff), None) => book_diff(diff, rounded).map(WsFrame::BookDiff),
        (None, None, Some(packed)) => {
            let bytes = BASE64
                .decode(packed.as_bytes())
                .map_err(|_| DecodeError::Compressed("base64"))?;
            let bytes = decompress_to_vec_with_limit(&bytes, MAX_INFLATED_LEN)
                .map_err(|_| DecodeError::Compressed("inflate"))?;
            let text = String::from_utf8(bytes).map_err(|_| DecodeError::Compressed("utf-8"))?;
            return json(&text)
                .and_then(|diff| book_diff(diff, rounded))
                .map(WsFrame::BookDiff)
                .map_err(|error| WsDecodeError::with_coin(error, diff_coin(&text)));
        }
        _ => Err(DecodeError::Json(
            "l2 data must have exactly one of s, u, c".to_owned(),
        )),
    }
    .map_err(scope_error)
}

fn compare(payload: &[u8]) {
    assert_eq!(
        decode_ws_frame_with_context(payload),
        previous(payload),
        "{}",
        String::from_utf8_lossy(payload)
    );
}

fn packed_frame(bytes: &[u8]) -> String {
    let encoded = BASE64.encode(bytes);
    format!(r#"{{"channel":"l2","data":{{"c":"{encoded}"}}}}"#)
}

fn compressed(text: &[u8]) -> String {
    packed_frame(&compress_to_vec(text, 1))
}

#[test]
fn every_recorded_frame_matches() {
    let recording = include_bytes!("../../../../tests/fixtures/hl_ws_pons_20261124.hlrec");
    for record in RecordReader::new(recording.as_slice()) {
        compare(&record.unwrap().payload);
    }
}

fn damage(input: &[u8], masks: &[u8], check: impl Fn(&[u8])) -> usize {
    let mut changed = input.to_vec();
    for (index, &original) in input.iter().enumerate() {
        check(&input[..index]);
        for &mask in masks {
            changed[index] = original ^ mask;
            check(&changed);
        }
        changed[index] = original;
    }
    input.len() * (masks.len() + 1)
}

#[test]
fn generated_frames_match_at_every_layer() {
    let mut count = 0;
    let bits = [1, 2, 4, 8, 16, 32, 64, 128];
    let all = (1..=255).collect::<Vec<_>>();
    for sample in [
        SNAPSHOT,
        PLAIN_DIFF,
        PACKED_DIFF,
        BBO,
        TRADES,
        r#"{"channel":"l2Book","data":{"coin":"X","time":0,"levels":[[],[]]}}"#,
        r#"{"channel":"subscriptionResponse","data":{}}"#,
        r#"{"channel":"pong"}"#,
        r#"{"channel":"error","data":"message"}"#,
        r#"{"channel":"other","data":null}"#,
    ] {
        previous(sample.as_bytes()).unwrap();
        compare(sample.as_bytes());
        let masks: &[u8] = match sample {
            PLAIN_DIFF | PACKED_DIFF | BBO => &all,
            _ => &bits,
        };
        count += damage(sample.as_bytes(), masks, compare);
    }

    let frame: serde_json::Value = serde_json::from_str(PACKED_DIFF).unwrap();
    let packed = BASE64
        .decode(frame["data"]["c"].as_str().unwrap().as_bytes())
        .unwrap();
    count += damage(&packed, &all, |bytes| {
        compare(packed_frame(bytes).as_bytes())
    });
    let inner = decompress_to_vec_with_limit(&packed, MAX_INFLATED_LEN).unwrap();
    count += damage(&inner, &bits, |bytes| compare(compressed(bytes).as_bytes()));
    assert!(count >= 100_000);

    for suffix in [b"\0".as_slice(), b"\xff\xff", &packed] {
        compare(packed_frame(&[packed.as_slice(), suffix].concat()).as_bytes());
    }
}

#[test]
fn compact_diffs_preserve_rounding_and_json_errors() {
    for price in [
        "9999999999.99999999",
        "0001.000000000",
        "0.9999999999999999",
        "-1.0000000000000001",
        "0.000000001",
        "92233720368.54775808",
        r#"1.\u0032"#,
        "1.",
        ".1",
        "+1.0",
        "1.+2",
        "1.2.3",
    ] {
        let diff =
            format!(r#"{{"c":"X","t":1,"l":[[{{"p":"{price}","s":"2.3"}}],[]],"r":[[],[]]}}"#);
        compare(compressed(diff.as_bytes()).as_bytes());
    }
    for text in [
        r#"{"c":"X","t":01,"l":[[],[]],"r":[[],[]]}"#,
        r#"{"c":"X","t":1,"l":[[],[]],"r":[[],[+1]]}"#,
        r#"{"c":"X","t":1,"l":[[],[]],"r":[[],[]],"c":"Y"}"#,
        r#"{"c":"X","t":1,"l":[[{"p":"1.0","s":"2.0"},],[]],"r":[[],[]]}"#,
    ] {
        compare(compressed(text.as_bytes()).as_bytes());
    }
    for text in [
        PACKED_DIFF.replace(r#""c":"#, r#""c":"x","c":"#),
        PACKED_DIFF.replace(r#""c":"#, r#""u":{},"c":"#),
        PACKED_DIFF.replace("TY0", r#"\u0054Y0"#),
        BBO.replace(r#""data":"#, r#""data":{},"data":"#),
        format!(
            r#"{},"channel":"trades"}}"#,
            TRADES.strip_suffix('}').unwrap()
        ),
    ] {
        compare(text.as_bytes());
    }
}

#[test]
fn consecutive_frames_are_independent() {
    let mut large = br#"{"c":"X","t":1}"#.to_vec();
    large.resize(4097, b' ');
    let frames = [
        PACKED_DIFF.to_owned(),
        compressed(&large),
        compressed(br#"{"c":"X","t":1,"l":[[{"p":"0.9999999999999999","s":"1"}],[]]}"#),
        packed_frame(&[]),
        packed_frame(&[3, 2, 0]), // A backreference before any output.
        packed_frame(&[0xff]),
        compressed(b""),
        compressed(b"\xff"),
        compressed(br#"{"c":"X","t":false}"#),
        r#"{"channel":"l2","data":{"c":"!"}}"#.to_owned(),
    ];
    for first in &frames {
        for second in &frames {
            compare(first.as_bytes());
            compare(second.as_bytes());
        }
    }
}

#[test]
fn inflated_size_limit_matches() {
    for len in [MAX_INFLATED_LEN - 1, MAX_INFLATED_LEN, MAX_INFLATED_LEN + 1] {
        let mut text = br#"{"c":"X","t":1}"#.to_vec();
        text.resize(len, b' ');
        let frame = compressed(&text);
        let expected = previous(frame.as_bytes());
        assert_eq!(expected.is_ok(), len <= MAX_INFLATED_LEN);
        assert_eq!(decode_ws_frame_with_context(frame.as_bytes()), expected);
        compare(PACKED_DIFF.as_bytes());
    }
}
