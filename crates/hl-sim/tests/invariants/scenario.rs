use std::time::Duration;

use hl_rules::{RuleBook, RuleHistory, RuleVersion};
use hl_sim::SimConfig;
use hl_types::{
    Bbo, ClientOrderId, FeeRate, InstrumentId, L2Snapshot, Level, MarketEvent, MarketEventKind,
    OrderAction, OrderSpec, Px, Qty, Side, TimeInForce, Timestamp, Trade, TradeId, Usd,
};

const INSTRUMENTS: [u32; 2] = [12, 34];
const RULE_CHANGE: i64 = 16;
const MILLI: i64 = 100_000; // One thousandth in the fixed-point types' raw units.

/// Absolute nanoseconds survive deletion of earlier steps during shrinking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub at: i64,
    pub op: Op,
}

/// Prices and quantities are in thousandths. Debug output is a Rust expression
/// with the operation, side and time-in-force variants in scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Place {
        instrument: u32,
        id: u64,
        side: Side,
        px: i64,
        qty: i64,
        tif: TimeInForce,
        reduce_only: bool,
    },
    Modify {
        instrument: u32,
        id: u64,
        px: i64,
        qty: i64,
    },
    Cancel {
        instrument: u32,
        id: u64,
    },
    CancelAll(Option<u32>),
    Bbo {
        instrument: u32,
        exch: i64,
        bid: Option<i64>,
        ask: Option<i64>,
    },
    Snapshot {
        instrument: u32,
        exch: i64,
        bid: i64,
        ask: i64,
    },
    Trade {
        instrument: u32,
        exch: i64,
        side: Side,
        px: i64,
        qty: i64,
    },
    Gap {
        instrument: u32,
    },
    Advance,
}

impl Step {
    pub fn now(self) -> Timestamp {
        Timestamp::from_nanos(self.at)
    }

    pub fn action(self) -> Option<OrderAction> {
        let cloid = |id| ClientOrderId::from_u128(u128::from(id));
        Some(match self.op {
            Op::Place {
                instrument,
                id,
                side,
                px,
                qty,
                tif,
                reduce_only,
            } => OrderAction::Place {
                cloid: cloid(id),
                order: OrderSpec {
                    instrument: InstrumentId::new(instrument),
                    side,
                    px: Px::from_e8(px * MILLI),
                    qty: Qty::from_e8(qty * MILLI),
                    tif,
                    reduce_only,
                },
            },
            Op::Modify {
                instrument,
                id,
                px,
                qty,
            } => OrderAction::Modify {
                instrument: InstrumentId::new(instrument),
                cloid: cloid(id),
                px: Px::from_e8(px * MILLI),
                qty: Qty::from_e8(qty * MILLI),
            },
            Op::Cancel { instrument, id } => OrderAction::Cancel {
                instrument: InstrumentId::new(instrument),
                cloid: cloid(id),
            },
            Op::CancelAll(instrument) => OrderAction::CancelAll {
                instrument: instrument.map(InstrumentId::new),
            },
            _ => return None,
        })
    }

    pub fn event(self) -> Option<MarketEvent> {
        let level = |px| Level {
            px: Px::from_e8(px * MILLI),
            qty: Qty::from_e8(1_000 * MILLI),
            orders: 1,
        };
        let (instrument, exch, kind) = match self.op {
            Op::Bbo {
                instrument,
                exch,
                bid,
                ask,
            } => (
                instrument,
                exch,
                MarketEventKind::Bbo(Bbo {
                    bid: bid.map(level),
                    ask: ask.map(level),
                }),
            ),
            Op::Snapshot {
                instrument,
                exch,
                bid,
                ask,
            } => (
                instrument,
                exch,
                MarketEventKind::L2Snapshot(L2Snapshot {
                    bids: vec![level(bid)],
                    asks: vec![level(ask)],
                }),
            ),
            Op::Trade {
                instrument,
                exch,
                side,
                px,
                qty,
            } => (
                instrument,
                exch,
                MarketEventKind::Trade(Trade {
                    tid: TradeId(self.at as u64),
                    aggressor: side,
                    px: Px::from_e8(px * MILLI),
                    qty: Qty::from_e8(qty * MILLI),
                }),
            ),
            Op::Gap { instrument } => (instrument, self.at, MarketEventKind::FeedGap),
            _ => return None,
        };
        Some(MarketEvent {
            instrument: InstrumentId::new(instrument),
            ts_exch: Timestamp::from_nanos(exch),
            ts_local: self.now(),
            kind,
        })
    }
}

fn order_latency(seed: u64) -> u64 {
    if seed & 2 == 0 { 0 } else { 7 }
}

pub fn configuration(seed: u64) -> (SimConfig, Option<RuleBook>) {
    let config = SimConfig {
        order_latency: Duration::from_nanos(order_latency(seed)),
        report_latency: Duration::from_nanos(if seed & 4 == 0 { 0 } else { 11 }),
        maker_fee: FeeRate::from_e8([-12_345, 0, 23_456][(seed % 3) as usize])
            .expect("synthetic rates are below one in magnitude"),
        min_order_notional: Usd::from_e8(10_000 * MILLI),
    };
    let rules = (seed & 1 != 0).then(|| {
        let mut book = RuleBook::new();
        for (instrument, before, after) in [(INSTRUMENTS[0], 2, 3), (INSTRUMENTS[1], 3, 1)] {
            let history = RuleHistory::new(vec![
                RuleVersion::new(Timestamp::EPOCH, before, 70)
                    .expect("valid opening size precision"),
                RuleVersion::new(Timestamp::from_nanos(RULE_CHANGE), after, 71)
                    .expect("valid replacement size precision"),
            ])
            .expect("the rule change follows the opening version");
            book.insert(InstrumentId::new(instrument), history)
                .expect("distinct synthetic instrument ids");
        }
        book
    });
    (config, rules)
}

struct Generator(u64);

impl Generator {
    // SplitMix64, with explicit wrapping so all seeds give the same stream
    // in debug and release builds.
    fn below(&mut self, bound: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % bound
    }

    fn pick<T: Copy>(&mut self, values: &[T]) -> T {
        values[self.below(values.len() as u64) as usize]
    }

    fn side(&mut self) -> Side {
        self.pick(&[Side::Buy, Side::Sell])
    }

    fn limit(&mut self) -> i64 {
        match self.below(16) {
            0 => self.pick(&[-1_000, 0]),
            1 => 100_001, // Six significant figures.
            _ => self.pick(&[98_000, 99_000, 100_000, 101_000, 102_000]),
        }
    }

    fn size(&mut self) -> i64 {
        self.pick(&[
            -100, 0, 10, 100, 250, 500, 1_000, 1_000, 1_001, 2_000, 3_000, 4_000,
        ])
    }

    // Recent placements are often still live. Older placements exercise
    // finished orders; IDs above the fresh range have never been submitted.
    fn target(&mut self, next_id: u64) -> u64 {
        match self.below(8) {
            0 => (1 << 40) + self.below(16),
            1 => self.below(next_id),
            _ => next_id - 1 - self.below(next_id.min(5)),
        }
    }

    fn operation(&mut self, at: i64, next_id: &mut u64) -> Op {
        let instrument_of = |id: u64| INSTRUMENTS[((id / 3) % 2) as usize];
        let instrument = self.pick(&INSTRUMENTS);
        let exch = at - self.pick(&[0, 0, 0, 1, 2, 5, 12]);
        match self.below(32) {
            0..=8 => {
                let id = if self.below(8) == 0 {
                    self.below(*next_id)
                } else {
                    let id = *next_id;
                    *next_id += 1;
                    id
                };
                Op::Place {
                    instrument: instrument_of(id),
                    id,
                    side: self.side(),
                    px: self.limit(),
                    qty: self.size(),
                    tif: match self.below(12) {
                        0 => TimeInForce::Ioc,
                        1 => TimeInForce::Gtc,
                        _ => TimeInForce::Alo,
                    },
                    reduce_only: self.below(10) == 0,
                }
            }
            9..=13 => {
                let id = self.target(*next_id);
                Op::Modify {
                    instrument: instrument_of(id),
                    id,
                    px: self.limit(),
                    qty: self.size(),
                }
            }
            14..=16 => {
                let id = self.target(*next_id);
                Op::Cancel {
                    instrument: instrument_of(id),
                    id,
                }
            }
            17 => Op::CancelAll(self.pick(&[Some(instrument), None])),
            18..=22 => {
                let bid = self.pick(&[97_000, 98_000, 99_000, 100_000]);
                let ask = bid + self.pick(&[1_000, 2_000, 3_000]);
                Op::Bbo {
                    instrument,
                    exch,
                    bid: (self.below(10) != 0).then_some(bid),
                    ask: (self.below(10) != 0).then_some(ask),
                }
            }
            23..=28 => Op::Trade {
                instrument,
                exch,
                side: self.side(),
                px: self.pick(&[97_000, 98_000, 99_000, 100_000, 101_000, 102_000, 103_000]),
                qty: self.pick(&[100, 250, 500, 1_000, 3_000, 5_000]),
            },
            29 => Op::Gap { instrument },
            30 => Op::Snapshot {
                instrument,
                exch,
                bid: self.pick(&[97_000, 99_000, 101_000]),
                ask: self.pick(&[98_000, 100_000, 102_000]),
            },
            _ => Op::Advance,
        }
    }
}

pub fn generate(seed: u64, count: usize) -> Vec<Step> {
    let mut steps = Vec::with_capacity(count);
    let side = if seed & 16 == 0 {
        Side::Buy
    } else {
        Side::Sell
    };
    // RFC 0009 D7. One proof covers effect times just before, at and after
    // the rule change. With positive latency all three are submitted before it.
    for id in 0..3 {
        steps.push(Step {
            at: RULE_CHANGE - order_latency(seed) as i64 + id as i64 - 1,
            op: Op::Place {
                instrument: INSTRUMENTS[0],
                id,
                side,
                px: 100_000,
                qty: 1_001,
                tif: TimeInForce::Alo,
                reduce_only: false,
            },
        });
    }
    let mut at = RULE_CHANGE + 2;
    steps.push(Step {
        at,
        op: Op::Bbo {
            instrument: INSTRUMENTS[0],
            exch: at,
            bid: Some(99_000),
            ask: Some(101_000),
        },
    });
    let mut rng = Generator(seed);
    if seed & 8 != 0 {
        // Move the middle order to a worse price, then back to the shared
        // level. Short prints expose price priority and the tie after a modify.
        let worse = 100_000 - side.sign() * 1_000;
        for (px, print_qty) in [(worse, rng.pick(&[500, 1_500])), (100_000, 1_000)] {
            at += 1;
            steps.push(Step {
                at,
                op: Op::Modify {
                    instrument: INSTRUMENTS[0],
                    id: 1,
                    px,
                    qty: 2_000,
                },
            });
            at += order_latency(seed) as i64 + 1;
            steps.push(Step {
                at,
                op: Op::Trade {
                    instrument: INSTRUMENTS[0],
                    exch: at,
                    side: side.opposite(),
                    px: 100_000 - side.sign() * 2_000,
                    qty: print_qty,
                },
            });
        }
    }
    steps.truncate(count);
    let mut next_id = 3;
    while steps.len() < count {
        at += rng.pick(&[1, 1, 2, 3, 5, 9]);
        steps.push(Step {
            at,
            op: rng.operation(at, &mut next_id),
        });
    }
    steps
}

#[test]
fn generated_orders_straddle_the_rule_change() {
    use hl_gateway::OrderGateway;
    use hl_sim::SimGateway;
    use hl_types::{OrderEventKind, RejectReason};

    let seed = 3; // Dated rules, seven nanoseconds of order latency, immediate reports.
    let (config, rules) = configuration(seed);
    let mut sim = SimGateway::with_rules(config, rules.unwrap());
    let steps = generate(seed, 4);
    for step in &steps[..3] {
        assert!(step.at < RULE_CHANGE);
        sim.submit(step.now(), &[step.action().unwrap()]);
    }
    sim.on_market_event(&steps[3].event().unwrap()).unwrap();
    let mut reports = Vec::new();
    sim.poll_events(steps[3].now(), &mut reports);
    // RFC 0009 D7. The old size grid rejects 1.001. The inclusive new
    // version accepts it at the boundary and one nanosecond later.
    assert!(matches!(reports.as_slice(), [first, second, third]
        if first.kind == OrderEventKind::Rejected { reason: RejectReason::InvalidOrder }
            && matches!(second.kind, OrderEventKind::Accepted { .. })
            && matches!(third.kind, OrderEventKind::Accepted { .. })));
}
