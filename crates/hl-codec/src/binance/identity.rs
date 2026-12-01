//! Binance USDⓈ-M futures recording and instrument identity (RFC 0009 D5).

use hl_types::InstrumentId;

/// Venue name used in instrument ids for both futures routes.
pub const VENUE: &str = "binance-usdm-futures";

/// Derives the id from the exact symbol in the decoded payload (BN-18).
pub fn instrument_id(symbol: &str) -> InstrumentId {
    InstrumentId::derive(VENUE, symbol)
}

/// Recognises the exact futures host in a recording header (BN-6, BN-7).
pub fn is_futures_url(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    !authority.contains('@') && authority.split(':').next() == Some("fstream.binance.com")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instrument_id_matches_rfc_0009_d5() {
        // BN-9 and BN-18 distinguish subscription text from the payload symbol.
        let id = instrument_id("BTCUSDT");
        assert_eq!(id.get(), 0xc6d2_1d7b);
        assert_ne!(id, instrument_id("btcusdt"));
        assert_ne!(id, InstrumentId::derive("synthetic-venue", "BTCUSDT"));
    }

    #[test]
    fn recording_url_matches_the_exact_host() {
        // BN-6 and BN-7 cover the current and earlier paths.
        for (url, expected) in [
            ("wss://fstream.binance.com/public/ws", true),
            ("wss://fstream.binance.com/market/ws", true),
            ("wss://fstream.binance.com/ws", true),
            ("wss://fstream.binance.com:443/any/path", true),
            ("fstream.binance.com?stream=test@depth", true),
            ("wss://FSTREAM.BINANCE.COM/public/ws", false),
            ("wss://fstream.binance.com.invalid/ws", false),
            ("wss://sub.fstream.binance.com/ws", false),
            ("wss://label.fstream.binance.com.invalid/ws", false),
            ("wss://token@fstream.binance.com/ws", false),
            ("wss://fstream.binance.com:443@other.invalid/ws", false),
            ("wss://stream.binance.com/ws", false),
            ("", false),
        ] {
            assert_eq!(is_futures_url(url), expected, "{url}");
        }
    }
}
