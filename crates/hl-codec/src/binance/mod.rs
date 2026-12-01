//! Binance USD-M futures reference data (RFC 0011 D3).
//!
//! [`decode_frame`] reads a received payload. A caller can inspect the
//! venue record before converting its quote, trade or exchange time.
//! [`parse_subscription_request`] reads the text of a sent request.
//!
//! This example decodes an aggregate trade with distinct event and trade
//! times (BN-14, BN-22, BN-27).
//!
//! ```rust
//! use hl_codec::binance::{DecodeError, Frame, decode_frame, exchange_timestamp};
//! use hl_types::Side;
//!
//! let text = r#"{"e":"aggTrade","s":"TESTPAIR","E":12,"T":9,"a":6,"p":"3.25","q":"0.5","f":7,"l":8,"m":true}"#;
//! let Frame::AggregateTrade(record) = decode_frame(text)? else { panic!("expected a trade") };
//! let trade = record.trade();
//! assert_eq!(trade.aggressor, Side::Sell);
//! assert_eq!(exchange_timestamp(record.trade_time_ms)?.as_nanos(), 9_000_000);
//! # Ok::<(), DecodeError>(())
//! ```

mod convert;
mod frame;
mod identity;
mod subscription;

pub use convert::exchange_timestamp;
pub use frame::{AggregateTrade, BookTicker, DecodeError, DepthUpdate, Frame, decode_frame};
pub use identity::{VENUE, instrument_id, is_futures_url};
pub use subscription::{
    Stream, StreamKind, SubscriptionMethod, SubscriptionRequest, parse_subscription_request,
};
