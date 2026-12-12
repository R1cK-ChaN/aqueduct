use hl_strategy::TimerRequest;
use hl_types::{OrderAction, OrderSpec, TimeInForce, TimerId};

use crate::frame::{Reader, Writer};
use crate::{MAX_REQUESTS, WireError};

const LIMIT: WireError = WireError("orders plus timers exceed request limit");

/// Encodes one complete callback's requests in submission order.
pub fn encode_actions(
    out: &mut Vec<u8>,
    orders: &[OrderAction],
    timers: &[TimerRequest],
) -> Result<(), WireError> {
    if orders.len().saturating_add(timers.len()) > MAX_REQUESTS {
        return Err(LIMIT);
    }
    let mut w = Writer::new(out);
    w.count(orders.len(), 2)?;
    for &order in orders {
        match order {
            OrderAction::Place { cloid, order } => {
                w.byte(0);
                w.cloid(cloid);
                w.instrument(order.instrument);
                w.side(order.side);
                w.px(order.px);
                w.qty(order.qty);
                w.byte(match order.tif {
                    TimeInForce::Alo => 0,
                    TimeInForce::Gtc => 1,
                    TimeInForce::Ioc => 2,
                });
                w.byte(u8::from(order.reduce_only));
            }
            OrderAction::Modify {
                instrument,
                cloid,
                px,
                qty,
            } => {
                w.byte(1);
                w.instrument(instrument);
                w.cloid(cloid);
                w.px(px);
                w.qty(qty);
            }
            OrderAction::Cancel { instrument, cloid } => {
                w.byte(2);
                w.instrument(instrument);
                w.cloid(cloid);
            }
            OrderAction::CancelAll { instrument } => {
                w.byte(3);
                w.byte(u8::from(instrument.is_some()));
                if let Some(inst) = instrument {
                    w.instrument(inst);
                }
            }
        }
    }
    w.count(timers.len(), 16)?;
    for timer in timers {
        w.timestamp(timer.at);
        w.u64(timer.id.0);
    }
    w.finish()
}

/// Decodes one complete reply. Both reusable buffers are empty on any error.
pub fn decode_actions(
    input: &[u8],
    orders: &mut Vec<OrderAction>,
    timers: &mut Vec<TimerRequest>,
) -> Result<(), WireError> {
    orders.clear();
    timers.clear();
    let result = read_actions(input, orders, timers);
    if result.is_err() {
        orders.clear();
        timers.clear();
    }
    result
}

fn read_actions(
    input: &[u8],
    orders: &mut Vec<OrderAction>,
    timers: &mut Vec<TimerRequest>,
) -> Result<(), WireError> {
    let mut r = Reader::new(input)?;
    let order_count = r.count(2)?;
    if order_count > MAX_REQUESTS {
        return Err(LIMIT);
    }
    orders.reserve(order_count);
    for _ in 0..order_count {
        let order = match r.byte()? {
            0 => OrderAction::Place {
                cloid: r.cloid()?,
                order: OrderSpec {
                    instrument: r.instrument()?,
                    side: r.side()?,
                    px: r.px()?,
                    qty: r.qty()?,
                    tif: match r.byte()? {
                        0 => TimeInForce::Alo,
                        1 => TimeInForce::Gtc,
                        2 => TimeInForce::Ioc,
                        _ => return Err(WireError("invalid time in force")),
                    },
                    reduce_only: r.boolean()?,
                },
            },
            1 => OrderAction::Modify {
                instrument: r.instrument()?,
                cloid: r.cloid()?,
                px: r.px()?,
                qty: r.qty()?,
            },
            2 => OrderAction::Cancel {
                instrument: r.instrument()?,
                cloid: r.cloid()?,
            },
            3 => OrderAction::CancelAll {
                instrument: if r.boolean()? {
                    Some(r.instrument()?)
                } else {
                    None
                },
            },
            _ => return Err(WireError("unknown order request tag")),
        };
        orders.push(order);
    }
    let timer_count = r.count(16)?;
    if timer_count > MAX_REQUESTS - order_count {
        return Err(LIMIT);
    }
    timers.reserve(timer_count);
    for _ in 0..timer_count {
        timers.push(TimerRequest {
            at: r.timestamp()?,
            id: TimerId(r.u64()?),
        });
    }
    r.finish(())
}
