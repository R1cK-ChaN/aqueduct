//! The L2 queue model under the receipt-order timing (RFC 0007 D2, D3, D5,
//! D7 and D13). Each block delivers its `l2` update before its trades
//! (HL-123), so most fixtures feed depth, then prints, then a later input.

use hl_types::{L2Diff, L2Snapshot};

use super::*;

fn level(price: &str, size: &str) -> Level {
    Level {
        px: px(price),
        qty: qty(size),
        orders: 0,
    }
}

fn queue_sim() -> SimGateway {
    sim(0, 0).with_queue(QueueSettings::F0)
}

fn with_share(share: &str) -> SimGateway {
    sim(0, 0).with_queue(QueueSettings {
        jump_share: JumpShare::parse(share).unwrap(),
        ..QueueSettings::F0
    })
}

fn snapshot(at_ms: i64, bids: &[(&str, &str)], asks: &[(&str, &str)]) -> MarketEvent {
    let side = |levels: &[(&str, &str)]| {
        levels
            .iter()
            .map(|&(price, size)| level(price, size))
            .collect()
    };
    MarketEvent {
        instrument: MON,
        ts_exch: ms(at_ms),
        ts_local: ms(at_ms),
        kind: MarketEventKind::L2Snapshot(L2Snapshot {
            bids: side(bids),
            asks: side(asks),
        }),
    }
}

/// Sets one level's size, as an `l2` diff does for a changed price.
fn set(at_ms: i64, side: Side, price: &str, size: &str) -> MarketEvent {
    let changed = vec![level(price, size)];
    let diff = match side {
        Side::Buy => L2Diff {
            set_bids: changed,
            ..L2Diff::default()
        },
        Side::Sell => L2Diff {
            set_asks: changed,
            ..L2Diff::default()
        },
    };
    MarketEvent {
        instrument: MON,
        ts_exch: ms(at_ms),
        ts_local: ms(at_ms),
        kind: MarketEventKind::L2Diff(diff),
    }
}

fn gap(at_ms: i64) -> MarketEvent {
    MarketEvent {
        instrument: MON,
        ts_exch: ms(at_ms),
        ts_local: ms(at_ms),
        kind: MarketEventKind::FeedGap,
    }
}

fn feed(sim: &mut SimGateway, events: &[MarketEvent]) {
    for event in events {
        sim.on_market_event(event).unwrap();
    }
}

/// The external quantity ahead of our order `seq`.
fn ahead(sim: &SimGateway, seq: u64) -> Option<Qty> {
    let order = sim
        .resting
        .iter()
        .find(|order| order.cloid == cloid(seq))
        .expect("order is resting");
    order.queue.ahead
}

fn filled(sim: &mut SimGateway, at_ms: i64) -> Vec<(u64, Qty)> {
    poll(sim, at_ms)
        .into_iter()
        .filter_map(|event| match event.kind {
            OrderEventKind::Filled(fill) => Some((event.cloid.seq(), fill.qty)),
            _ => None,
        })
        .collect()
}

/// A book with bid 100 x 50 and ask 101 x `ask_size`, at exchange time 1 s,
/// with our sell for 20 at 101 placed at 1 s and accepted.
fn resting_ask(sim: &mut SimGateway, ask_size: &str) {
    feed(
        sim,
        &[
            bbo(1_000, "100", "101"),
            snapshot(1_000, &[("100", "50")], &[("101", ask_size), ("102", "5")]),
        ],
    );
    sim.submit(ms(1_000), &[place(0, Side::Sell, "101", "20")]);
    feed(sim, &[bbo(1_001, "100", "101")]);
    assert_eq!(kinds(sim, 1_001), [(0, accepted(1))]);
}

/// The worked example in RFC 0007 D4, `back` column.
#[test]
fn back_placement_follows_the_rfc_worked_example() {
    let mut sim = queue_sim();
    resting_ask(&mut sim, "200");
    assert_eq!(ahead(&sim, 0), Some(qty("200")));

    // 100 join after the 400 ms window, behind us.
    feed(
        &mut sim,
        &[
            set(1_500, Side::Sell, "101", "300"),
            bbo(1_501, "100", "101"),
        ],
    );
    assert_eq!(ahead(&sim, 0), Some(qty("200")));

    // A buy trades 150. The block's depth arrives before its trade.
    feed(
        &mut sim,
        &[
            set(1_600, Side::Sell, "101", "150"),
            trade(1_600, "101", "150", Side::Buy),
            bbo(1_601, "100", "101"),
        ],
    );
    assert_eq!(ahead(&sim, 0), Some(qty("50")));

    // 60 disappear with no trade. With back placement only the cap applies.
    feed(
        &mut sim,
        &[
            set(1_700, Side::Sell, "101", "90"),
            bbo(1_701, "100", "101"),
        ],
    );
    assert_eq!(ahead(&sim, 0), Some(qty("50")));

    feed(
        &mut sim,
        &[
            set(1_800, Side::Sell, "101", "45"),
            trade(1_800, "101", "45", Side::Buy),
            bbo(1_801, "100", "101"),
        ],
    );
    assert_eq!(ahead(&sim, 0), Some(qty("5")));
    assert!(filled(&mut sim, 1_801).is_empty());

    // The next buy of 10 exhausts the 5 ahead and fills 5 of our 20.
    feed(&mut sim, &[trade(1_900, "101", "10", Side::Buy)]);
    assert_eq!(filled(&mut sim, 1_900), [(0, qty("5"))]);
    assert_eq!(ahead(&sim, 0), Some(Qty::ZERO));
    assert_eq!(
        sim.queue_counts(),
        QueueCounts {
            at_price_fills: 1,
            ..QueueCounts::default()
        }
    );
}

#[test]
fn exhausting_the_quantity_ahead_exactly_fills_nothing() {
    let mut sim = queue_sim();
    resting_ask(&mut sim, "30");
    feed(&mut sim, &[trade(1_100, "101", "30", Side::Buy)]);
    assert!(filled(&mut sim, 1_100).is_empty());
    assert_eq!(ahead(&sim, 0), Some(Qty::ZERO));
    // A sell print at our ask price is not against our side.
    feed(&mut sim, &[trade(1_200, "101", "30", Side::Sell)]);
    assert!(filled(&mut sim, 1_200).is_empty());
    feed(&mut sim, &[trade(1_300, "101", "50", Side::Buy)]);
    assert_eq!(filled(&mut sim, 1_300), [(0, qty("20"))]);
    assert_eq!(sim.resting.len(), 0);
}

/// Depth reflects its block's trades, which usually arrive after it. A
/// premature reconciliation would read the print as a cancellation, cap the
/// estimate at the new size, then subtract the print again.
#[test]
fn an_observation_waits_for_the_trades_of_its_block() {
    let mut sim = queue_sim();
    resting_ask(&mut sim, "100");
    feed(
        &mut sim,
        &[
            set(1_100, Side::Sell, "101", "60"),
            trade(1_100, "101", "40", Side::Buy),
        ],
    );
    assert_eq!(ahead(&sim, 0), Some(qty("60")));
    feed(&mut sim, &[bbo(1_101, "100", "101")]);
    assert_eq!(ahead(&sim, 0), Some(qty("60")));
    // The block's residual is zero: nothing joined and nothing left.
    let order = sim.resting[0];
    assert_eq!(
        (order.queue.displayed, order.queue.pending),
        (qty("60"), None)
    );
}

#[test]
fn prints_already_in_the_seeding_observation_are_not_counted_twice() {
    let mut sim = queue_sim();
    feed(
        &mut sim,
        &[snapshot(900, &[("100", "50")], &[("101", "100")])],
    );
    sim.submit(ms(950), &[place(0, Side::Sell, "101", "20")]);
    // Here the block's depth arrives before the BBO that proves the order
    // (HL-123 counts such blocks). It already shows the 40 that the block's
    // trade removed, so the order is seeded behind 60.
    feed(
        &mut sim,
        &[
            set(1_000, Side::Sell, "101", "60"),
            bbo(1_000, "100", "101"),
        ],
    );
    assert_eq!(kinds(&mut sim, 1_000), [(0, accepted(1))]);
    assert_eq!(ahead(&sim, 0), Some(qty("60")));
    feed(&mut sim, &[trade(1_000, "101", "40", Side::Buy)]);
    assert_eq!(ahead(&sim, 0), Some(qty("60")));
    assert!(filled(&mut sim, 1_000).is_empty());
    assert_eq!(sim.queue_counts().prints_already_observed, 1);
}

#[test]
fn young_additions_join_ahead_by_the_jump_share() {
    for (share, expected) in [("1", "130"), ("0.5", "115"), ("0", "100")] {
        let mut sim = with_share(share);
        resting_ask(&mut sim, "100");
        // 30 more appear at 1.3 s, 300 ms after placement.
        feed(
            &mut sim,
            &[
                set(1_300, Side::Sell, "101", "130"),
                bbo(1_301, "100", "101"),
            ],
        );
        assert_eq!(ahead(&sim, 0), Some(qty(expected)), "share {share}");
    }
}

#[test]
fn the_jump_window_ends_at_400_ms() {
    for (at_ms, expected) in [(1_399, "130"), (1_400, "100")] {
        let mut sim = queue_sim();
        resting_ask(&mut sim, "100");
        feed(
            &mut sim,
            &[
                set(at_ms, Side::Sell, "101", "130"),
                bbo(at_ms + 1, "100", "101"),
            ],
        );
        assert_eq!(ahead(&sim, 0), Some(qty(expected)), "at {at_ms} ms");
    }
}

#[test]
fn additions_before_the_effect_time_are_ahead_even_with_zero_share() {
    let mut sim = sim(200, 0).with_queue(QueueSettings {
        jump_share: JumpShare::ZERO,
        ..QueueSettings::F0
    });
    feed(
        &mut sim,
        &[
            bbo(1_000, "100", "101"),
            snapshot(1_000, &[("100", "50")], &[("101", "100")]),
        ],
    );
    // The order takes effect at 1.2 s and is seeded from the book at 1 s.
    sim.submit(ms(1_000), &[place(0, Side::Sell, "101", "20")]);
    feed(&mut sim, &[bbo(1_201, "100", "101")]);
    assert_eq!(kinds(&mut sim, 1_201), [(0, accepted(1))]);
    // Block 1.1 s, before the order existed, added 25. They are ahead of it.
    feed(
        &mut sim,
        &[
            set(1_100, Side::Sell, "101", "125"),
            bbo(1_202, "100", "101"),
        ],
    );
    assert_eq!(ahead(&sim, 0), Some(qty("125")));
}

#[test]
fn a_price_change_or_size_increase_resets_priority_and_a_reduction_keeps_it() {
    let mut sim = queue_sim();
    resting_ask(&mut sim, "100");
    feed(&mut sim, &[trade(1_100, "101", "60", Side::Buy)]);
    assert_eq!(ahead(&sim, 0), Some(qty("40")));

    // Same-price reduction keeps the place.
    let modify = |price: &str, size: &str| OrderAction::Modify {
        instrument: MON,
        cloid: cloid(0),
        px: px(price),
        qty: qty(size),
    };
    sim.submit(ms(1_200), &[modify("101", "10")]);
    feed(&mut sim, &[bbo(1_201, "100", "101")]);
    assert_eq!(ahead(&sim, 0), Some(qty("40")));

    // A larger size rejoins the back of the 100 the book still displays.
    sim.submit(ms(1_300), &[modify("101", "15")]);
    feed(&mut sim, &[bbo(1_301, "100", "101")]);
    assert_eq!(ahead(&sim, 0), Some(qty("100")));

    // A price change joins the back of the target level.
    sim.submit(ms(1_400), &[modify("102", "15")]);
    feed(&mut sim, &[bbo(1_401, "100", "101")]);
    assert_eq!(ahead(&sim, 0), Some(qty("5")));
    // Placement, then two resets.
    assert_eq!(sim.resting[0].priority, 3);
}

#[test]
fn our_orders_at_one_price_share_a_print_in_priority_order() {
    let mut sim = queue_sim();
    resting_ask(&mut sim, "10");
    // 30 join at 1.5 s, after the first order's window, then our second order.
    feed(
        &mut sim,
        &[
            set(1_500, Side::Sell, "101", "40"),
            bbo(1_501, "100", "101"),
        ],
    );
    sim.submit(ms(1_501), &[place(1, Side::Sell, "101", "20")]);
    feed(&mut sim, &[bbo(1_502, "100", "101")]);
    assert_eq!(kinds(&mut sim, 1_502), [(1, accepted(2))]);
    assert_eq!(
        (ahead(&sim, 0), ahead(&sim, 1)),
        (Some(qty("10")), Some(qty("40")))
    );

    // 10 external, our 20, 30 external, then 5 of our second order.
    feed(&mut sim, &[trade(1_600, "101", "65", Side::Buy)]);
    assert_eq!(filled(&mut sim, 1_600), [(0, qty("20")), (1, qty("5"))]);
    assert_eq!(ahead(&sim, 1), Some(Qty::ZERO));
}

#[test]
fn a_through_print_fills_better_prices_first_and_its_rest_reaches_the_queue() {
    let mut sim = queue_sim();
    feed(
        &mut sim,
        &[
            bbo(1_000, "100", "101"),
            snapshot(1_000, &[("100", "50")], &[("101", "10"), ("102", "4")]),
        ],
    );
    sim.submit(
        ms(1_000),
        &[
            place(0, Side::Sell, "101", "20"),
            place(1, Side::Sell, "102", "20"),
        ],
    );
    feed(&mut sim, &[bbo(1_001, "100", "101")]);
    assert_eq!(kinds(&mut sim, 1_001), [(0, accepted(1)), (1, accepted(2))]);

    // A buy of 30 at 102 passes 101 strictly: 20 fill our 101 order, and the
    // other 10 reach 102, where 4 are ahead of us.
    feed(&mut sim, &[trade(1_100, "102", "30", Side::Buy)]);
    assert_eq!(filled(&mut sim, 1_100), [(0, qty("20")), (1, qty("6"))]);
    assert_eq!(
        sim.queue_counts(),
        QueueCounts {
            through_fills: 1,
            at_price_fills: 1,
            ..QueueCounts::default()
        }
    );
}

#[test]
fn an_order_without_a_depth_estimate_waits_for_an_observation() {
    let mut sim = queue_sim();
    // No depth yet: the order is accepted without an estimate.
    feed(&mut sim, &[bbo(1_000, "100", "101")]);
    sim.submit(ms(1_000), &[place(0, Side::Sell, "101", "20")]);
    feed(&mut sim, &[bbo(1_001, "100", "101")]);
    assert_eq!(kinds(&mut sim, 1_001), [(0, accepted(1))]);
    assert_eq!(ahead(&sim, 0), None);
    feed(&mut sim, &[trade(1_100, "101", "50", Side::Buy)]);
    assert!(filled(&mut sim, 1_100).is_empty());

    feed(
        &mut sim,
        &[snapshot(1_200, &[("100", "5")], &[("101", "7")])],
    );
    assert_eq!(ahead(&sim, 0), Some(qty("7")));
    feed(&mut sim, &[trade(1_300, "101", "10", Side::Buy)]);
    assert_eq!(filled(&mut sim, 1_300), [(0, qty("3"))]);
    assert_eq!(sim.queue_counts().prints_without_estimate, 1);
}

#[test]
fn a_price_beyond_the_visible_levels_has_no_estimate_and_a_gap_needs_a_new_baseline() {
    let mut sim = queue_sim();
    feed(
        &mut sim,
        &[
            bbo(1_000, "100", "101"),
            snapshot(1_000, &[("100", "50")], &[("101", "10"), ("102", "5")]),
        ],
    );
    sim.submit(
        ms(1_000),
        &[
            place(0, Side::Sell, "101.5", "20"),
            place(1, Side::Sell, "103", "20"),
        ],
    );
    feed(&mut sim, &[bbo(1_001, "100", "101")]);
    // 101.5 is an empty price inside the visible range; 103 is beyond it.
    assert_eq!((ahead(&sim, 0), ahead(&sim, 1)), (Some(Qty::ZERO), None));

    feed(
        &mut sim,
        &[gap(1_100), trade(1_200, "101.5", "5", Side::Buy)],
    );
    assert!(filled(&mut sim, 1_200).is_empty());
    assert_eq!(sim.queue_counts().prints_without_estimate, 1);

    // The snapshot after the gap caps the estimate. The 3 now displayed at
    // 101.5 arrived after our order, so it stays at the front.
    feed(
        &mut sim,
        &[snapshot(
            1_300,
            &[("100", "50")],
            &[("101", "10"), ("101.5", "3"), ("103", "8")],
        )],
    );
    assert_eq!(
        (ahead(&sim, 0), ahead(&sim, 1)),
        (Some(Qty::ZERO), Some(qty("8")))
    );
}

#[test]
fn a_print_before_the_effect_time_moves_the_queue_but_fills_nothing() {
    let mut sim = sim(100, 0).with_queue(QueueSettings::F0);
    feed(
        &mut sim,
        &[
            bbo(1_000, "100", "101"),
            snapshot(1_000, &[("100", "50")], &[("101", "10")]),
        ],
    );
    sim.submit(ms(1_000), &[place(0, Side::Sell, "101", "20")]);
    // Effect time 1.1 s. A BBO at 1.101 s proves it; then a print from
    // 1.05 s arrives late. It consumed the 10 ahead before we joined.
    feed(&mut sim, &[bbo(1_101, "100", "101")]);
    assert_eq!(kinds(&mut sim, 1_101), [(0, accepted(1))]);
    feed(&mut sim, &[trade(1_050, "101", "15", Side::Buy)]);
    assert!(filled(&mut sim, 1_101).is_empty());
    assert_eq!(ahead(&sim, 0), Some(Qty::ZERO));
}

#[test]
fn strict_trade_through_ignores_depth_and_at_price_prints() {
    let mut sim = sim(0, 0);
    resting_ask(&mut sim, "0.5");
    feed(&mut sim, &[trade(1_100, "101", "50", Side::Buy)]);
    assert!(filled(&mut sim, 1_100).is_empty());
    assert_eq!(sim.queue_counts(), QueueCounts::default());
    assert_eq!(sim.model_name(), MODEL_NAME);
    assert_eq!(sim.parameters().len(), 4);
    let queued = sim.with_queue(QueueSettings::F0);
    assert_eq!(queued.model_name(), QUEUE_MODEL_NAME);
    assert_eq!(
        config_from_session(QUEUE_MODEL_NAME, &queued.parameters()),
        Ok((queued.config, Some(QueueSettings::F0)))
    );
    assert!(config_from_session("unknown", &queued.parameters()).is_err());
    assert!(config_from_session(MODEL_NAME, &queued.parameters()).is_err());
}

/// A deterministic generator of mixed inputs for the property checks below.
struct Generator(u64);

impl Generator {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % bound
    }

    fn pick<T: Copy>(&mut self, values: &[T]) -> T {
        values[self.below(values.len() as u64) as usize]
    }
}

/// Best first, as a snapshot lists them.
const BIDS: [&str; 4] = ["100.5", "100", "99.5", "99"];
const ASKS: [&str; 3] = ["101", "101.5", "102"];

#[derive(Debug, Clone)]
enum Input {
    Market(MarketEvent),
    Act(i64, OrderAction),
}

fn generate(seed: u64, steps: usize, depth: bool, modifies: bool) -> Vec<Input> {
    let mut rng = Generator(seed);
    let mut inputs = Vec::new();
    let mut next_seq = 0;
    let full_book = |at| {
        let pairs = |prices: &[&'static str]| prices.iter().map(|&p| (p, "20")).collect::<Vec<_>>();
        snapshot(at, &pairs(&BIDS), &pairs(&ASKS))
    };
    if depth {
        inputs.push(Input::Market(full_book(1_000)));
    }
    for step in 0..steps {
        let at = 1_000 + 10 * step as i64;
        let input = match rng.below(12) {
            0..=2 if depth => {
                let side = rng.pick(&[Side::Buy, Side::Sell]);
                let price = if side == Side::Buy {
                    rng.pick(&BIDS)
                } else {
                    rng.pick(&ASKS)
                };
                let size = (1 + rng.below(50)).to_string();
                Input::Market(set(at, side, price, &size))
            }
            3..=5 => {
                let aggressor = rng.pick(&[Side::Buy, Side::Sell]);
                let price = if aggressor == Side::Sell {
                    rng.pick(&BIDS)
                } else {
                    rng.pick(&ASKS)
                };
                // Some prints arrive after a later block.
                let at = if rng.below(5) == 0 { at - 15 } else { at };
                Input::Market(trade(
                    at,
                    price,
                    &(1 + rng.below(30)).to_string(),
                    aggressor,
                ))
            }
            6 if depth && rng.below(4) == 0 => Input::Market(gap(at)),
            6 if depth => Input::Market(full_book(at)),
            7 | 8 => {
                let side = rng.pick(&[Side::Buy, Side::Sell]);
                let price = if side == Side::Buy {
                    rng.pick(&BIDS)
                } else {
                    rng.pick(&ASKS)
                };
                next_seq += 1;
                Input::Act(
                    at,
                    place(next_seq - 1, side, price, &(1 + rng.below(20)).to_string()),
                )
            }
            9 if next_seq > 0 => Input::Act(at, cancel(rng.below(next_seq))),
            10 if modifies && next_seq > 0 => {
                // The quoted side is unknown here; a crossing modify is rejected.
                let price = rng.pick(&[BIDS[0], BIDS[1], ASKS[0], ASKS[1]]);
                Input::Act(
                    at,
                    OrderAction::Modify {
                        instrument: MON,
                        cloid: cloid(rng.below(next_seq)),
                        px: px(price),
                        qty: qty(&(1 + rng.below(20)).to_string()),
                    },
                )
            }
            _ => Input::Market(bbo(at, "100.5", "101")),
        };
        inputs.push(input);
    }
    inputs
}

/// Runs the inputs and returns every report, checking the invariants after each.
fn run(mut sim: SimGateway, inputs: &[Input]) -> Vec<OrderEvent> {
    let mut reports = Vec::new();
    let mut placed: BTreeMap<ClientOrderId, (Side, Px, Qty)> = BTreeMap::new();
    let mut filled: BTreeMap<ClientOrderId, Qty> = BTreeMap::new();
    let mut now = Timestamp::EPOCH;
    for input in inputs {
        match input {
            Input::Act(at, action) => {
                if let OrderAction::Place { cloid, order } = action {
                    placed.insert(*cloid, (order.side, order.px, order.qty));
                }
                // A modify sets a new open size, so an order filled before
                // it can fill again. Bound fills by every size it was given.
                if let OrderAction::Modify { cloid, px, qty, .. } = action
                    && let Some(entry) = placed.get_mut(cloid)
                {
                    *entry = (entry.0, *px, entry.2 + *qty);
                }
                sim.submit(ms(*at), std::slice::from_ref(action));
            }
            Input::Market(event) => {
                now = now.max(event.ts_local);
                let event = MarketEvent {
                    ts_local: now,
                    ..event.clone()
                };
                sim.on_market_event(&event).unwrap();
                let mut out = Vec::new();
                sim.poll_events(now, &mut out);
                let mut from_print = Qty::ZERO;
                for report in &out {
                    if let OrderEventKind::Filled(fill) = report.kind {
                        let MarketEventKind::Trade(trade) = &event.kind else {
                            panic!("a fill follows a trade");
                        };
                        // Fills are at the order's price, at or better than the print.
                        let worse = match fill.side {
                            Side::Buy => fill.px < trade.px,
                            Side::Sell => fill.px > trade.px,
                        };
                        assert!(!worse, "{fill:?} from {trade:?}");
                        from_print += fill.qty;
                        *filled.entry(report.cloid).or_default() += fill.qty;
                    }
                }
                if let MarketEventKind::Trade(trade) = &event.kind {
                    assert!(from_print <= trade.qty, "{from_print} > {trade:?}");
                }
                reports.extend(out);
            }
        }
        for order in &sim.resting {
            assert!(order.open_qty.is_positive());
            if let Some(ahead) = order.queue.ahead {
                assert!(!ahead.is_negative(), "{order:?}");
            }
        }
    }
    for (cloid, total) in &filled {
        // No order fills beyond the sizes it was given.
        assert!(*total <= placed[cloid].2, "{cloid:?} filled {total}");
    }
    reports
}

#[test]
fn generated_inputs_keep_fills_within_prints_and_estimates_nonnegative() {
    let mut at_price = 0;
    for seed in 0..200 {
        let inputs = generate(seed, 300, true, true);
        let first = run(queue_sim(), &inputs);
        // The same inputs give the same reports.
        assert_eq!(first, run(queue_sim(), &inputs), "seed {seed}");
        let mut sim = queue_sim();
        for input in &inputs {
            match input {
                Input::Act(at, action) => sim.submit(ms(*at), std::slice::from_ref(action)),
                Input::Market(event) => sim.on_market_event(event).unwrap(),
            }
        }
        at_price += sim.queue_counts().at_price_fills;
    }
    // The sequences exercise the queue, not only trade-throughs.
    assert!(at_price > 200, "only {at_price} at-price fills");
}

#[test]
fn without_depth_or_modifies_the_queue_model_matches_strict_trade_through() {
    for seed in 0..200 {
        let inputs = generate(seed, 300, false, false);
        assert_eq!(
            run(queue_sim(), &inputs),
            run(sim(0, 0), &inputs),
            "seed {seed}"
        );
    }
}
