//! Drive the SDK with the reports and rule transitions that a quiet market can skip.

#![cfg(feature = "strategy-module")]

#[path = "support/wasm.rs"]
mod wasm;

use hl_rules::{RuleBook, RuleHistory, RuleVersion};
use hl_strategy::{Strategy, StrategyHost, TimerRequest};
use hl_types::{
    ClientOrderId, Event, Fill, InstrumentId, Liquidity, MarketEvent, MarketEventKind, OrderAction,
    OrderEvent, OrderEventKind, OrderId, Px, Qty, RejectReason, Side, TimerEvent, TimerId,
    Timestamp, TradeId, Usd,
};
use hl_wasm_host::ModuleStrategy;

const INSTRUMENT: InstrumentId = InstrumentId::new(37);
const TAG: u8 = 7;

fn ts(ns: i64) -> Timestamp {
    Timestamp::from_nanos(ns)
}

fn market(ns: i64) -> Event {
    Event::Market(MarketEvent {
        instrument: INSTRUMENT,
        ts_exch: ts(ns),
        ts_local: ts(ns),
        kind: MarketEventKind::FeedGap,
    })
}

fn timer(ns: i64) -> Event {
    Event::Timer(TimerEvent {
        id: TimerId(10),
        ts_local: ts(ns),
    })
}

fn report(ns: i64, kind: OrderEventKind) -> Event {
    Event::Order(OrderEvent {
        instrument: INSTRUMENT,
        cloid: ClientOrderId::from_parts(TAG, INSTRUMENT, ts(1), 0),
        ts_exch: ts(ns - 1),
        ts_local: ts(ns),
        kind,
    })
}

fn fill(quantity: i64) -> OrderEventKind {
    OrderEventKind::Filled(Fill {
        tid: TradeId(5),
        oid: OrderId(9),
        side: Side::Buy,
        px: Px::from_e8(100),
        qty: Qty::from_e8(quantity),
        liquidity: Liquidity::Maker,
        fee: Usd::ZERO,
    })
}

#[test]
fn guest_order_table_and_only_the_current_rule_reach_each_callback() {
    let path = wasm::example("state_probe");
    std::thread::Builder::new().stack_size(8 << 20).spawn(move || {
        let built = ModuleStrategy::load(&path, None, TAG, INSTRUMENT, &[]).expect("build state probe");
        let mut book = RuleBook::new();
        let history = RuleHistory::new((1..=20).map(|i| {
            RuleVersion::new(ts(i * 10), (i % 7) as u8, (100 + i) as u64).expect("version")
        }).collect()).expect("history");
        for id in [INSTRUMENT, InstrumentId::new(INSTRUMENT.get() + 1)] {
            book.insert(id, history.clone()).expect("new instrument");
        }
        let mut host = StrategyHost::with_rules(built.strategy, TAG, book);
        let unknown = RejectReason::UnknownOrder;
        let cases = [
            // Expected pre-action state, oid, open quantity, cumulative fill.
            (market(1), [0,0,0,0]),
            (market(10), [4,0,5,0]),
            (report(40, fill(2)), [4,9,3,2]), // Fill before acknowledgment.
            (timer(80), [5,9,3,2]),
            (report(81, OrderEventKind::Accepted { oid: OrderId(9) }), [5,9,3,2]),
            (market(110), [5,9,3,2]),
            (report(120, OrderEventKind::ModifyRejected { reason: unknown }), [5,9,3,2]),
            (report(121, OrderEventKind::Modified { px: Px::from_e8(102), qty: Qty::from_e8(4) }), [5,9,4,2]),
            (report(122, OrderEventKind::CancelRejected { reason: unknown }), [5,9,4,2]),
            (report(123, OrderEventKind::CancelRejected { reason: unknown }), [3,9,4,2]),
            (timer(130), [3,9,4,2]),
            (report(131, fill(4)), [0,0,0,0]), // Cancel the already terminal order.
            (report(132, OrderEventKind::CancelRejected { reason: unknown }), [0,0,0,0]),
        ];
        for (event, expected) in cases {
            let now = event.ts_local();
            let version = now.as_nanos() / 10;
            let actions = host.on_event(&event);
            let observations = actions.timer_requests();
            assert_eq!(observations.len(), 6, "{event:?}");
            assert_eq!(observations[0], TimerRequest {
                at: ts(version*10), id: TimerId(if version == 0 { 0 } else { (100+version) as u64 }),
            });
            assert_eq!(observations[1], TimerRequest {
                at: now, id: TimerId(if version == 0 { 0 } else { (version % 7 + 1) as u64 }),
            });
            for (obs, value) in observations[2..].iter().zip(expected) {
                assert_eq!(*obs, TimerRequest { at: now, id: TimerId(value) }, "{event:?}");
            }
            if matches!(event, Event::Order(ref report) if matches!(report.kind, OrderEventKind::Filled(_))) {
                assert_eq!(actions.order_actions(), [OrderAction::Cancel {
                    instrument: INSTRUMENT, cloid: ClientOrderId::from_parts(TAG, INSTRUMENT, ts(1), 0),
                };2]);
            }
            assert!(host.strategy().failure().is_none());
        }
    }).expect("execution thread").join().expect("state probe run");
}
