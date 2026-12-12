//! WebSocket frames from the Hyperliquid market-data feed.

use std::borrow::Cow;
use std::cell::RefCell;

use data_encoding::BASE64;
use hl_types::{DECIMALS, L2Diff, Level, ParseFixedError, Px, Qty, Side, Timestamp, TradeId};
use serde::Deserialize;
use serde_json::value::RawValue;
use zlib_rs::{Inflate, InflateFlush, Status};

use super::{Address, DecodeError, hex_bytes};

/// Largest size a compressed payload may inflate to. The 104 compressed `l2`
/// diffs in the PONS excerpt inflated to 144–1,095 bytes (HL-69).
/// The cap only bounds memory on corrupt input.
const MAX_INFLATED_LEN: usize = 16 * 1024 * 1024;

/// A full book: the first message of the `l2` channel after subscribing, or
/// any message of the `l2Book` channel (HL-66, HL-76).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsBook {
    /// The venue's coin name.
    pub coin: String,
    /// Block time of the book (HL-95).
    pub time: Timestamp,
    /// Bid levels, highest price first (HL-77).
    pub bids: Vec<Level>,
    /// Ask levels, lowest price first (HL-77).
    pub asks: Vec<Level>,
}

/// A change to the book on the `l2` channel (HL-66).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsBookDiff {
    /// The venue's coin name.
    pub coin: String,
    /// Block time of the change (HL-95).
    pub time: Timestamp,
    /// What changed. Levels set by a diff have an order count of 0, because
    /// the venue does not send one (HL-74).
    pub diff: L2Diff,
}

/// A best-bid-offer update on the `bbo` channel (HL-78).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsBbo {
    /// The venue's coin name.
    pub coin: String,
    /// Block time of the update (HL-95).
    pub time: Timestamp,
    /// Best bid, or `None` when there are no bids (HL-78).
    pub bid: Option<Level>,
    /// Best ask, or `None` when there are no asks (HL-78).
    pub ask: Option<Level>,
}

/// One trade on the `trades` channel (HL-90).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsTrade {
    /// The venue's coin name.
    pub coin: String,
    /// Block time of the trade (HL-95).
    pub time: Timestamp,
    /// Trade id. Not unique on its own across the whole venue (HL-86).
    pub tid: TradeId,
    /// Execution price.
    pub px: Px,
    /// Executed size.
    pub qty: Qty,
    /// Side of the order that crossed the spread (HL-83).
    pub aggressor: Side,
    /// Hash of the transaction that caused the trade. All zero for trades
    /// the venue generates itself (HL-88, HL-89 unverified).
    pub hash: [u8; 32],
    /// Account that bought (HL-84).
    pub buyer: Address,
    /// Account that sold (HL-84).
    pub seller: Address,
}

/// One decoded WebSocket text frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsFrame {
    /// A full book.
    Book(WsBook),
    /// A change to the book.
    BookDiff(WsBookDiff),
    /// A best-bid-offer update.
    Bbo(WsBbo),
    /// Trades, oldest first. The first message after subscribing replays
    /// recent trades, so a consumer must expect trades it has seen before (HL-80, HL-81).
    Trades(Vec<WsTrade>),
    /// The venue acknowledged a subscription (HL-45).
    SubscriptionResponse,
    /// The venue answered a ping (HL-43).
    Pong,
    /// The venue reported an error, for example a refused subscription (HL-46).
    Error(String),
    /// A frame on a channel this codec does not decode yet.
    Other {
        /// The frame's channel name.
        channel: String,
    },
}

/// A frame decoding error and the identifiers available at the failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsDecodeError {
    /// Channel from the frame envelope, when it could be decoded.
    pub channel: Option<String>,
    /// Coin from the failed book, diff, quote or trade, when identifiable.
    pub coin: Option<String>,
    /// Original decoding failure.
    pub error: DecodeError,
}

impl WsDecodeError {
    fn with_coin(error: DecodeError, coin: Option<String>) -> Self {
        Self {
            channel: None,
            coin,
            error,
        }
    }
}

impl From<DecodeError> for WsDecodeError {
    fn from(error: DecodeError) -> Self {
        Self::with_coin(error, None)
    }
}

impl std::fmt::Display for WsDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for WsDecodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(borrow)]
    channel: Cow<'a, str>,
    #[serde(borrow, default)]
    data: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct WireLevel<'a> {
    #[serde(borrow)]
    px: Cow<'a, str>,
    #[serde(borrow)]
    sz: Cow<'a, str>,
    n: u32,
}

#[derive(Deserialize)]
pub(super) struct WireBook<'a> {
    #[serde(borrow)]
    coin: Cow<'a, str>,
    time: u64,
    #[serde(borrow)]
    levels: (Vec<WireLevel<'a>>, Vec<WireLevel<'a>>),
}

#[derive(Deserialize)]
struct WireDiffLevel<'a> {
    #[serde(borrow)]
    p: Cow<'a, str>,
    #[serde(borrow)]
    s: Cow<'a, str>,
}

#[derive(Deserialize)]
struct WireDiff<'a> {
    #[serde(borrow)]
    c: Cow<'a, str>,
    t: u64,
    /// Levels to set: bids, then asks (HL-70).
    #[serde(borrow, default)]
    l: (Vec<WireDiffLevel<'a>>, Vec<WireDiffLevel<'a>>),
    /// Positions to remove: bids, then asks (HL-70).
    #[serde(default)]
    r: (Vec<u32>, Vec<u32>),
}

/// The `l2` channel wraps its payload under one of three keys (HL-67).
#[derive(Deserialize)]
struct WireL2<'a, S, U> {
    /// Snapshot (HL-67).
    s: Option<S>,
    /// Diff, as plain JSON (HL-67).
    u: Option<U>,
    /// Diff, as base64 of a raw DEFLATE stream holding the same JSON (HL-67, HL-68).
    #[serde(borrow, default)]
    c: Option<Cow<'a, str>>,
}

#[derive(Deserialize)]
struct WireBbo<'a> {
    #[serde(borrow)]
    coin: Cow<'a, str>,
    time: u64,
    #[serde(borrow)]
    bbo: (Option<WireLevel<'a>>, Option<WireLevel<'a>>),
}

#[derive(Deserialize)]
struct WireTrade<'a> {
    #[serde(borrow)]
    coin: Cow<'a, str>,
    #[serde(borrow)]
    side: Cow<'a, str>,
    #[serde(borrow)]
    px: Cow<'a, str>,
    #[serde(borrow)]
    sz: Cow<'a, str>,
    time: u64,
    #[serde(borrow)]
    hash: Cow<'a, str>,
    tid: u64,
    /// Buyer, then seller (HL-84).
    #[serde(borrow)]
    users: (Cow<'a, str>, Cow<'a, str>),
}

pub(super) fn json<'a, T: Deserialize<'a>>(text: &'a str) -> Result<T, DecodeError> {
    serde_json::from_str(text).map_err(|error| DecodeError::Json(error.to_string()))
}

// Called only after exact parsing found a nonzero digit past the eighth place.
fn round_e8(text: &str) -> Result<i64, ParseFixedError> {
    let dot = text.find('.').ok_or(ParseFixedError::InvalidCharacter)?;
    let (prefix, tail) = text
        .split_at_checked(dot + 1 + DECIMALS as usize)
        .ok_or(ParseFixedError::InvalidCharacter)?;
    let truncated = prefix.parse::<Qty>()?.as_e8();
    let round_up = tail.as_bytes()[0] >= b'5';
    let step = if text.starts_with('-') { -1 } else { 1 };
    let rounded = truncated
        .checked_add(if round_up { step } else { 0 })
        .ok_or(ParseFixedError::OutOfRange)?;

    // In e8 units, multiply the discarded fraction by 2^50 using decimal
    // long multiplication. The carry is the integer part of that product.
    // Keep whether any fractional digit was nonzero, regardless of tail length.
    const DENOMINATOR: u64 = 1 << 50;
    let mut carry = 0;
    let mut remainder = false;
    for digit in tail.bytes().rev() {
        if !digit.is_ascii_digit() {
            return Err(ParseFixedError::InvalidCharacter);
        }
        let product = u64::from(digit - b'0') * DENOMINATOR + carry;
        carry = product / 10;
        remainder |= !product.is_multiple_of(10);
    }
    // Compare ceil(|s - r| * 2^50) to the integer magnitude of r.
    let distance = if round_up {
        DENOMINATOR - carry
    } else {
        carry + u64::from(remainder)
    };
    if distance > rounded.unsigned_abs() {
        return Err(ParseFixedError::TooManyDecimals);
    }
    Ok(rounded)
}

fn price_or_size_e8(
    field: &'static str,
    text: &str,
    rounded_values: &mut u64,
) -> Result<i64, DecodeError> {
    match text.parse::<Qty>() {
        Ok(exact) => Ok(exact.as_e8()),
        Err(ParseFixedError::TooManyDecimals) => round_e8(text).inspect(|_| *rounded_values += 1),
        Err(error) => Err(error),
    }
    .map_err(|error| DecodeError::Number {
        field,
        text: text.to_owned(),
        error,
    })
}

pub(super) fn px(
    field: &'static str,
    text: &str,
    rounded_values: &mut u64,
) -> Result<Px, DecodeError> {
    price_or_size_e8(field, text, rounded_values).map(Px::from_e8)
}

pub(super) fn qty(
    field: &'static str,
    text: &str,
    rounded_values: &mut u64,
) -> Result<Qty, DecodeError> {
    price_or_size_e8(field, text, rounded_values).map(Qty::from_e8)
}

pub(super) fn time(field: &'static str, millis: u64) -> Result<Timestamp, DecodeError> {
    // Nanoseconds since the epoch must fit in an i64.
    i64::try_from(millis)
        .ok()
        .filter(|millis| *millis <= i64::MAX / 1_000_000)
        .map(Timestamp::from_millis)
        .ok_or_else(|| DecodeError::Invalid {
            field,
            text: millis.to_string(),
        })
}

fn levels(wire: &[WireLevel<'_>], rounded_values: &mut u64) -> Result<Vec<Level>, DecodeError> {
    wire.iter()
        .map(|wire| level(wire, rounded_values))
        .collect()
}

fn level(wire: &WireLevel<'_>, rounded_values: &mut u64) -> Result<Level, DecodeError> {
    Ok(Level {
        px: px("px", &wire.px, rounded_values)?,
        qty: qty("sz", &wire.sz, rounded_values)?,
        orders: wire.n,
    })
}

fn diff_levels(
    wire: &[WireDiffLevel<'_>],
    rounded_values: &mut u64,
) -> Result<Vec<Level>, DecodeError> {
    wire.iter()
        .map(|wire| {
            Ok(Level {
                px: px("p", &wire.p, rounded_values)?,
                qty: qty("s", &wire.s, rounded_values)?,
                orders: 0,
            })
        })
        .collect()
}

pub(super) fn book(wire: &WireBook<'_>, rounded_values: &mut u64) -> Result<WsBook, DecodeError> {
    Ok(WsBook {
        coin: wire.coin.to_string(),
        time: time("time", wire.time)?,
        bids: levels(&wire.levels.0, rounded_values)?,
        asks: levels(&wire.levels.1, rounded_values)?,
    })
}

fn book_diff(wire: WireDiff<'_>, rounded_values: &mut u64) -> Result<WsBookDiff, DecodeError> {
    Ok(WsBookDiff {
        coin: wire.c.to_string(),
        time: time("t", wire.t)?,
        diff: L2Diff {
            set_bids: diff_levels(&wire.l.0, rounded_values)?,
            set_asks: diff_levels(&wire.l.1, rounded_values)?,
            remove_bids: wire.r.0,
            remove_asks: wire.r.1,
        },
    })
}

/// Unpacks a raw DEFLATE stream into the JSON text it holds (HL-68).
fn inflate(packed: &[u8]) -> Result<String, DecodeError> {
    thread_local! {
        static INFLATER: RefCell<Inflate> = RefCell::new(Inflate::new(false, 15));
    }
    INFLATER.with_borrow_mut(|state| {
        state.reset(false);
        let mut bytes = vec![0; 2048];
        loop {
            let start = state.total_in() as usize;
            let output = &mut bytes[state.total_out() as usize..];
            let status = state
                .decompress(&packed[start..], output, InflateFlush::Finish)
                .map_err(|_| DecodeError::Compressed("inflate"))?;
            let written = state.total_out() as usize;
            if status == Status::StreamEnd {
                bytes.truncate(written);
                return String::from_utf8(bytes).map_err(|_| DecodeError::Compressed("utf-8"));
            }
            if written == bytes.len() && written < MAX_INFLATED_LEN {
                bytes.resize((written * 2).min(MAX_INFLATED_LEN), 0);
                continue;
            }
            // zlib-rs can consume at most u32::MAX input bytes per call.
            let consumed = state.total_in() as usize;
            if consumed == start || consumed == packed.len() || written == MAX_INFLATED_LEN {
                return Err(DecodeError::Compressed("inflate"));
            }
        }
    })
}

// A derived Serde struct also accepts a positional array. Recover identity
// only from named fields in a complete JSON object.
fn identifiers<'a, T: Deserialize<'a>>(data: &'a str) -> Option<T> {
    if data.trim_start().starts_with('{') {
        serde_json::from_str(data).ok()
    } else {
        None
    }
}

fn named_coin(data: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Coin {
        coin: String,
    }
    identifiers::<Coin>(data).map(|fields| fields.coin)
}

fn diff_coin(data: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct DiffCoin {
        c: String,
    }
    identifiers::<DiffCoin>(data).map(|diff| diff.c)
}

fn plain_l2_coin(data: &str) -> Option<String> {
    let wire: WireL2<&RawValue, &RawValue> = identifiers(data)?;
    match (wire.s, wire.u, wire.c) {
        (Some(snapshot), None, None) => named_coin(snapshot.get()),
        (None, Some(diff), None) => diff_coin(diff.get()),
        _ => None,
    }
}

// Ten whole digits and eight fractional digits always fit in i64.
fn compact_e8(text: &str) -> Option<i64> {
    let (whole, fraction) = text.split_once('.')?;
    if !(1..=10).contains(&whole.len()) || !(1..=DECIMALS as usize).contains(&fraction.len()) {
        return None;
    }
    let mut value = 0_i64;
    for digit in whole.bytes().chain(fraction.bytes()) {
        if !digit.is_ascii_digit() {
            return None;
        }
        value = value * 10 + i64::from(digit - b'0');
    }
    Some(value * 10_i64.pow(DECIMALS - fraction.len() as u32))
}

// For compact diffs, parse exact decimals straight into the final vectors.
// Escapes, rounding and other layouts fall back to WireDiff.
fn compact_levels(text: &str) -> Option<(Vec<Level>, &str)> {
    let mut text = text.strip_prefix('[')?;
    let mut levels = Vec::new();
    if let Some(rest) = text.strip_prefix(']') {
        return Some((levels, rest));
    }
    loop {
        let (price, rest) = text.strip_prefix(r#"{"p":""#)?.split_once('"')?;
        let (size, rest) = rest.strip_prefix(r#","s":""#)?.split_once('"')?;
        levels.push(Level {
            px: Px::from_e8(compact_e8(price)?),
            qty: Qty::from_e8(compact_e8(size)?),
            orders: 0,
        });
        let rest = rest.strip_prefix('}')?;
        if let Some(rest) = rest.strip_prefix(']') {
            return Some((levels, rest));
        }
        text = rest.strip_prefix(',')?;
    }
}

fn compact_diff(text: &str) -> Option<WsBookDiff> {
    let (coin, rest) = text.strip_prefix(r#"{"c":"#)?.split_once(',')?;
    let (millis, rest) = rest.strip_prefix(r#""t":"#)?.split_once(',')?;
    let (set_bids, rest) = compact_levels(rest.strip_prefix(r#""l":["#)?)?;
    let (set_asks, rest) = compact_levels(rest.strip_prefix(',')?)?;
    let removals = rest.strip_prefix(r#"],"r":"#)?.strip_suffix('}')?;
    let (remove_bids, remove_asks) = serde_json::from_str(removals).ok()?;
    Some(WsBookDiff {
        coin: serde_json::from_str(coin).ok()?,
        time: time("t", serde_json::from_str(millis).ok()?).ok()?,
        diff: L2Diff {
            set_bids,
            set_asks,
            remove_bids,
            remove_asks,
        },
    })
}

fn compressed_diff(packed: &[u8], rounded_values: &mut u64) -> Result<WsFrame, WsDecodeError> {
    let text = inflate(packed)?;
    if let Some(diff) = compact_diff(&text) {
        return Ok(WsFrame::BookDiff(diff));
    }
    json(&text)
        .and_then(|diff| book_diff(diff, rounded_values))
        .map(WsFrame::BookDiff)
        .map_err(|error| WsDecodeError::with_coin(error, diff_coin(&text)))
}

fn l2(data: &str, rounded_values: &mut u64) -> Result<WsFrame, WsDecodeError> {
    let scope_error = |error| WsDecodeError::with_coin(error, plain_l2_coin(data));
    let wire: WireL2<WireBook, WireDiff> = json(data).map_err(scope_error)?;
    match (wire.s, wire.u, wire.c) {
        (Some(snapshot), None, None) => book(&snapshot, rounded_values).map(WsFrame::Book),
        (None, Some(diff), None) => book_diff(diff, rounded_values).map(WsFrame::BookDiff),
        (None, None, Some(encoded)) => {
            let packed = BASE64
                .decode(encoded.as_bytes())
                .map_err(|_| DecodeError::Compressed("base64"))?;
            return compressed_diff(&packed, rounded_values);
        }
        _ => Err(DecodeError::Json(
            "l2 data must have exactly one of s, u, c".to_owned(),
        )),
    }
    .map_err(scope_error)
}

fn bbo(data: &str, rounded_values: &mut u64) -> Result<WsFrame, DecodeError> {
    let wire: WireBbo<'_> = json(data)?;
    Ok(WsFrame::Bbo(WsBbo {
        coin: wire.coin.to_string(),
        time: time("time", wire.time)?,
        bid: wire
            .bbo
            .0
            .as_ref()
            .map(|wire| level(wire, rounded_values))
            .transpose()?,
        ask: wire
            .bbo
            .1
            .as_ref()
            .map(|wire| level(wire, rounded_values))
            .transpose()?,
    }))
}

fn trade(wire: &WireTrade<'_>, rounded_values: &mut u64) -> Result<WsTrade, DecodeError> {
    let aggressor = match wire.side.as_ref() {
        "B" => Side::Buy,
        "A" => Side::Sell,
        other => {
            return Err(DecodeError::Invalid {
                field: "side",
                text: other.to_owned(),
            });
        }
    };
    Ok(WsTrade {
        coin: wire.coin.to_string(),
        time: time("time", wire.time)?,
        tid: TradeId(wire.tid),
        px: px("px", &wire.px, rounded_values)?,
        qty: qty("sz", &wire.sz, rounded_values)?,
        aggressor,
        hash: hex_bytes("hash", &wire.hash)?,
        buyer: Address(hex_bytes("users", &wire.users.0)?),
        seller: Address(hex_bytes("users", &wire.users.1)?),
    })
}

fn malformed_trade_coin(data: &str) -> Option<String> {
    let items: Vec<&RawValue> = serde_json::from_str(data).ok()?;
    let failed = items
        .into_iter()
        .find(|item| serde_json::from_str::<WireTrade>(item.get()).is_err())?;
    named_coin(failed.get())
}

fn trades(data: &str, rounded_values: &mut u64) -> Result<WsFrame, WsDecodeError> {
    let wire: Vec<WireTrade<'_>> =
        json(data).map_err(|error| WsDecodeError::with_coin(error, malformed_trade_coin(data)))?;
    Ok(WsFrame::Trades(
        wire.iter()
            .map(|wire| {
                trade(wire, rounded_values)
                    .map_err(|error| WsDecodeError::with_coin(error, Some(wire.coin.to_string())))
            })
            .collect::<Result<_, WsDecodeError>>()?,
    ))
}

/// Decodes the payload of one text frame received from the Hyperliquid
/// WebSocket feed.
///
/// A field this codec reads must be present and well-formed; unknown fields
/// are ignored. A channel that is not decoded yet is returned as
/// [`WsFrame::Other`]. No input makes this function panic.
pub fn decode_ws_frame(payload: &[u8]) -> Result<WsFrame, DecodeError> {
    decode_ws_frame_counted(payload).map(|(frame, _)| frame)
}

/// Decodes a frame and counts prices and sizes rounded under RFC 0003 D4 (HL-152).
pub fn decode_ws_frame_counted(payload: &[u8]) -> Result<(WsFrame, u64), DecodeError> {
    decode_ws_frame_with_context(payload).map_err(|failure| failure.error)
}

/// Decodes a frame with its rounded-value count, or reports the channel and
/// coin that could be identified (RFC 0003 D4).
pub fn decode_ws_frame_with_context(payload: &[u8]) -> Result<(WsFrame, u64), WsDecodeError> {
    #[derive(Deserialize)]
    struct Channel {
        channel: String,
    }

    let mut rounded_values = 0;
    if let Some(packed) = compact_l2(payload) {
        return compressed_diff(&packed, &mut rounded_values)
            .map(|frame| (frame, rounded_values))
            .map_err(|failure| WsDecodeError {
                channel: Some("l2".to_owned()),
                ..failure
            });
    }
    let text =
        core::str::from_utf8(payload).map_err(|error| DecodeError::Json(error.to_string()))?;
    if let Some(decoded) = compact_frame(text) {
        return Ok(decoded);
    }
    let envelope: Envelope<'_> = json(text).map_err(|error| WsDecodeError {
        channel: identifiers::<Channel>(text).map(|frame| frame.channel),
        ..error.into()
    })?;
    let frame =
        decode_channel(&envelope, &mut rounded_values).map_err(|failure| WsDecodeError {
            channel: Some(envelope.channel.into_owned()),
            ..failure
        })?;
    Ok((frame, rounded_values))
}

// Strict base64 excludes escapes, quotes and non-ASCII bytes. Once it
// decodes, the entire envelope is known, even if the stream is corrupt.
fn compact_l2(payload: &[u8]) -> Option<Vec<u8>> {
    let encoded = payload
        .strip_prefix(br#"{"channel":"l2","data":{"c":""#)?
        .strip_suffix(br#""}}"#)?;
    BASE64.decode(encoded).ok()
}

// Skip the RawValue scan only when the entire data value parses. Let the
// general decoder handle other layouts and preserve its error locations.
fn compact_frame(text: &str) -> Option<(WsFrame, u64)> {
    let text = text.strip_suffix('}')?;
    let mut rounded = 0;
    let frame = if let Some(data) = text.strip_prefix(r#"{"channel":"bbo","data":"#) {
        bbo(data, &mut rounded).ok()?
    } else {
        let data = text.strip_prefix(r#"{"channel":"trades","data":"#)?;
        trades(data, &mut rounded).ok()?
    };
    Some((frame, rounded))
}

fn decode_channel(
    envelope: &Envelope<'_>,
    rounded_values: &mut u64,
) -> Result<WsFrame, WsDecodeError> {
    let data = || {
        envelope
            .data
            .map(RawValue::get)
            .ok_or_else(|| DecodeError::Json(format!("channel {} has no data", envelope.channel)))
    };
    Ok(match envelope.channel.as_ref() {
        "l2" => l2(data()?, rounded_values)?,
        "l2Book" => {
            let data = data()?;
            json(data)
                .and_then(|wire| book(&wire, rounded_values))
                .map(WsFrame::Book)
                .map_err(|error| WsDecodeError::with_coin(error, named_coin(data)))?
        }
        "bbo" => {
            let data = data()?;
            bbo(data, rounded_values)
                .map_err(|error| WsDecodeError::with_coin(error, named_coin(data)))?
        }
        "trades" => trades(data()?, rounded_values)?,
        "subscriptionResponse" => WsFrame::SubscriptionResponse,
        "pong" => WsFrame::Pong,
        "error" => WsFrame::Error(json(data()?)?),
        other => WsFrame::Other {
            channel: other.to_owned(),
        },
    })
}

#[cfg(test)]
mod tests;
