//! Formats: how raw data is laid out on disk and, later, how venue payloads
//! turn into `hl-types` events.
//!
//! Implemented so far:
//!
//! - [`rawlog`]: the record format of the recorder's files.
//! - [`hyperliquid`]: decoding of the Hyperliquid WebSocket book and trade
//!   channels, the official L2 archive and `node_fills_by_block` into typed
//!   records and market events.
//! - [`hyperliquid::parse_rules_file`]: dated perpetual rule histories for
//!   a selected network and coin (RFC 0009 D7).
//! - [`binance`] decodes USD-M futures reference records, best quotes and
//!   trades (RFC 0011 D3).
//!
//! Planned: the Hyperliquid context channels. Backfill and
//! live data go through the same parsers so both produce identical events.
//!
//! This crate reads bytes and returns values. It opens no files or sockets;
//! file-level compression is the caller's business.

pub mod binance;
pub mod hyperliquid;
pub mod rawlog;

fn recording_host(url: &str) -> Option<&str> {
    let rest = match url.split_once("://") {
        Some((scheme, rest)) if !scheme.contains(['/', '?', '#', '@', ':']) => rest,
        _ => url,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    authority.split(':').next()
}
