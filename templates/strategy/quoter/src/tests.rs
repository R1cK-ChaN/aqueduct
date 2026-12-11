use super::*;
use hl_strategy::{StrategyHost, TimerRequest};
use hl_types::{
    Bbo, CancelReason, ClientOrderId, Fill, Level, Liquidity, MarketEvent, OrderAction, OrderEvent,
    OrderId, TimerEvent, Timestamp, TradeId, Usd,
};

const INSTRUMENT: InstrumentId = InstrumentId::new(1);
const NOW: Timestamp = Timestamp::from_millis(100);

fn parameters(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|&(k, v)| (k.into(), v.into())).collect()
}

fn host() -> StrategyHost<TouchQuote> {
    let built = TouchQuoteFactory
        .build(INSTRUMENT, &parameters(&[("qty_base", "2")]))
        .unwrap();
    StrategyHost::new(built.strategy, 0)
}

fn market(kind: MarketEventKind) -> Event {
    Event::Market(MarketEvent {
        instrument: INSTRUMENT,
        ts_exch: NOW,
        ts_local: NOW,
        kind,
    })
}

fn bbo(bid: Option<&str>, ask: Option<&str>) -> Event {
    let level = |price: &str| Level {
        px: price.parse().unwrap(),
        qty: "10".parse().unwrap(),
        orders: 0,
    };
    market(MarketEventKind::Bbo(Bbo {
        bid: bid.map(level),
        ask: ask.map(level),
    }))
}

fn initial_bbo() -> Event {
    bbo(Some("99"), Some("101"))
}

fn fire_timer() -> Event {
    Event::Timer(TimerEvent {
        id: START_QUOTING,
        ts_local: NOW,
    })
}

fn start(host: &mut StrategyHost<TouchQuote>) -> (ClientOrderId, ClientOrderId) {
    let first = host.on_event(&initial_bbo());
    assert!(first.order_actions().is_empty());
    assert_eq!(
        first.timer_requests(),
        &[TimerRequest {
            at: NOW,
            id: START_QUOTING
        }]
    );
    assert!(host.on_event(&initial_bbo()).is_empty());

    let actions = host.on_event(&fire_timer());
    let [
        OrderAction::Place {
            cloid: bid,
            order: buy,
        },
        OrderAction::Place {
            cloid: ask,
            order: sell,
        },
    ] = actions.order_actions()
    else {
        panic!("expected two orders")
    };
    for (order, side, price) in [(buy, Side::Buy, "99"), (sell, Side::Sell, "101")] {
        assert_eq!(
            *order,
            OrderSpec {
                instrument: INSTRUMENT,
                side,
                px: price.parse().unwrap(),
                qty: "2".parse().unwrap(),
                tif: TimeInForce::Alo,
                reduce_only: false,
            }
        );
    }
    (*bid, *ask)
}

fn report(cloid: ClientOrderId, kind: OrderEventKind) -> Event {
    Event::Order(OrderEvent {
        instrument: INSTRUMENT,
        cloid,
        kind,
        ts_exch: NOW,
        ts_local: NOW,
    })
}

fn fill(cloid: ClientOrderId, side: Side, qty: &str) -> Event {
    report(
        cloid,
        OrderEventKind::Filled(Fill {
            tid: TradeId(1),
            oid: OrderId(1),
            side,
            px: "100".parse().unwrap(),
            qty: qty.parse().unwrap(),
            liquidity: Liquidity::Maker,
            fee: Usd::ZERO,
        }),
    )
}

#[test]
fn factory_round_trips_defaults_and_explicit_parameters() {
    for (input, limit) in [
        (parameters(&[("qty_base", "02.00")]), "2"),
        (
            parameters(&[("qty_base", "02.00"), ("position_limit_base", "3.0")]),
            "3",
        ),
        (
            parameters(&[("position_limit_base", "3.00"), ("qty_base", "2")]),
            "3",
        ),
    ] {
        let built = TouchQuoteFactory.build(INSTRUMENT, &input).unwrap();
        assert_eq!(
            built.parameters,
            parameters(&[("position_limit_base", limit), ("qty_base", "2")])
        );
        let rebuilt = TouchQuoteFactory
            .build(INSTRUMENT, &built.parameters)
            .unwrap();
        assert_eq!(built.parameters, rebuilt.parameters);
        assert_eq!(built.strategy.limit, rebuilt.strategy.limit);
        assert_eq!(
            start(&mut StrategyHost::new(built.strategy, 0)),
            start(&mut StrategyHost::new(rebuilt.strategy, 0))
        );
    }
}

#[test]
fn factory_rejects_invalid_settings() {
    for input in [
        parameters(&[]),
        parameters(&[("unknown", "1")]),
        parameters(&[("qty_base", "1"), ("qty_base", "2")]),
        parameters(&[("qty_base", "0")]),
        parameters(&[("qty_base", "abc")]),
        parameters(&[("qty_base", "2"), ("position_limit_base", "1")]),
    ] {
        assert!(
            TouchQuoteFactory.build(INSTRUMENT, &input).is_err(),
            "{input:?}"
        );
    }
}

#[test]
fn waits_for_cancel_before_repricing() {
    let mut host = host();
    let (bid, _) = start(&mut host);
    let moved = bbo(Some("98"), Some("101"));
    assert!(host.on_event(&moved).is_empty()); // Both placements still in flight.
    host.on_event(&report(bid, OrderEventKind::Accepted { oid: OrderId(1) }));
    assert_eq!(
        host.on_event(&moved).order_actions(),
        &[OrderAction::Cancel {
            instrument: INSTRUMENT,
            cloid: bid
        }]
    );
    assert!(host.on_event(&moved).is_empty());
    host.on_event(&report(
        bid,
        OrderEventKind::Canceled {
            reason: CancelReason::Requested,
        },
    ));
    let [OrderAction::Place { order, .. }] = host.on_event(&moved).order_actions() else {
        panic!("expected one new bid")
    };
    assert_eq!((order.side, order.px), (Side::Buy, "98".parse().unwrap()));
}

#[test]
fn full_and_partial_fills_reserve_capacity_on_both_sides() {
    for filled_side in [Side::Buy, Side::Sell] {
        let mut host = host();
        let (bid, ask) = start(&mut host);
        let (filled, opposite) = if filled_side == Side::Buy {
            (bid, ask)
        } else {
            (ask, bid)
        };
        host.on_event(&fill(filled, filled_side, "1"));
        host.on_event(&report(
            filled,
            OrderEventKind::Accepted { oid: OrderId(1) },
        ));
        assert!(host.on_event(&initial_bbo()).is_empty()); // No top-up after a partial fill.
        host.on_event(&fill(filled, filled_side, "1"));
        assert!(host.on_event(&initial_bbo()).is_empty()); // At the limit.
        host.on_event(&fill(opposite, filled_side.opposite(), "2"));
        assert_eq!(host.strategy().position, Qty::ZERO);
        assert_eq!(host.on_event(&initial_bbo()).order_actions().len(), 2);
    }
}

#[test]
fn gap_and_one_sided_bbo_withdraw_until_both_prices_return() {
    for invalid in [market(MarketEventKind::FeedGap), bbo(None, Some("101"))] {
        let mut host = host();
        let (bid, ask) = start(&mut host);
        assert_eq!(
            host.on_event(&invalid).order_actions(),
            &[OrderAction::CancelAll {
                instrument: Some(INSTRUMENT)
            }]
        );
        assert!(host.on_event(&invalid).is_empty());
        for id in [bid, ask] {
            let canceled = report(
                id,
                OrderEventKind::Canceled {
                    reason: CancelReason::Requested,
                },
            );
            assert!(host.on_event(&canceled).is_empty());
        }
        assert!(host.on_event(&fire_timer()).is_empty());
        let fresh = host.on_event(&initial_bbo());
        assert!(fresh.timer_requests().is_empty());
        assert_eq!(fresh.order_actions().len(), 2);
    }
}

#[test]
fn timer_cannot_quote_prices_invalidated_by_a_gap() {
    let mut host = host();
    host.on_event(&initial_bbo());
    host.on_event(&market(MarketEventKind::FeedGap));
    assert!(host.on_event(&fire_timer()).is_empty());
    assert_eq!(host.on_event(&initial_bbo()).order_actions().len(), 2);
}
