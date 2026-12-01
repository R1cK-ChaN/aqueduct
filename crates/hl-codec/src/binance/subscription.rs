//! Subscription requests in recorded sent frames (BN-8, BN-9).

use serde::Deserialize;
use serde::de::IgnoredAny;

/// Operation requested for a list of streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubscriptionMethod {
    /// Add the streams.
    Subscribe,
    /// Remove the streams.
    Unsubscribe,
}

/// A stream category for reference-feed selection (RFC 0011 D3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamKind {
    /// Individual book ticker (BN-10).
    BookTicker,
    /// Partial depth with the requested number of levels (BN-11, BN-20).
    PartialDepth(u8),
    /// Diff depth (BN-21).
    DiffDepth,
    /// Individual aggregate trades (BN-12).
    AggregateTrade,
    /// An unrecognised name, including all-market names, names without `@`,
    /// the empty string and names with an empty symbol or channel.
    Other,
}

/// One name in a subscription request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    /// The lowercase text before the first `@`, or the whole lowercase name
    /// when there is no `@`. The symbol can be empty.
    pub symbol: String,
    /// The requested category.
    pub kind: StreamKind,
}

/// A recorded subscription change (BN-8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionRequest {
    /// Whether to subscribe or unsubscribe.
    pub method: SubscriptionMethod,
    /// Streams in the order of the request's `params`.
    pub streams: Vec<Stream>,
}

#[derive(Deserialize)]
struct WireRequest {
    method: String,
    params: Vec<String>,
    #[serde(rename = "id")]
    _id: IgnoredAny,
}

/// Reads a `SUBSCRIBE` or `UNSUBSCRIBE` JSON object with an opaque `id` and
/// a `params` array of strings (BN-8), returning `None` for other sent text.
/// Each string yields one [`Stream`] in order, with [`StreamKind::Other`] for
/// unrecognised names.
pub fn parse_subscription_request(text: &str) -> Option<SubscriptionRequest> {
    // Serde can also decode a struct from a positional array.
    if !text.trim_start().starts_with('{') {
        return None;
    }
    let request: WireRequest = serde_json::from_str(text).ok()?;
    let method = match request.method.as_str() {
        "SUBSCRIBE" => SubscriptionMethod::Subscribe,
        "UNSUBSCRIBE" => SubscriptionMethod::Unsubscribe,
        _ => return None,
    };
    let streams = request
        .params
        .iter()
        .map(|name| parse_stream(name))
        .collect();
    Some(SubscriptionRequest { method, streams })
}

fn parse_stream(name: &str) -> Stream {
    let mut parts = name.splitn(3, '@');
    let symbol = parts.next().unwrap_or_default();
    let channel = parts.next().unwrap_or_default();
    let kind = match (channel, parts.next()) {
        _ if symbol.is_empty() || symbol.starts_with('!') => StreamKind::Other,
        ("bookTicker", None) => StreamKind::BookTicker,
        ("aggTrade", None) => StreamKind::AggregateTrade,
        (depth, None | Some("100ms" | "250ms" | "500ms")) => match depth {
            "depth" => StreamKind::DiffDepth,
            "depth5" => StreamKind::PartialDepth(5),
            "depth10" => StreamKind::PartialDepth(10),
            "depth20" => StreamKind::PartialDepth(20),
            _ => StreamKind::Other,
        },
        _ => StreamKind::Other,
    };
    Stream {
        symbol: symbol.to_lowercase(),
        kind,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscription_changes_keep_order_symbols_and_kinds() {
        // BN-8 through BN-12 and BN-20 through BN-21 supply the request and stream forms.
        let cases = [
            ("AlPhA@bookTicker", "alpha", StreamKind::BookTicker),
            ("BeTa@depth5", "beta", StreamKind::PartialDepth(5)),
            ("GAMMA@depth10@500ms", "gamma", StreamKind::PartialDepth(10)),
            ("delta@depth20@250ms", "delta", StreamKind::PartialDepth(20)),
            ("BeTa@depth5@100ms", "beta", StreamKind::PartialDepth(5)),
            ("BeTa@depth", "beta", StreamKind::DiffDepth),
            ("!AllBooks", "!allbooks", StreamKind::Other),
            ("bare", "bare", StreamKind::Other),
            ("@bookTicker", "", StreamKind::Other),
            ("test@", "test", StreamKind::Other),
            ("", "", StreamKind::Other),
            ("@", "", StreamKind::Other),
            ("BeTa@depth@100ms", "beta", StreamKind::DiffDepth),
            ("AlPhA@aggTrade", "alpha", StreamKind::AggregateTrade),
            ("!ticker@arr", "!ticker", StreamKind::Other),
            ("!all@bookTicker", "!all", StreamKind::Other),
            ("GAMMA@futureStream", "gamma", StreamKind::Other),
            ("GAMMA@depth7", "gamma", StreamKind::Other),
            ("BeTa@depth@42ms", "beta", StreamKind::Other),
            ("BeTa@depth5@100ms@500ms", "beta", StreamKind::Other),
            ("AlPhA@BookTicker", "alpha", StreamKind::Other),
            ("AlPhA@bookTicker", "alpha", StreamKind::BookTicker),
        ];
        let names = cases.map(|(name, _, _)| name);
        let expected = cases.map(|(_, symbol, kind)| Stream {
            symbol: symbol.to_owned(),
            kind,
        });
        for (wire, method) in [
            ("SUBSCRIBE", SubscriptionMethod::Subscribe),
            ("UNSUBSCRIBE", SubscriptionMethod::Unsubscribe),
        ] {
            let text = serde_json::json!({"id": 31, "params": names, "method": wire}).to_string();
            let request = parse_subscription_request(&text).expect("valid subscription");
            assert_eq!(request.method, method);
            assert_eq!(request.streams, expected);
        }
    }

    #[test]
    fn malformed_requests_return_no_streams() {
        // BN-8 and BN-9. A non-string entry invalidates the whole request.
        for text in [
            "",
            r#"["SUBSCRIBE",["test@depth"],1]"#,
            r#"{"method":"LIST","params":["test@depth"],"id":1}"#,
            r#"{"method":"subscribe","params":[],"id":1}"#,
            r#"{"params":[],"id":1}"#,
            r#"{"method":"SUBSCRIBE","id":1}"#,
            r#"{"method":"SUBSCRIBE","params":[]}"#,
            r#"{"method":"SUBSCRIBE","params":"test@depth","id":1}"#,
            r#"{"method":"SUBSCRIBE","params":["test@depth",6],"id":1}"#,
        ] {
            assert_eq!(parse_subscription_request(text), None, "{text}");
        }
    }

    #[test]
    fn empty_params_and_opaque_id_are_preserved_as_a_request() {
        // BN-8 leaves the id type and minimum params length open.
        let text = r#"{"method":"SUBSCRIBE","params":[],"id":"tag","extra":{"unused":true}}"#;
        let request = parse_subscription_request(text).expect("valid empty list");
        assert_eq!(request.method, SubscriptionMethod::Subscribe);
        assert!(request.streams.is_empty());
    }
}
