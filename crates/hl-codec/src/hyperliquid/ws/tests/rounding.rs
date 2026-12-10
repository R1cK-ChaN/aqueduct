use data_encoding::BASE64;
use miniz_oxide::deflate::compress_to_vec;

use super::{DecodeError, WsFrame, decode_ws_frame_counted, level};

// The two BBO frames and the inflated L2 diff are from the 2026-12-06 sample.
// The coin name in each recorded payload was replaced by COIN.
const FIRST_BBO: &str = r#"{"channel":"bbo","data":{"coin":"COIN","time":1796577321916,"bbo":[{"px":"62.098","sz":"0.19","n":1},{"px":"62.1","sz":"590009.3199999999","n":2}]}}"#;
const SECOND_BBO: &str = r#"{"channel":"bbo","data":{"coin":"COIN","time":1796577344706,"bbo":[{"px":"62.099","sz":"14.68","n":1},{"px":"62.1","sz":"576899.8100000001","n":12}]}}"#;
const L2_DIFF: &str = r#"{"c":"COIN","t":1796577321916,"l":[[{"p":"62.098","s":"0.19"},{"p":"62.097","s":"0.19"},{"p":"62.096","s":"0.19"},{"p":"62.095","s":"0.36"},{"p":"62.094","s":"70.16"},{"p":"62.093","s":"24.54"},{"p":"62.092","s":"0.48"},{"p":"62.091","s":"9.87"},{"p":"62.09","s":"0.19"},{"p":"62.089","s":"95.03"},{"p":"62.088","s":"139.19"},{"p":"62.087","s":"170.79"},{"p":"62.086","s":"35.7"},{"p":"62.085","s":"20.87"},{"p":"62.084","s":"31.14"},{"p":"62.083","s":"30.89"},{"p":"62.082","s":"182.77"},{"p":"62.081","s":"0.2"},{"p":"62.08","s":"1.15"},{"p":"62.079","s":"78.62"}],[{"p":"62.1","s":"590009.3199999999"},{"p":"62.101","s":"47.24"},{"p":"62.107","s":"47.24"},{"p":"62.111","s":"32.21"},{"p":"62.113","s":"47.23"},{"p":"62.117","s":"32.2"},{"p":"62.118","s":"159.19"},{"p":"62.119","s":"206.42"},{"p":"62.12","s":"32.2"},{"p":"62.122","s":"287.96"},{"p":"62.123","s":"334.48"},{"p":"62.124","s":"559.82"},{"p":"62.125","s":"717.88"},{"p":"62.126","s":"557.98"},{"p":"62.127","s":"2290.28"},{"p":"62.128","s":"668.84"},{"p":"62.129","s":"683.15"},{"p":"62.13","s":"783.69"},{"p":"62.131","s":"4203.85"},{"p":"62.132","s":"111.61"}]],"r":[[19,18,17,16,15,14,13,12,11,10,9,8,7,6,5,4,3,2,1,0],[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19]]}"#;

#[test]
fn recorded_bbos_round_one_ask_size_each() {
    for (text, expected) in [
        (FIRST_BBO, level("62.1", "590009.32", 2)),
        (SECOND_BBO, level("62.1", "576899.81", 12)),
    ] {
        let (frame, rounded) = decode_ws_frame_counted(text.as_bytes()).unwrap();
        let WsFrame::Bbo(bbo) = frame else {
            panic!("expected a BBO update");
        };
        assert_eq!(bbo.ask, Some(expected));
        assert_eq!(rounded, 1);
    }
}

#[test]
fn recorded_l2_diff_rounds_one_ask_size_in_either_encoding() {
    let plain = format!(r#"{{"channel":"l2","data":{{"u":{L2_DIFF}}}}}"#);
    let packed = BASE64.encode(&compress_to_vec(L2_DIFF.as_bytes(), 6));
    let compressed = format!(r#"{{"channel":"l2","data":{{"c":"{packed}"}}}}"#);

    let decoded = decode_ws_frame_counted(plain.as_bytes()).unwrap();
    assert_eq!(
        decode_ws_frame_counted(compressed.as_bytes()).unwrap(),
        decoded
    );
    let (WsFrame::BookDiff(update), rounded) = decoded else {
        panic!("expected an L2 diff");
    };
    assert_eq!(update.diff.set_asks[0], level("62.1", "590009.32", 0));
    assert_eq!(rounded, 1);
}

fn bbo(px: &str, sz: &str) -> String {
    format!(
        r#"{{"channel":"bbo","data":{{"coin":"COIN","time":1,"bbo":[null,{{"px":"{px}","sz":"{sz}","n":1}}]}}}}"#
    )
}

#[test]
fn rounds_both_fields_and_counts_each_changed_value() {
    for (input, expected, count) in [
        ("0.9999999999999999", "1", 2),
        ("-0.9999999999999999", "-1", 2),
        ("-1.0000000000000001", "-1", 2),
        // A midpoint at this magnitude is within the relative bound.
        ("10000000.000000005", "10000000.00000001", 2),
        ("-10000000.000000005", "-10000000.00000001", 2),
        ("92233720368.547758074", "92233720368.54775807", 2),
        ("-92233720368.547758084", "-92233720368.54775808", 2),
        ("1.2345678900000", "1.23456789", 0),
        ("-0.0000000000000", "0", 0),
    ] {
        let (frame, rounded) = decode_ws_frame_counted(bbo(input, input).as_bytes()).unwrap();
        let WsFrame::Bbo(update) = frame else {
            panic!("expected a BBO update");
        };
        assert_eq!(update.ask, Some(level(expected, expected, 1)), "{input}");
        assert_eq!(rounded, count, "{input}");
    }
}

#[test]
fn relative_error_bound_includes_both_endpoints() {
    // Exact decimal expansions of 1 + 2^-50 and 1 - 2^-50.
    let upper = "1.00000000000000088817841970012523233890533447265625";
    let lower = "0.99999999999999911182158029987476766109466552734375";
    let (frame, rounded) = decode_ws_frame_counted(bbo(upper, lower).as_bytes()).unwrap();
    let WsFrame::Bbo(update) = frame else {
        panic!("expected a BBO update");
    };
    assert_eq!(update.ask, Some(level("1", "1", 1)));
    assert_eq!(rounded, 2);

    // Even one nonzero digit beyond the upper endpoint changes the decision.
    let outside = format!("{upper}{}1", "0".repeat(100));
    for input in [
        outside.as_str(),
        "0.999999999999999111821580299874767661094665527343749",
    ] {
        assert!(matches!(
            decode_ws_frame_counted(bbo(input, "1").as_bytes()),
            Err(DecodeError::Number { field: "px", .. })
        ));
    }
}

#[test]
fn rejects_off_grid_malformed_and_overflowing_prices_and_sizes() {
    for input in [
        "590009.320000001",
        "0.123456789",
        "0.000000001",
        "1.0000000000000001x",
        "92233720368.547758075",
        "-92233720368.547758085",
    ] {
        for (text, field) in [(bbo(input, "1"), "px"), (bbo("1", input), "sz")] {
            let error = decode_ws_frame_counted(text.as_bytes()).unwrap_err();
            assert!(
                matches!(error, DecodeError::Number { field: actual, .. } if actual == field),
                "{field} = {input} gave {error:?}",
            );
        }
    }
}
