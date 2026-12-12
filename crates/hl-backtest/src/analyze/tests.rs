use hl_types::{Bbo, InstrumentId, Level, MarketEvent, MarketEventKind, Qty, SCALE, Timestamp};
use serde_json::{Value, json};

use super::{Window, metrics, orders::Orders};

const INSTRUMENT: InstrumentId = InstrumentId::new(1);
const HORIZONS: [i64; 8] = [-5, -2, -1, 0, 1, 3, 5, 10];

#[test]
fn ratios_round_only_after_division() {
    use super::ratio;

    assert_eq!(ratio(1, 0), None);
    assert_eq!(ratio(1, 2_000_000).as_deref(), Some("0.000001"));
    assert_eq!(ratio(-1, 2_000_000).as_deref(), Some("-0.000001"));
    assert_eq!(ratio(-1, 3_000_000).as_deref(), Some("0.000000"));
    assert_eq!(ratio(1_999_999, 2_000_000).as_deref(), Some("1.000000"));
}

fn quote(time: i64, mid: i64) -> MarketEvent {
    let level = |price| {
        Some(Level {
            px: hl_types::Px::from_e8(price * SCALE),
            qty: Qty::from_e8(SCALE),
            orders: 1,
        })
    };
    MarketEvent {
        instrument: INSTRUMENT,
        ts_local: Timestamp::from_millis(10),
        ts_exch: Timestamp::from_millis(time),
        kind: MarketEventKind::Bbo(Bbo {
            bid: level(mid - 1),
            ask: if mid == 0 { None } else { level(mid + 1) },
        }),
    }
}

fn measure(quotes: &[(i64, i64)], mut rows: Vec<Value>) -> (Value, Vec<Vec<String>>) {
    let events: Vec<_> = quotes.iter().map(|&(time, mid)| quote(time, mid)).collect();
    let mut orders = Orders::default();
    rows.sort_by_key(|row| row["ts_local_ns"].as_str().unwrap().parse::<i64>().unwrap());
    for (seq, mut row) in rows.into_iter().enumerate() {
        row["seq"] = json!(seq.to_string());
        orders.observe(&row).unwrap();
    }
    let window = Window {
        first: 0,
        last: 10_000_000,
        open: false,
    };
    let account = metrics::value(INSTRUMENT, &events, &orders.fills).unwrap();
    let mut csv = Vec::new();
    let mut result = account
        .write_fills(&orders, window, &HORIZONS, &mut csv)
        .unwrap();
    orders.add_metrics(&account.quotes, window, &mut result);
    let cells = String::from_utf8(csv)
        .unwrap()
        .lines()
        .skip(1)
        .map(|line| line.split(',').map(String::from).collect())
        .collect();
    (result, cells)
}

#[test]
fn before_the_first_mark_only_flat_inventory_has_a_net() {
    let mut rows = Vec::new();
    for (id, side, price) in [(1, "buy", "99"), (2, "sell", "101")] {
        let cloid = format!("0x{id:032x}");
        let time = (id * 1_000_000).to_string();
        rows.push(json!({"kind":"action","variant":"place","ts_local_ns":"0",
                        "cloid":cloid,"side":side,"px":price,"qty":"1"}));
        rows.push(
            json!({"kind":"report","variant":"accepted","ts_local_ns":"0",
                        "ts_exch_ns":"0","cloid":cloid}),
        );
        rows.push(
            json!({"kind":"report","variant":"filled","ts_local_ns":time,
                        "ts_exch_ns":time,"instrument":"1","cloid":cloid,"side":side,
                        "tid":id.to_string(),"oid":id.to_string(),"px":price,
                        "qty":"1","liquidity":"maker","fee":"-0.00000001"}),
        );
    }
    let (prefix, fills) = measure(&[(0, 0)], rows[..3].to_vec());
    assert_eq!(prefix["activity"]["max_abs_position"], "1");
    assert_eq!(prefix["activity"]["fills"], 1);
    assert!(prefix["activity"]["net_bps"].is_null());
    assert!(prefix["orders"]["at_best_share"].is_null());
    assert_eq!(
        prefix["profit"],
        json!({"spread":"0", "price_move":null, "fees":"-0.00000001", "net":null})
    );
    assert!(fills[0][20..].iter().all(String::is_empty));
    let (result, fills) = measure(&[(0, 0)], rows);
    assert_eq!(
        result["profit"],
        json!({
            "spread":"0", "price_move":"2", "fees":"-0.00000002", "net":"2.00000002"
        })
    );
    for side in ["buy", "sell"] {
        assert_eq!(
            result[side]["profit"],
            json!({"spread":"0","fees":"-0.00000001"})
        );
    }
    assert_eq!(fills[1].last().unwrap(), "2.00000002");
}

#[test]
fn at_best_includes_orders_inside_the_spread_on_either_side() {
    for (side, price, expected) in [
        ("buy", "98", "0.000000"),
        ("buy", "99", "1.000000"),
        ("buy", "100", "1.000000"),
        ("sell", "100", "1.000000"),
        ("sell", "101", "1.000000"),
        ("sell", "102", "0.000000"),
    ] {
        let cloid = "0x00000000000000000000000000000001";
        let rows = vec![
            json!({"kind":"action","variant":"place","cloid":cloid,"side":side,
                   "ts_local_ns":"0","px":price,"qty":"1"}),
            json!({"kind":"report","variant":"accepted","cloid":cloid,
                   "ts_local_ns":"2000000","ts_exch_ns":"1000000"}),
        ];
        let (result, _) = measure(&[(1, 100)], rows);
        assert_eq!(
            result["orders"]["at_best_share"], expected,
            "{side} {price}"
        );
    }
}

#[test]
fn generated_fills_match_direct_revaluation_and_per_millisecond_coverage() {
    for seed in 0_i64..48 {
        let mut quotes = vec![(0, 0), (5, 104), (3, 100), (4, 0), (8, 102)];
        let mut requests = vec![
            ("buy", 99, 1, Some(7), 4, vec![(2, 1), (5, 1)]),
            ("sell", 105, 4, None, 2, vec![(5, 1)]),
        ];
        if seed != 0 {
            for index in 0..5 {
                quotes.push((3 + (seed * (index + 1)) % 7, 90 + (seed + 3 * index) % 20));
            }
            let start = seed % 6;
            let qty = seed % 3 + 1;
            let side = if seed % 2 == 0 { "buy" } else { "sell" };
            requests.push((
                side,
                95 + seed % 11,
                start,
                Some(start + 3),
                qty,
                vec![(start + 3, qty)],
            ));
        }
        let mut rows = Vec::new();
        let mut expected = Vec::new();
        let mut coverage = [[false; 10]; 2];
        let ns = |ms: i64| (ms * 1_000_000).to_string();
        for (index, (side, price, start, end, qty, fills)) in requests.into_iter().enumerate() {
            let cloid = format!("0x{index:032x}");
            coverage[usize::from(side == "sell")][start as usize..end.unwrap_or(10) as usize]
                .fill(true);
            rows.push(
                json!({"kind":"action","variant":"place","cloid":cloid,"side":side,
                "ts_local_ns":ns(start),"px":price.to_string(),"qty":qty.to_string()}),
            );
            rows.push(json!({"kind":"report","variant":"accepted","cloid":cloid,
                "ts_local_ns":ns(start),"ts_exch_ns":ns(start)}));
            for (time, size) in fills {
                let delivery = if index == 0 && time == 2 && seed % 2 == 1 {
                    6
                } else {
                    time
                };
                expected.push((
                    delivery,
                    time,
                    price,
                    if side == "buy" { size } else { -size },
                ));
                rows.push(json!({"kind":"report","variant":"filled","cloid":cloid,
                    "ts_local_ns":ns(delivery),"ts_exch_ns":ns(time),
                    "side":side,"px":price.to_string(),"qty":size.to_string(),"fee":"0",
                    "instrument":"1","tid":time.to_string(),"oid":index.to_string(),"liquidity":"maker"}));
            }
            if index == 0 {
                rows.push(json!({"kind":"report","variant":"canceled","cloid":cloid,
                    "ts_local_ns":ns(7),"ts_exch_ns":ns(7)}));
            }
        }
        expected.sort_by_key(|fill| fill.0);
        let (result, cells) = measure(&quotes, rows);
        assert_eq!(cells.len(), expected.len());
        let lookup = |target| {
            quotes
                .iter()
                .filter(|&&(time, mid)| mid != 0 && time <= target && target <= 10)
                .max_by_key(|&&(time, _)| time)
                .map(|&(_, mid)| mid)
        };
        let mut spread = 0;
        let mut movement = 0;
        let mut covered = [(0, 0, 0); HORIZONS.len()];
        let mut position = 0;
        let mut cash = 0;
        for (row, (delivery, time, price, signed)) in cells.iter().zip(expected) {
            position += signed;
            cash -= price * signed;
            assert_eq!(row[2], ns(delivery));
            assert_eq!(row[3], ns(time));
            assert_eq!(row[14], position.to_string());
            assert_eq!(row[15], cash.to_string());
            let before = lookup(time - 1);
            let amount = before.map(|mid| signed * (mid - price));
            let text = |value: Option<i64>| value.map(|num| num.to_string()).unwrap_or_default();
            assert_eq!(row[20], text(before));
            assert_eq!(row[21], text(amount));
            spread += amount.unwrap_or(0);
            movement += signed * (lookup(10).unwrap() - before.unwrap_or(price));
            for (column, offset) in HORIZONS.iter().enumerate() {
                let mid = lookup(time + offset);
                assert_eq!(row[22 + column], text(mid));
                if let Some(mid) = mid {
                    let (count, gain, turnover) = &mut covered[column];
                    *count += 1;
                    *gain += signed * (mid - price);
                    *turnover += signed.abs() * price;
                }
            }
        }
        assert_eq!(result["profit"]["spread"], spread.to_string());
        assert_eq!(result["profit"]["price_move"], movement.to_string());
        for (column, (count, gain, turnover)) in covered.into_iter().enumerate() {
            let markout = &result["markouts"][column];
            assert_eq!(markout["fills"], count);
            if count == 0 {
                assert!(markout["return_bps"].is_null());
            } else {
                let rounded: i64 = markout["return_bps"]
                    .as_str()
                    .unwrap()
                    .replace('.', "")
                    .parse()
                    .unwrap();
                assert!((rounded * turnover - gain * 10_000_000_000).abs() * 2 <= turnover);
            }
        }
        let [buy, sell] = coverage;
        for (key, mask) in [
            ("buy_share", buy),
            ("sell_share", sell),
            (
                "both_share",
                std::array::from_fn(|index| buy[index] && sell[index]),
            ),
        ] {
            let tenths = mask.iter().filter(|&&live| live).count();
            assert_eq!(
                result["quoting"][key],
                format!("{}.{:01}00000", tenths / 10, tenths % 10)
            );
        }
        if seed == 0 {
            assert_eq!(
                result["profit"],
                json!({"spread":"6","price_move":"3","fees":"0","net":"9"})
            );
            assert_eq!(result["activity"]["net_bps"], "297.029703");
            for (side, spread, fills, qty, turnover, bps) in [
                ("buy", "1", 2, "2", "198", "505.050505"),
                ("sell", "5", 1, "1", "105", "95.238095"),
            ] {
                assert_eq!(result[side]["profit"], json!({"spread":spread,"fees":"0"}));
                assert_eq!(
                    result[side]["activity"],
                    json!({"fills":fills,"qty":qty,"turnover":turnover})
                );
                assert_eq!(result[side]["markouts"][3]["return_bps"], bps);
            }
            assert_eq!(result["markouts"][3]["return_bps"], "294.117647");
            assert_eq!(result["orders"]["life_ns"]["count"], 1);
            assert_eq!(result["orders"]["life_ns"]["p50"], "6000000");
            assert_eq!(
                cells
                    .iter()
                    .map(|row| row.last().unwrap().as_str())
                    .collect::<Vec<_>>(),
                ["", "10", "11"]
            );
        }
    }
}
