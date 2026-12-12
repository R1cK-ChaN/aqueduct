use std::collections::BTreeMap;
use std::str::FromStr;

use hl_types::{
    ClientOrderId, Fill, InstrumentId, Liquidity, OrderEvent, OrderEventKind, OrderId, Px, Qty,
    Side, Timestamp, TradeId,
};
use serde_json::{Value, json};

use super::{Quote, Window, quote_at, ratio, side_index};

struct Order {
    side: Side,
    price: Px,
    remaining: Qty,
    requested: i64,
    accepted: Option<i64>,
    last_fill: Option<i64>,
    closed: Option<i64>,
}

#[derive(Default)]
pub(super) struct Orders {
    orders: BTreeMap<ClientOrderId, Order>,
    rejected: BTreeMap<String, usize>,
    late_cancels: usize,
    request_delays: Vec<u64>,
    report_delays: Vec<u64>,
    pub fills: Vec<OrderEvent>,
    pub sequences: Vec<u64>,
}

fn number<T: FromStr>(row: &Value, key: &str) -> Result<T, String> {
    row[key]
        .as_str()
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| format!("invalid {key}"))
}

fn side(row: &Value) -> Side {
    if row["side"] == "buy" {
        Side::Buy
    } else {
        Side::Sell
    }
}

fn percentiles(mut times: Vec<u64>) -> Value {
    times.sort_unstable();
    let count = times.len();
    let rank = |percent: usize| {
        (count != 0).then(|| times[(count * percent).div_ceil(100) - 1].to_string())
    };
    json!({"count": count, "p50": rank(50), "p90": rank(90), "p99": rank(99)})
}

impl Orders {
    pub(super) fn observe(&mut self, row: &Value) -> Result<(), String> {
        let variant = row["variant"].as_str().ok_or("missing variant")?;
        if row["kind"] == "action" && variant != "place" {
            return Ok(());
        }
        let text = row["cloid"].as_str().ok_or("missing cloid")?;
        let id = text
            .strip_prefix("0x")
            .and_then(|hex| u128::from_str_radix(hex, 16).ok())
            .map(ClientOrderId::from_u128)
            .filter(|id| id.to_string() == text)
            .ok_or("invalid cloid")?;
        let local = number(row, "ts_local_ns")?;
        if variant == "place" {
            let order = Order {
                side: side(row),
                price: number(row, "px")?,
                remaining: number(row, "qty")?,
                requested: local,
                accepted: None,
                last_fill: None,
                closed: None,
            };
            if self.orders.insert(id, order).is_some() {
                return Err(format!("duplicate place for {id}"));
            }
            return Ok(());
        }
        let effect = number(row, "ts_exch_ns")?;
        if local < effect {
            return Err("report precedes effect".into());
        }
        self.report_delays.push(local.abs_diff(effect));
        if variant == "cancel_rejected" || variant == "modify_rejected" {
            self.late_cancels +=
                usize::from(variant == "cancel_rejected" && row["reason"] == "unknown_order");
            return Ok(());
        }
        let order = self
            .orders
            .get_mut(&id)
            .ok_or_else(|| format!("no placement for {id}"))?;
        if matches!(variant, "accepted" | "rejected") {
            if effect < order.requested {
                return Err("effect precedes placement".into());
            }
            self.request_delays.push(effect.abs_diff(order.requested));
            if variant == "accepted" {
                order.accepted = Some(effect);
            } else {
                let reason = row["reason"].as_str().ok_or("missing rejection reason")?;
                *self.rejected.entry(reason.to_owned()).or_default() += 1;
            }
            return Ok(());
        }
        if order.accepted.is_none_or(|time| effect < time) || order.closed.is_some() {
            return Err(format!("{variant} outside the lifetime of {id}"));
        }
        match variant {
            "modified" => order.remaining = number(row, "qty")?,
            "canceled" => order.closed = Some(effect),
            "filled" => {
                let fill = Fill {
                    tid: TradeId(number(row, "tid")?),
                    oid: OrderId(number(row, "oid")?),
                    side: side(row),
                    px: number(row, "px")?,
                    qty: number(row, "qty")?,
                    liquidity: if row["liquidity"] == "maker" {
                        Liquidity::Maker
                    } else {
                        Liquidity::Taker
                    },
                    fee: number(row, "fee")?,
                };
                if fill.side != order.side
                    || !fill.px.is_positive()
                    || !fill.qty.is_positive()
                    || fill.qty > order.remaining
                {
                    return Err(format!("invalid fill for {id}"));
                }
                order.remaining -= fill.qty;
                order.last_fill = Some(effect.max(order.last_fill.unwrap_or(effect)));
                if order.remaining.is_zero() {
                    order.closed = order.last_fill;
                }
                self.sequences.push(number(row, "seq")?);
                self.fills.push(OrderEvent {
                    instrument: InstrumentId::new(number(row, "instrument")?),
                    cloid: id,
                    ts_exch: Timestamp::from_nanos(effect),
                    ts_local: Timestamp::from_nanos(local),
                    kind: OrderEventKind::Filled(fill),
                });
            }
            _ => return Err(format!("unknown report {variant}")),
        }
        Ok(())
    }

    pub(super) fn times(&self, id: ClientOrderId) -> (i64, i64) {
        let order = &self.orders[&id];
        (
            order.requested,
            order.accepted.expect("fill has acceptance"),
        )
    }

    pub(super) fn add_metrics(self, quotes: &[Quote], window: Window, metrics: &mut Value) {
        let mut accepted = 0_usize;
        let mut priced = 0;
        let mut at_best = 0;
        let mut lives = Vec::new();
        let mut changes = Vec::new();
        for order in self.orders.values() {
            let Some(start) = order.accepted else {
                continue;
            };
            accepted += 1;
            if let Some(quote) = quote_at(quotes, start) {
                priced += 1;
                at_best += i128::from(match order.side {
                    Side::Buy => order.price >= quote.bid,
                    Side::Sell => order.price <= quote.ask,
                });
            }
            if let Some(end) = order.closed {
                lives.push(end.abs_diff(start));
            }
            let side = side_index(order.side);
            changes.push((start, side, 1));
            changes.push((order.closed.unwrap_or(window.last), side, -1));
        }
        metrics["orders"] = json!({
            "placed": self.orders.len(), "accepted": accepted,
            "rejected": self.rejected, "late_cancels": self.late_cancels,
            "at_best_share": ratio(at_best, priced), "life_ns": percentiles(lives)
        });
        metrics["delay"] = json!({
            "request_to_effect_ns": percentiles(self.request_delays),
            "effect_to_report_ns": percentiles(self.report_delays)
        });
        changes.sort_unstable();
        let mut live = [0_i64; 2];
        let mut durations = [0_i128; 3];
        let mut previous = window.first;
        for (time, side, delta) in changes {
            let elapsed = i128::from(time) - i128::from(previous);
            for (duration, active) in
                durations
                    .iter_mut()
                    .zip([live[0] > 0, live[1] > 0, live[0] > 0 && live[1] > 0])
            {
                if active {
                    *duration += elapsed;
                }
            }
            live[side] += delta;
            previous = time;
        }
        let total = i128::from(window.last) - i128::from(window.first);
        metrics["quoting"] = json!({
            "buy_share": ratio(durations[0], total), "sell_share": ratio(durations[1], total),
            "both_share": ratio(durations[2], total)
        });
    }
}
