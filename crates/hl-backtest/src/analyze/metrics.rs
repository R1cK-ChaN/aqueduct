use std::io::Write;

use hl_run::pnl::{BboMark, Step, Valuation, account};
use hl_types::{
    InstrumentId, Liquidity, MarketEvent, OrderEvent, OrderEventKind, Px, Qty, SCALE, Side, Usd,
};
use serde_json::{Value, json};

use super::orders::Orders;
use super::{Quote, Window, quote_at, ratio, side_index};

pub(super) struct Account {
    pub quotes: Vec<Quote>,
    fills: Vec<(Option<Px>, Option<Usd>)>,
    price_move: i128,
    drawdown: Usd,
    valuation: Valuation,
}

fn usd(units: i128) -> Result<Usd, String> {
    i64::try_from(units)
        .map(Usd::from_e8)
        .map_err(|_| "USD amount out of range".into())
}

fn quantity(units: i128) -> Result<Qty, String> {
    i64::try_from(units)
        .map(Qty::from_e8)
        .map_err(|_| "quantity out of range".into())
}

fn gain(qty: Qty, from: Px, to: Px) -> i128 {
    i128::from(qty.as_e8()) * (i128::from(to.as_e8()) - i128::from(from.as_e8()))
}

fn exact(product: i128) -> Result<i128, String> {
    let scale = i128::from(SCALE);
    if product % scale != 0 {
        return Err("inexact price-size product".into());
    }
    Ok(product / scale)
}

pub(super) fn value(
    instrument: InstrumentId,
    market: &[MarketEvent],
    reports: &[OrderEvent],
) -> Result<Account, String> {
    let mut quotes = Vec::new();
    let mut fills = vec![(None, None); reports.len()];
    let mut peak = Usd::ZERO;
    let mut drawdown = 0;
    let mut price_move = 0_i128;
    let mut mid = Px::ZERO;
    let marks = market
        .iter()
        .filter_map(|event| BboMark::from_event(instrument, event));
    let valuation = account(instrument, marks, reports, |time, step, ledger, net| {
        let time = time.as_nanos();
        if let Some(value) = net {
            peak = peak.max(value);
            drawdown = drawdown.max(i128::from(peak.as_e8()) - i128::from(value.as_e8()));
        }
        let change = match step {
            Step::Mark { bid, ask } => {
                let next = ledger.mark().expect("just applied a mark");
                let change = gain(ledger.position(), mid, next);
                mid = next;
                quotes.push(Quote { time, bid, ask });
                change
            }
            Step::Fill(index, fill) => {
                let before = quotes[..quotes.partition_point(|quote| quote.time < time)]
                    .last()
                    .map(Quote::mid);
                fills[index] = (before, net);
                let delta = Qty::from_e8(fill.side.sign() * fill.qty.as_e8());
                // The ledger already marked tied quotes. Include this new lot
                // in their move, starting at cost when there is no earlier mid.
                gain(delta, before.unwrap_or(fill.px), mid)
            }
        };
        price_move = price_move
            .checked_add(change)
            .ok_or("price move overflow")?;
        Ok(())
    })?;
    Ok(Account {
        quotes,
        fills,
        price_move: exact(price_move)?,
        drawdown: usd(drawdown)?,
        valuation,
    })
}

#[derive(Clone, Copy, Default)]
struct Markout {
    fills: usize,
    turnover: i128,
    gain: i128,
}

#[derive(Default)]
struct Totals {
    fills: usize,
    qty: i128,
    turnover: i128,
    fees: i128,
    spread: i128,
    markouts: Vec<Markout>,
}

impl Totals {
    fn new(count: usize) -> Self {
        Self {
            markouts: vec![Markout::default(); count],
            ..Self::default()
        }
    }

    fn metrics(&self, horizons: &[i64]) -> Result<Value, String> {
        let mut result = json!({
            "profit": {
                "spread": usd(self.spread)?.to_string(),
                "fees": usd(self.fees)?.to_string()
            },
            "activity": {
                "fills": self.fills, "turnover": usd(self.turnover)?.to_string()
            }
        });
        result["markouts"] = Value::Array(horizons.iter().zip(&self.markouts).map(|(ms, markout)| {
            json!({
                "horizon_ms": ms, "fills": markout.fills,
                "return_bps": ratio(markout.gain, markout.turnover * (i128::from(SCALE) / 10_000))
            })
        }).collect());
        Ok(result)
    }
}

fn decimal(value: Option<impl ToString>) -> String {
    value.map(|number| number.to_string()).unwrap_or_default()
}

impl Account {
    pub(super) fn check_end(&self, pnl: &Value) -> Result<(), String> {
        let Valuation::Complete(summary) = &self.valuation else {
            return Err("end.pnl requires a mark for open inventory".into());
        };
        for (field, amount) in [
            ("net", summary.net.to_string()),
            ("fees", summary.fees.to_string()),
            ("position", summary.position.to_string()),
            ("max_abs_position", summary.max_abs_position.to_string()),
            ("notional", summary.notional.to_string()),
            ("cash", summary.cash.to_string()),
        ] {
            if pnl[field] != amount {
                return Err(format!(
                    "end.pnl.{field} differs from account: expected {}, got {amount}",
                    pnl[field]
                ));
            }
        }
        Ok(())
    }

    pub(super) fn write_fills(
        &self,
        orders: &Orders,
        window: Window,
        horizons: &[i64],
        csv: &mut impl Write,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        write!(
            csv,
            "kind,seq,ts_local_ns,ts_exch_ns,instrument,cloid,variant,tid,oid,side,px,qty,liquidity,fee,position,cash,fees,notional,order_ts_local_ns,order_ts_exch_ns,mid_before,spread"
        )?;
        for ms in horizons {
            write!(csv, ",mid_{ms}ms")?;
        }
        writeln!(csv, ",net")?;
        let mut sides = [Totals::new(horizons.len()), Totals::new(horizons.len())];
        let mut all = Totals::new(horizons.len());
        for (index, report) in orders.fills.iter().enumerate() {
            let OrderEventKind::Filled(fill) = report.kind else {
                unreachable!()
            };
            let (before, net) = self.fills[index];
            let (request, effect) = orders.times(report.cloid);
            let time = report.ts_exch.as_nanos();
            let side = side_index(fill.side);
            let sign = i128::from(fill.side.sign());
            let notional = exact(gain(fill.qty, Px::ZERO, fill.px))?;
            let spread = before
                .map(|mid| exact(sign * gain(fill.qty, fill.px, mid)))
                .transpose()?;
            for totals in [&mut all, &mut sides[side]] {
                totals.fills += 1;
                totals.qty += i128::from(fill.qty.as_e8());
                totals.turnover += notional;
                totals.fees += i128::from(fill.fee.as_e8());
                totals.spread += spread.unwrap_or(0);
            }
            write!(
                csv,
                "report,{},{},{},{},{},filled,{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                orders.sequences[index],
                report.ts_local.as_nanos(),
                time,
                report.instrument,
                report.cloid,
                fill.tid.0,
                fill.oid.0,
                if fill.side == Side::Buy {
                    "buy"
                } else {
                    "sell"
                },
                fill.px,
                fill.qty,
                if fill.liquidity == Liquidity::Maker {
                    "maker"
                } else {
                    "taker"
                },
                fill.fee,
                quantity(sides[0].qty - sides[1].qty)?,
                usd(sides[1].turnover - sides[0].turnover)?,
                usd(all.fees)?,
                usd(notional)?,
                request,
                effect,
                decimal(before),
                decimal(spread.map(usd).transpose()?)
            )?;
            for (column, ms) in horizons.iter().enumerate() {
                write!(csv, ",")?;
                let target = i128::from(time) + i128::from(*ms) * 1_000_000;
                if let Ok(target) = i64::try_from(target)
                    && (target < window.last || (target == window.last && !window.open))
                    && let Some(quote) = quote_at(&self.quotes, target)
                {
                    let mid = quote.mid();
                    write!(csv, "{mid}")?;
                    for totals in [&mut all, &mut sides[side]] {
                        let markout = &mut totals.markouts[column];
                        markout.fills += 1;
                        markout.gain = markout
                            .gain
                            .checked_add(sign * gain(fill.qty, fill.px, mid))
                            .ok_or("markout overflow")?;
                        markout.turnover += notional;
                    }
                }
            }
            writeln!(csv, ",{}", decimal(net))?;
        }
        let (net, movement, max_position) = match &self.valuation {
            Valuation::Complete(summary) => {
                if usd(all.spread + self.price_move - all.fees)? != summary.net {
                    return Err("spread + price_move - fees differs from account net".into());
                }
                (
                    Some(summary.net),
                    Some(usd(self.price_move)?),
                    summary.max_abs_position,
                )
            }
            Valuation::Unmarked {
                max_abs_position, ..
            } => (None, None, *max_abs_position),
        };
        let mut result = all.metrics(horizons)?;
        result["profit"]["net"] = json!(net.map(|value| value.to_string()));
        result["profit"]["price_move"] = json!(movement.map(|value| value.to_string()));
        result["activity"]["net_bps"] =
            json!(net.and_then(|value| ratio(i128::from(value.as_e8()) * 10_000, all.turnover)));
        result["activity"]["max_abs_position"] = json!(max_position.to_string());
        result["activity"]["max_drawdown"] = json!(self.drawdown.to_string());
        for (totals, (name, field)) in sides
            .iter()
            .zip([("buy", "bought_qty"), ("sell", "sold_qty")])
        {
            result[name] = totals.metrics(horizons)?;
            let qty = quantity(totals.qty)?.to_string();
            result[name]["activity"]["qty"] = json!(qty);
            result["activity"][field] = json!(qty);
        }
        Ok(result)
    }
}
