//! Rules visible during a strategy callback and the quoter's resulting actions.

use hl_rules::{RuleBook, RuleHistory};
use hl_strategy::{
    Actions, Context, FixedSpreadConfig, FixedSpreadQuoter, RuleVersion, Strategy, StrategyHost,
};
use hl_types::{
    Bbo, Event, InstrumentId, Level, MarketEvent, MarketEventKind, OrderAction, OrderEvent,
    OrderEventKind, OrderId, OrderState, Px, Qty, Side, Timestamp,
};

const SYNTH: InstrumentId = InstrumentId::new(73);

fn book(versions: Vec<RuleVersion>) -> RuleBook {
    let mut book = RuleBook::new();
    let history = RuleHistory::new(versions).expect("increasing version starts");
    book.insert(SYNTH, history).expect("first instrument");
    book
}

fn market(local_ns: i64, kind: MarketEventKind) -> Event {
    Event::Market(MarketEvent {
        instrument: SYNTH,
        ts_exch: Timestamp::EPOCH,
        ts_local: Timestamp::from_nanos(local_ns),
        kind,
    })
}

#[test]
fn context_selects_the_version_at_local_time() {
    #[derive(Default)]
    struct Probe {
        version: Option<RuleVersion>,
        debug: String,
    }
    impl Strategy for Probe {
        fn on_event(&mut self, ctx: &Context<'_>, _: &Event, _: &mut Actions) {
            self.version = ctx.rules(SYNTH);
            self.debug = format!("{ctx:?}");
            assert_eq!(ctx.rules(InstrumentId::new(74)), None);
        }
    }

    let first = RuleVersion::new(Timestamp::from_nanos(100), 2, 17).unwrap();
    let second = RuleVersion::new(Timestamp::from_nanos(200), 3, 21).unwrap();
    let mut plain = StrategyHost::new(Probe::default(), 1);
    let mut host = StrategyHost::with_rules(Probe::default(), 1, book(vec![first, second]));
    let before = market(99, MarketEventKind::FeedGap);
    plain.on_event(&before);
    host.on_event(&before);
    assert_eq!(plain.strategy().version, None);
    assert_eq!(host.strategy().version, None);
    assert_eq!(host.strategy().debug, plain.strategy().debug);

    for (ns, expected) in [(100, first), (199, first), (200, second)] {
        host.on_event(&market(ns, MarketEventKind::FeedGap));
        assert_eq!(host.strategy().version, Some(expected), "at {ns} ns");
    }
}

fn quoter(half_spread: &str) -> StrategyHost<FixedSpreadQuoter> {
    let version = RuleVersion::new(Timestamp::EPOCH, 2, 17).expect("valid size precision");
    let quoter = FixedSpreadQuoter::new(FixedSpreadConfig {
        instrument: SYNTH,
        half_spread: half_spread.parse().expect("half spread"),
        qty: "1.001".parse().expect("order size"),
    });
    StrategyHost::with_rules(quoter, 1, book(vec![version]))
}

fn bbo(ns: i64, bid: &str, ask: &str) -> Event {
    let level = |px: &str| Level {
        px: px.parse().expect("level price"),
        qty: "10".parse().expect("level size"),
        orders: 1,
    };
    market(
        ns,
        MarketEventKind::Bbo(Bbo {
            bid: Some(level(bid)),
            ask: Some(level(ask)),
        }),
    )
}

#[test]
fn quoter_rounds_each_side_outward_and_keeps_its_size() {
    for (bid, ask, half_spread, want_bid, want_ask) in [
        ("1.2345", "1.2346", "0.0002", "1.2343", "1.2348"),
        ("1.2344", "1.2346", "0.0002", "1.2343", "1.2347"), // both targets on grid
        ("0.0001", "0.0002", "0.0002", "-0.00005", "0.0004"), // nonpositive bid
        ("0.0002", "0.0003", "0.0002", "0.00005", "0.0005"), // bid below the first grid price
        (
            "92233720367",
            "92233720368",
            "0.6",
            "92233720366",
            "92233720368.1",
        ), // ask above the last grid price
    ] {
        let mut host = quoter(half_spread);
        let actions = host.on_event(&bbo(1, bid, ask)).order_actions();
        let [
            OrderAction::Place { order: buy, .. },
            OrderAction::Place { order: sell, .. },
        ] = actions
        else {
            panic!("expected two places, got {actions:?}");
        };
        assert_eq!(
            (buy.side, buy.px),
            (Side::Buy, want_bid.parse::<Px>().unwrap())
        );
        assert_eq!(
            (sell.side, sell.px),
            (Side::Sell, want_ask.parse::<Px>().unwrap())
        );
        let configured: Qty = "1.001".parse().unwrap();
        assert_eq!((buy.qty, sell.qty), (configured, configured));
    }
}

#[test]
fn moving_the_mid_inside_one_grid_step_keeps_the_resting_quotes() {
    let mut host = quoter("0.0002");
    let actions = host.on_event(&bbo(1, "9.9998", "10.002")).order_actions();
    let [
        OrderAction::Place { cloid: bid, .. },
        OrderAction::Place { cloid: ask, .. },
    ] = actions
    else {
        panic!("expected two places, got {actions:?}");
    };
    for (cloid, oid) in [(*bid, OrderId(1)), (*ask, OrderId(2))] {
        host.on_event(&Event::Order(OrderEvent {
            instrument: SYNTH,
            cloid,
            ts_exch: Timestamp::from_nanos(1),
            ts_local: Timestamp::from_nanos(2),
            kind: OrderEventKind::Accepted { oid },
        }));
        assert_eq!(host.orders().get(cloid).unwrap().state, OrderState::Open);
    }

    // The midpoint rises from 10.0009 to 10.00095. Both still quote 10 and 10.002.
    assert!(host.on_event(&bbo(3, "9.9999", "10.002")).is_empty());
}

#[test]
fn replacing_guest_rule_preserves_clock_orders_and_sequence() {
    #[derive(Default)]
    struct Probe {
        observations: Vec<(Timestamp, Option<RuleVersion>, usize)>,
    }
    impl Strategy for Probe {
        fn on_event(&mut self, ctx: &Context<'_>, _: &Event, actions: &mut Actions) {
            assert_eq!(ctx.rules(InstrumentId::new(74)), None);
            self.observations
                .push((ctx.now(), ctx.rules(SYNTH), ctx.orders().len()));
            actions.place(hl_types::OrderSpec {
                instrument: SYNTH,
                px: Px::from_e8(100),
                qty: Qty::from_e8(1),
                side: Side::Buy,
                tif: hl_types::TimeInForce::Alo,
                reduce_only: false,
            });
        }
    }
    let version = RuleVersion::new(Timestamp::from_nanos(100), 2, 17).expect("rule");
    let second = RuleVersion::new(Timestamp::from_nanos(101), 3, 21).expect("rule");
    let mut host = StrategyHost::new(Probe::default(), 2);
    for (seq, (ns, current)) in [
        (99, None),
        (100, Some(version)),
        (101, Some(second)),
        (90, None),
    ]
    .into_iter()
    .enumerate()
    {
        host.set_current_rule(SYNTH, current);
        let actions = host.on_event(&market(ns, MarketEventKind::FeedGap));
        let [OrderAction::Place { cloid, .. }] = actions.order_actions() else {
            panic!("expected place")
        };
        assert_eq!(cloid.seq(), seq as u64);
    }
    assert_eq!(
        host.strategy().observations,
        [
            (Timestamp::from_nanos(99), None, 0),
            (Timestamp::from_nanos(100), Some(version), 1),
            (Timestamp::from_nanos(101), Some(second), 2),
            (Timestamp::from_nanos(101), None, 3),
        ]
    );
}
