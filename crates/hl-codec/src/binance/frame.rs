//! Typed records for the reference feeds in RFC 0011 D3.

use core::{fmt, str::FromStr};
use std::{borrow::Cow, collections::BTreeMap};

use hl_types::{Level, ParseFixedError, Px, Qty, TradeId};
use serde::Deserialize;
use serde_json::value::RawValue;

/// A book ticker (BN-10, BN-19).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookTicker {
    /// Exact symbol from `s` (BN-18).
    pub symbol: String,
    /// Event time `E` in milliseconds (BN-14, BN-27).
    pub event_time_ms: i64,
    /// Transaction time `T` in milliseconds (BN-14, BN-27).
    pub transaction_time_ms: i64,
    /// Order book update id `u`.
    pub update_id: u64,
    /// Best bid from `b` and `B`.
    pub bid: Level,
    /// Best ask from `a` and `A`.
    pub ask: Level,
}

/// A depth update retaining both sides in wire order (BN-20, BN-21, BN-25).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepthUpdate {
    /// Exact symbol from `s` (BN-18).
    pub symbol: String,
    /// Event time `E` in milliseconds (BN-14, BN-27).
    pub event_time_ms: i64,
    /// Transaction time `T` in milliseconds (BN-14, BN-27).
    pub transaction_time_ms: i64,
    /// First update id `U`.
    pub first_update_id: u64,
    /// Final update id `u`.
    pub final_update_id: u64,
    /// Previous final update id `pu`.
    pub previous_final_update_id: u64,
    /// Every level from `b`.
    pub bids: Vec<Level>,
    /// Every level from `a`.
    pub asks: Vec<Level>,
}

/// An aggregate trade (BN-12, BN-22).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregateTrade {
    /// Exact symbol from `s` (BN-18).
    pub symbol: String,
    /// Event time `E` in milliseconds (BN-14, BN-27).
    pub event_time_ms: i64,
    /// Trade time `T` in milliseconds (BN-14, BN-27).
    pub trade_time_ms: i64,
    /// Aggregate trade id `a`.
    pub aggregate_trade_id: TradeId,
    /// Execution price `p`.
    pub px: Px,
    /// Full quantity `q` (BN-24).
    pub qty: Qty,
    /// First trade id `f`.
    pub first_trade_id: u64,
    /// Last trade id `l`.
    pub last_trade_id: u64,
    /// Buyer-is-maker flag `m`.
    pub buyer_is_maker: bool,
}

/// A received reference frame (RFC 0011 D3 and D8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// The decoded `bookTicker` record.
    BookTicker(BookTicker),
    /// The decoded `depthUpdate` record.
    DepthUpdate(DepthUpdate),
    /// The decoded `aggTrade` record.
    AggregateTrade(AggregateTrade),
    /// A response to a subscription request.
    Acknowledgement,
    /// The exact `e` text of an unrecognized event.
    UnknownEvent(String),
}

/// Why a reference frame or a field in it could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// The input could not be read as a JSON object.
    Json(String),
    /// A required field is missing or has an unusable value.
    Field {
        /// Name in the wire object.
        field: &'static str,
        /// The expected shape or the reason the value failed to parse.
        reason: String,
    },
}

impl DecodeError {
    fn field(field: &'static str, reason: impl fmt::Display) -> Self {
        Self::Field {
            field,
            reason: reason.to_string(),
        }
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(reason) => write!(f, "invalid frame: {reason}"),
            Self::Field { field, reason } => write!(f, "field {field}: {reason}"),
        }
    }
}

impl std::error::Error for DecodeError {}

// Keep the original numeric tokens until their field and integer type are known.
type Fields<'a> = BTreeMap<String, &'a RawValue>;

fn member<'a>(fields: &Fields<'a>, name: &'static str) -> Result<&'a str, DecodeError> {
    fields
        .get(name)
        .map(|raw| raw.get())
        .ok_or_else(|| DecodeError::field(name, "missing field"))
}

fn read<'a, T: Deserialize<'a>>(fields: &Fields<'a>, name: &'static str) -> Result<T, DecodeError> {
    serde_json::from_str(member(fields, name)?).map_err(|error| DecodeError::field(name, error))
}

fn unsigned(fields: &Fields<'_>, name: &'static str) -> Result<u64, DecodeError> {
    member(fields, name)?
        .parse::<u64>()
        .map_err(|_| DecodeError::field(name, "expected a nonnegative integer fitting u64"))
}

fn millis(fields: &Fields<'_>, name: &'static str) -> Result<i64, DecodeError> {
    i64::try_from(unsigned(fields, name)?)
        .map_err(|_| DecodeError::field(name, "milliseconds exceed i64"))
}

#[derive(Deserialize)]
struct DecimalText<'a>(#[serde(borrow)] Cow<'a, str>);

fn decimal<T>(name: &'static str, text: &str, zero: T) -> Result<T, DecodeError>
where
    T: FromStr<Err = ParseFixedError> + PartialOrd,
{
    let value = text
        .parse::<T>()
        .map_err(|error| DecodeError::field(name, error))?;
    if value < zero {
        return Err(DecodeError::field(name, "expected a nonnegative decimal"));
    }
    Ok(value)
}

fn decimal_field<T>(fields: &Fields<'_>, name: &'static str, zero: T) -> Result<T, DecodeError>
where
    T: FromStr<Err = ParseFixedError> + PartialOrd,
{
    let DecimalText(text) = read(fields, name)?;
    decimal(name, &text, zero)
}

fn quote(fields: &Fields<'_>, px: &'static str, qty: &'static str) -> Result<Level, DecodeError> {
    Ok(Level {
        px: decimal_field(fields, px, Px::ZERO)?,
        qty: decimal_field(fields, qty, Qty::ZERO)?,
        orders: 0,
    })
}

fn levels(fields: &Fields<'_>, side: &'static str) -> Result<Vec<Level>, DecodeError> {
    let pairs: Vec<[DecimalText<'_>; 2]> = read(fields, side)?;
    pairs
        .into_iter()
        .map(|[px, qty]| {
            Ok(Level {
                px: decimal(side, &px.0, Px::ZERO)?,
                qty: decimal(side, &qty.0, Qty::ZERO)?,
                orders: 0,
            })
        })
        .collect()
}

fn error_object(fields: &Fields<'_>) -> bool {
    fields
        .get("code")
        .is_some_and(|value| value.get().parse::<i64>().is_ok())
        && read::<String>(fields, "msg").is_ok()
}

fn acknowledgement(fields: &Fields<'_>) -> bool {
    if !fields.contains_key("id") {
        return false;
    }
    // An explicitly named error object can carry fields this codec does not use.
    fields
        .get("error")
        .is_some_and(|error| error.get().starts_with('{'))
        || error_object(fields)
        || fields.get("result").is_some_and(|result| {
            result.get() == "null"
                || serde_json::from_str(result.get()).is_ok_and(|object| error_object(&object))
        })
}

/// Decodes one JSON frame by its event tag (BN-13), or its subscription
/// response shape when the tag is absent (RFC 0011 D3, BN-8).
pub fn decode_frame(text: &str) -> Result<Frame, DecodeError> {
    let fields: Fields<'_> =
        serde_json::from_str(text).map_err(|error| DecodeError::Json(error.to_string()))?;
    if !fields.contains_key("e") && acknowledgement(&fields) {
        return Ok(Frame::Acknowledgement);
    }
    let event: String = read(&fields, "e")?;
    match event.as_str() {
        "bookTicker" => Ok(Frame::BookTicker(BookTicker {
            symbol: read(&fields, "s")?,
            event_time_ms: millis(&fields, "E")?,
            transaction_time_ms: millis(&fields, "T")?,
            update_id: unsigned(&fields, "u")?,
            bid: quote(&fields, "b", "B")?,
            ask: quote(&fields, "a", "A")?,
        })),
        "depthUpdate" => Ok(Frame::DepthUpdate(DepthUpdate {
            symbol: read(&fields, "s")?,
            event_time_ms: millis(&fields, "E")?,
            transaction_time_ms: millis(&fields, "T")?,
            first_update_id: unsigned(&fields, "U")?,
            final_update_id: unsigned(&fields, "u")?,
            previous_final_update_id: unsigned(&fields, "pu")?,
            bids: levels(&fields, "b")?,
            asks: levels(&fields, "a")?,
        })),
        "aggTrade" => Ok(Frame::AggregateTrade(AggregateTrade {
            symbol: read(&fields, "s")?,
            event_time_ms: millis(&fields, "E")?,
            trade_time_ms: millis(&fields, "T")?,
            aggregate_trade_id: TradeId(unsigned(&fields, "a")?),
            px: decimal_field(&fields, "p", Px::ZERO)?,
            qty: decimal_field(&fields, "q", Qty::ZERO)?,
            first_trade_id: unsigned(&fields, "f")?,
            last_trade_id: unsigned(&fields, "l")?,
            buyer_is_maker: read(&fields, "m")?,
        })),
        _ => Ok(Frame::UnknownEvent(event)),
    }
}

#[cfg(test)]
mod tests;
