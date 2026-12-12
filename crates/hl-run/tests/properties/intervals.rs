use std::collections::BTreeMap;

use hl_run::pnl::{AccountInterval, AccountRow, summarize, summarize_with_intervals};
use hl_types::{
    Bbo, ClientOrderId, Fill, Level, Liquidity, MarketEvent, MarketEventKind, OrderEvent,
    OrderEventKind, OrderId, Px, Qty, Side, Timestamp, TradeId, Usd,
};

use crate::account::{Account, Entry, Step, UNIT};
use crate::corpus::Rng;
use crate::market::SYNTH;

fn generate(seed: u64, width: i64) -> Vec<Step> {
    let mut rng = Rng::new(seed);
    let fill = |side, size, fee| Entry::Fill {
        side,
        price: 10 * UNIT,
        size,
        fee,
    };
    let step = |time, entry| Step { time, entry };
    let mut steps = vec![
        step(-3 * width, fill(Side::Buy, UNIT, -1)),
        step(-width, fill(Side::Sell, UNIT, 0)),
        step(-1, fill(Side::Sell, UNIT, 2)),
        step(0, fill(Side::Buy, UNIT, 0)),
        step(0, Entry::Mark(12 * UNIT)),
    ];
    for _ in 0..40 {
        let time = width * (1 + rng.below(20) as i64) + rng.below(3) as i64 - 1;
        let entry = match rng.below(3) {
            0 => Entry::Mark((5 + rng.below(20) as i64) * UNIT / 2),
            side => fill(
                if side == 1 { Side::Buy } else { Side::Sell },
                (1 + rng.below(8) as i64) * UNIT / 4,
                rng.below(201) as i64 - 100,
            ),
        };
        steps.push(Step { time, entry });
    }
    steps
}

fn account_rows(steps: &[Step], width: i64) -> Vec<AccountRow> {
    let mut quotes = Vec::new();
    let mut reports = Vec::new();
    let level = |price| {
        Some(Level {
            px: Px::from_e8(price),
            qty: Qty::from_e8(UNIT),
            orders: 1,
        })
    };
    for step in steps {
        let ts_exch = Timestamp::from_millis(step.time);
        match step.entry {
            Entry::Mark(mid) => quotes.push(MarketEvent {
                instrument: SYNTH,
                ts_exch,
                ts_local: Timestamp::from_millis(30 * width),
                kind: MarketEventKind::Bbo(Bbo {
                    bid: level(mid - 1),
                    ask: level(mid + 1),
                }),
            }),
            Entry::Fill {
                side,
                price,
                size,
                fee,
            } => reports.push(OrderEvent {
                instrument: SYNTH,
                cloid: ClientOrderId::from_u128(1),
                ts_exch,
                ts_local: Timestamp::from_millis(30 * width),
                kind: OrderEventKind::Filled(Fill {
                    side,
                    tid: TradeId(1),
                    oid: OrderId(1),
                    liquidity: Liquidity::Maker,
                    px: Px::from_e8(price),
                    qty: Qty::from_e8(size),
                    fee: Usd::from_e8(fee),
                }),
            }),
        }
    }
    let mut rows = Vec::new();
    let summary = summarize_with_intervals(
        SYNTH,
        &quotes,
        &reports,
        AccountInterval::from_millis(width).expect("whole intervals per day"),
        |row| {
            rows.push(*row);
            Ok(())
        },
    )
    .expect("generated account intervals");
    assert_eq!(
        summary,
        summarize(SYNTH, &quotes, &reports).expect("summary alone")
    );
    rows
}

#[test]
fn every_interval_matches_independent_post_step_balances() {
    for seed in 0..200 {
        let width = [1, 10, 1_000, 60_000, 86_400_000][seed % 5];
        let mut steps = generate(seed as u64, width);
        let rows = account_rows(&steps, width);
        steps.sort_by_key(|step| (step.time, matches!(step.entry, Entry::Fill { .. })));
        let mut model = Account::default();
        let mut groups = BTreeMap::new();
        for step in steps {
            model = model.after(step).unwrap();
            let start = step.time - step.time.rem_euclid(width);
            groups
                .entry(start)
                .or_insert_with(Vec::new)
                .push((step.entry, model));
        }
        assert_eq!(rows.len(), groups.len(), "seed {seed}");
        for (row, (start, group)) in rows.iter().zip(groups) {
            let end = group.last().unwrap().1;
            let mut fills = 0;
            let mut bought = 0;
            let mut sold = 0;
            for (entry, _) in &group {
                if let Entry::Fill { side, size, .. } = entry {
                    fills += 1;
                    match side {
                        Side::Buy => bought += size,
                        Side::Sell => sold += size,
                    }
                }
            }
            let positions = group.iter().map(|(_, state)| state.position);
            let net = |state: &Account| state.profit().ok().map(|(_, value)| Usd::from_e8(value));
            let profits = group.iter().filter_map(|(_, state)| net(state));
            assert_eq!(row.interval_start_ms, start);
            assert_eq!(row.marks, group.len() - fills);
            assert_eq!(row.fills, fills);
            assert_eq!(row.bought_qty.as_e8(), bought);
            assert_eq!(row.sold_qty.as_e8(), sold);
            assert_eq!(
                row.ledger.mark().map(Px::as_e8),
                end.mark.map(|(price, _)| price)
            );
            assert_eq!(row.ledger.position().as_e8(), end.position);
            assert_eq!(row.low_position.as_e8(), positions.clone().min().unwrap());
            assert_eq!(row.high_position.as_e8(), positions.max().unwrap());
            assert_eq!(row.ledger.cash().as_e8(), end.cash);
            assert_eq!(row.ledger.fees().as_e8(), end.fees);
            assert_eq!(row.net, net(&end));
            assert_eq!(row.low_net, profits.clone().min());
            assert_eq!(row.high_net, profits.max());
        }
    }
}
