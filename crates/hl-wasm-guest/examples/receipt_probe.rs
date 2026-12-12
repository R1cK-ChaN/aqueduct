//! Exercise the guest's market, report and timer clocks during a backtest.
#![cfg(target_arch = "wasm32")]

use hl_strategy::{Actions, BuiltStrategy, Context, Strategy, StrategyFactory};
use hl_types::{
    ClientOrderId, Event, InstrumentId, MarketEventKind, OrderSpec, Px, Qty, Side, TimeInForce,
    TimerId, Timestamp,
};
use std::time::Duration;

struct Factory;
hl_wasm_guest::export_strategy!(Factory);

struct Probe {
    instrument: InstrumentId,
    previous: Timestamp,
    quotes: Option<(ClientOrderId, ClientOrderId, Px)>,
}

impl StrategyFactory for Factory {
    const NAME: &'static str = "receipt_probe";
    type Strategy = Probe;

    fn build(
        &self,
        instrument: InstrumentId,
        parameters: &[(String, String)],
    ) -> Result<BuiltStrategy<Probe>, String> {
        if !parameters.is_empty() {
            return Err("receipt probe takes no parameters".into());
        }
        Ok(BuiltStrategy {
            strategy: Probe {
                instrument,
                previous: Timestamp::EPOCH,
                quotes: None,
            },
            parameters: Vec::new(),
        })
    }
}

impl Strategy for Probe {
    fn on_event(&mut self, ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        let now = ctx.now();
        assert!(self.previous <= now, "callback clock regressed");
        assert_eq!(event.ts_local(), now, "event and callback time differ");
        self.previous = now;
        match event {
            Event::Market(market) => {
                assert!(market.ts_exch <= now, "future market observation");
                if let MarketEventKind::Bbo(bbo) = &market.kind
                    && let Some((bid, ask)) = bbo.bid.zip(bbo.ask)
                {
                    let mut place = |side, px| {
                        actions.place(OrderSpec {
                            instrument: self.instrument,
                            side,
                            px,
                            qty: Qty::from_e8(200_000_000),
                            tif: TimeInForce::Alo,
                            reduce_only: false,
                        })
                    };
                    self.quotes =
                        Some((place(Side::Buy, bid.px), place(Side::Sell, ask.px), bid.px));
                    actions.set_timer(now + Duration::from_millis(6), TimerId(0));
                }
            }
            Event::Order(report) => assert!(report.ts_exch <= now, "future execution report"),
            Event::Timer(_) => {
                let (buy, sell, px) = self.quotes.take().expect("timer for quote pair");
                actions.modify(self.instrument, buy, px, Qty::from_e8(100_000_000));
                actions.cancel(self.instrument, sell);
            }
        }
    }
}
