//! Binary frames exchanged with an isolated strategy (RFC 0013 D3).

mod actions;
mod event;
mod frame;

pub use actions::{decode_actions, encode_actions};
pub use event::{RuleDelta, decode_event, encode_event};

use std::fmt;

use hl_types::InstrumentId;

use frame::{Reader, Writer};

/// Maximum bytes in one input or output frame, including its framing.
pub const MAX_FRAME: usize = 1_048_576;
/// Maximum number of orders and timers combined in one callback.
pub const MAX_REQUESTS: usize = 4096;

/// The reason a byte sequence cannot be interpreted as an ABI v1 frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WireError(&'static str);

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for WireError {}

/// Ordered parameter keys and values.
pub type Parameters = Vec<(String, String)>;

/// Encodes the engine's build request into a reusable buffer.
pub fn encode_build(
    out: &mut Vec<u8>,
    tag: u8,
    instrument: InstrumentId,
    pairs: &[(String, String)],
) -> Result<(), WireError> {
    let mut w = Writer::new(out);
    w.byte(tag);
    w.instrument(instrument);
    w.pairs(pairs)?;
    w.finish()
}

/// Reads the strategy tag, full instrument ID and parameter pairs.
pub fn decode_build(input: &[u8]) -> Result<(u8, InstrumentId, Parameters), WireError> {
    let mut r = Reader::new(input)?;
    let request = (r.byte()?, r.instrument()?, r.pairs()?);
    r.finish(request)
}

/// Encodes a factory's canonical parameters or ordinary rejection.
pub fn encode_build_reply(
    out: &mut Vec<u8>,
    reply: Result<&[(String, String)], &str>,
) -> Result<(), WireError> {
    let mut w = Writer::new(out);
    match reply {
        Ok(pairs) => {
            w.byte(0);
            w.pairs(pairs)?;
        }
        Err(message) => {
            w.byte(1);
            w.string(message)?;
        }
    }
    w.finish()
}

/// Reads a factory's canonical parameters or ordinary rejection.
pub fn decode_build_reply(input: &[u8]) -> Result<Result<Parameters, String>, WireError> {
    let mut r = Reader::new(input)?;
    let reply = match r.byte()? {
        0 => Ok(r.pairs()?),
        1 => Err(r.string()?),
        _ => return Err(WireError("unknown build reply tag")),
    };
    r.finish(reply)
}
