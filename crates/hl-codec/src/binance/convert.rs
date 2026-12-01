//! Conversion of decoded reference records under RFC 0011 D3.

use core::cmp::Reverse;

use hl_types::{Bbo, Side, Timestamp, Trade};

use super::{AggregateTrade, BookTicker, DecodeError, DepthUpdate};

impl BookTicker {
    /// Returns the quoted prices with their respective sizes (BN-19).
    pub fn bbo(&self) -> Bbo {
        Bbo {
            bid: Some(self.bid),
            ask: Some(self.ask),
        }
    }
}

impl DepthUpdate {
    /// Selects the highest bid and lowest ask across the supplied levels,
    /// or returns `None` when either side is empty (RFC 0011 D3, BN-20, BN-25).
    /// Equal best prices retain the quantity of the first such level on each side.
    /// The caller determines whether the subscription permits this conversion.
    pub fn bbo(&self) -> Option<Bbo> {
        let bid = self.bids.iter().min_by_key(|level| Reverse(level.px))?;
        let ask = self.asks.iter().min_by_key(|level| level.px)?;
        Some(Bbo {
            bid: Some(*bid),
            ask: Some(*ask),
        })
    }
}

impl AggregateTrade {
    /// Returns the aggregate trade with its full quantity and aggressor (BN-22, BN-24).
    pub fn trade(&self) -> Trade {
        Trade {
            tid: self.aggregate_trade_id,
            px: self.px,
            qty: self.qty,
            aggressor: if self.buyer_is_maker {
                Side::Sell
            } else {
                Side::Buy
            },
        }
    }
}

/// Converts the millisecond field `T` to a nonnegative nanosecond timestamp
/// (RFC 0011 D3, BN-14, BN-27).
pub fn exchange_timestamp(millis: i64) -> Result<Timestamp, DecodeError> {
    match millis.checked_mul(1_000_000) {
        Some(nanos) if nanos >= 0 => Ok(Timestamp::from_nanos(nanos)),
        _ => Err(DecodeError::Field {
            field: "T",
            reason: format!("{millis} ms is outside the nonnegative nanosecond range"),
        }),
    }
}

#[cfg(test)]
mod tests;
