use hl_strategy::RuleVersion;
use hl_types::{
    Bbo, CancelReason, Event, Fill, L2Diff, L2Snapshot, Level, Liquidity, MarketEvent,
    MarketEventKind, OrderEvent, OrderEventKind, OrderId, RejectReason, TimerEvent, TimerId, Trade,
    TradeId, Usd,
};

use crate::WireError;
use crate::frame::{Reader, Writer};

/// The rule visible to the strategy at this callback, relative to the last callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleDelta {
    /// The previous rule still applies.
    Unchanged,
    /// No rule currently applies to the build instrument.
    Clear,
    /// Replace the previous rule with this version.
    Replace(RuleVersion),
}

/// Encodes the currently visible rule and one event.
pub fn encode_event(out: &mut Vec<u8>, rules: RuleDelta, event: &Event) -> Result<(), WireError> {
    let mut w = Writer::new(out);
    match rules {
        RuleDelta::Unchanged => w.byte(0),
        RuleDelta::Clear => w.byte(1),
        RuleDelta::Replace(version) => {
            w.byte(2);
            w.timestamp(version.effective_from());
            w.byte(version.sz_decimals());
            w.u64(version.asset_id());
        }
    }
    match event {
        Event::Timer(t) => {
            w.byte(0);
            w.u64(t.id.0);
            w.timestamp(t.ts_local);
        }
        Event::Market(m) => {
            w.byte(1);
            w.instrument(m.instrument);
            w.timestamp(m.ts_exch);
            w.timestamp(m.ts_local);
            write_market(&mut w, &m.kind)?;
        }
        Event::Order(o) => {
            w.byte(2);
            w.instrument(o.instrument);
            w.cloid(o.cloid);
            w.timestamp(o.ts_exch);
            w.timestamp(o.ts_local);
            write_report(&mut w, o.kind);
        }
    }
    w.finish()
}

/// Reads the rule delta and the event, validating all tags and counts.
pub fn decode_event(input: &[u8]) -> Result<(RuleDelta, Event), WireError> {
    let mut r = Reader::new(input)?;
    let rules = match r.byte()? {
        0 => RuleDelta::Unchanged,
        1 => RuleDelta::Clear,
        2 => RuleDelta::Replace(
            RuleVersion::new(r.timestamp()?, r.byte()?, r.u64()?)
                .map_err(|_| WireError("invalid rule version"))?,
        ),
        _ => return Err(WireError("unknown rule delta")),
    };
    let event = match r.byte()? {
        0 => Event::Timer(TimerEvent {
            id: TimerId(r.u64()?),
            ts_local: r.timestamp()?,
        }),
        1 => Event::Market(MarketEvent {
            instrument: r.instrument()?,
            ts_exch: r.timestamp()?,
            ts_local: r.timestamp()?,
            kind: read_market(&mut r)?,
        }),
        2 => Event::Order(OrderEvent {
            instrument: r.instrument()?,
            cloid: r.cloid()?,
            ts_exch: r.timestamp()?,
            ts_local: r.timestamp()?,
            kind: read_report(&mut r)?,
        }),
        _ => return Err(WireError("unknown event tag")),
    };
    r.finish((rules, event))
}

fn write_level(w: &mut Writer<'_>, level: Level) {
    w.px(level.px);
    w.qty(level.qty);
    w.u32(level.orders);
}

fn read_level(r: &mut Reader<'_>) -> Result<Level, WireError> {
    Ok(Level {
        px: r.px()?,
        qty: r.qty()?,
        orders: r.u32()?,
    })
}

fn write_levels(w: &mut Writer<'_>, levels: &[Level]) -> Result<(), WireError> {
    w.count(levels.len(), 20)?;
    for &level in levels {
        write_level(w, level);
    }
    Ok(())
}

fn write_market(w: &mut Writer<'_>, m: &MarketEventKind) -> Result<(), WireError> {
    match m {
        MarketEventKind::L2Snapshot(s) => {
            w.byte(0);
            write_levels(w, &s.bids)?;
            write_levels(w, &s.asks)?;
        }
        MarketEventKind::L2Diff(d) => {
            w.byte(1);
            for removals in [&d.remove_bids, &d.remove_asks] {
                w.count(removals.len(), 4)?;
                for &index in removals {
                    w.u32(index);
                }
            }
            write_levels(w, &d.set_bids)?;
            write_levels(w, &d.set_asks)?;
        }
        MarketEventKind::Bbo(bbo) => {
            w.byte(2);
            for level in [bbo.bid, bbo.ask] {
                w.byte(u8::from(level.is_some()));
                if let Some(level) = level {
                    write_level(w, level);
                }
            }
        }
        MarketEventKind::Trade(t) => {
            w.byte(3);
            w.u64(t.tid.0);
            w.px(t.px);
            w.qty(t.qty);
            w.side(t.aggressor);
        }
        MarketEventKind::FeedGap => w.byte(4),
    }
    Ok(())
}

fn read_optional_level(r: &mut Reader<'_>) -> Result<Option<Level>, WireError> {
    if r.boolean()? {
        Ok(Some(read_level(r)?))
    } else {
        Ok(None)
    }
}

fn read_market(r: &mut Reader<'_>) -> Result<MarketEventKind, WireError> {
    Ok(match r.byte()? {
        0 => MarketEventKind::L2Snapshot(L2Snapshot {
            bids: r.list(20, read_level)?,
            asks: r.list(20, read_level)?,
        }),
        1 => MarketEventKind::L2Diff(L2Diff {
            remove_bids: r.list(4, Reader::u32)?,
            remove_asks: r.list(4, Reader::u32)?,
            set_bids: r.list(20, read_level)?,
            set_asks: r.list(20, read_level)?,
        }),
        2 => MarketEventKind::Bbo(Bbo {
            bid: read_optional_level(r)?,
            ask: read_optional_level(r)?,
        }),
        3 => MarketEventKind::Trade(Trade {
            tid: TradeId(r.u64()?),
            px: r.px()?,
            qty: r.qty()?,
            aggressor: r.side()?,
        }),
        4 => MarketEventKind::FeedGap,
        _ => return Err(WireError("unknown market tag")),
    })
}

fn reject_tag(reason: RejectReason) -> u8 {
    match reason {
        RejectReason::WouldCross => 0,
        RejectReason::BelowMinNotional => 1,
        RejectReason::InvalidOrder => 2,
        RejectReason::DuplicateClientOrderId => 3,
        RejectReason::UnknownOrder => 4,
        RejectReason::Unsupported => 5,
    }
}

fn read_reject(r: &mut Reader<'_>) -> Result<RejectReason, WireError> {
    match r.byte()? {
        0 => Ok(RejectReason::WouldCross),
        1 => Ok(RejectReason::BelowMinNotional),
        2 => Ok(RejectReason::InvalidOrder),
        3 => Ok(RejectReason::DuplicateClientOrderId),
        4 => Ok(RejectReason::UnknownOrder),
        5 => Ok(RejectReason::Unsupported),
        _ => Err(WireError("invalid rejection reason")),
    }
}

fn write_report(w: &mut Writer<'_>, report: OrderEventKind) {
    match report {
        OrderEventKind::Accepted { oid } => {
            w.byte(0);
            w.u64(oid.0);
        }
        OrderEventKind::Rejected { reason } => {
            w.byte(1);
            w.byte(reject_tag(reason));
        }
        OrderEventKind::Filled(fill) => {
            w.byte(2);
            w.u64(fill.tid.0);
            w.u64(fill.oid.0);
            w.side(fill.side);
            w.px(fill.px);
            w.qty(fill.qty);
            w.byte(match fill.liquidity {
                Liquidity::Maker => 0,
                Liquidity::Taker => 1,
            });
            w.i64(fill.fee.as_e8());
        }
        OrderEventKind::Modified { px, qty } => {
            w.byte(3);
            w.px(px);
            w.qty(qty);
        }
        OrderEventKind::ModifyRejected { reason } => {
            w.byte(4);
            w.byte(reject_tag(reason));
        }
        OrderEventKind::Canceled { reason } => {
            w.byte(5);
            w.byte(match reason {
                CancelReason::Requested => 0,
                CancelReason::Venue => 1,
            });
        }
        OrderEventKind::CancelRejected { reason } => {
            w.byte(6);
            w.byte(reject_tag(reason));
        }
    }
}

fn read_report(r: &mut Reader<'_>) -> Result<OrderEventKind, WireError> {
    Ok(match r.byte()? {
        0 => OrderEventKind::Accepted {
            oid: OrderId(r.u64()?),
        },
        1 => OrderEventKind::Rejected {
            reason: read_reject(r)?,
        },
        2 => OrderEventKind::Filled(Fill {
            tid: TradeId(r.u64()?),
            oid: OrderId(r.u64()?),
            side: r.side()?,
            px: r.px()?,
            qty: r.qty()?,
            liquidity: match r.byte()? {
                0 => Liquidity::Maker,
                1 => Liquidity::Taker,
                _ => return Err(WireError("invalid liquidity")),
            },
            fee: Usd::from_e8(r.i64()?),
        }),
        3 => OrderEventKind::Modified {
            px: r.px()?,
            qty: r.qty()?,
        },
        4 => OrderEventKind::ModifyRejected {
            reason: read_reject(r)?,
        },
        5 => OrderEventKind::Canceled {
            reason: match r.byte()? {
                0 => CancelReason::Requested,
                1 => CancelReason::Venue,
                _ => return Err(WireError("invalid cancel reason")),
            },
        },
        6 => OrderEventKind::CancelRejected {
            reason: read_reject(r)?,
        },
        _ => return Err(WireError("unknown order report tag")),
    })
}
