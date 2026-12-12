//! Example strategy for learning the interface. It is not a profitable strategy.

use hl_strategy::{Actions, BuiltStrategy, Context, Strategy, StrategyFactory};
use hl_types::{
    Event, InstrumentId, MarketEventKind, OrderEventKind, OrderSpec, OrderState, Px, Qty, Side,
    TimeInForce, TimerId,
};

const START_QUOTING: TimerId = TimerId(1);

/// Builds the example two-sided quoter.
#[derive(Debug)]
pub struct TouchQuoteFactory;

hl_wasm_guest::export_strategy!(TouchQuoteFactory);

impl StrategyFactory for TouchQuoteFactory {
    const NAME: &'static str = "touch_quote";
    type Strategy = TouchQuote;

    fn build(
        &self,
        instrument: InstrumentId,
        parameters: &[(String, String)],
    ) -> Result<BuiltStrategy<TouchQuote>, String> {
        let mut qty = None;
        let mut limit = None;
        for (key, value) in parameters {
            let setting = match key.as_str() {
                "qty_base" => &mut qty,
                "position_limit_base" => &mut limit,
                _ => return Err(format!("unknown parameter {key}")),
            };
            if setting.is_some() {
                return Err(format!("duplicate parameter {key}"));
            }
            let value: Qty = value.parse().map_err(|e| format!("{key}: {e}"))?;
            if !value.is_positive() {
                return Err(format!("{key} must be positive"));
            }
            *setting = Some(value);
        }
        let qty = qty.ok_or("missing qty_base")?;
        let limit = limit.unwrap_or(qty);
        if limit < qty {
            return Err("position_limit_base must be at least qty_base".into());
        }

        Ok(BuiltStrategy {
            strategy: TouchQuote {
                instrument,
                qty,
                limit,
                position: Qty::ZERO,
                prices: None,
                start: Start::WaitingForPrices,
            },
            parameters: vec![
                ("position_limit_base".into(), limit.to_string()),
                ("qty_base".into(), qty.to_string()),
            ],
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Start {
    WaitingForPrices,
    TimerPending,
    Quoting,
}

/// Two-sided quoter with a position limit and one start timer.
#[derive(Debug)]
pub struct TouchQuote {
    instrument: InstrumentId,
    qty: Qty,
    limit: Qty,
    position: Qty,
    prices: Option<(Px, Px)>,
    start: Start,
}

impl TouchQuote {
    fn withdraw(&mut self, ctx: &Context<'_>, actions: &mut Actions) {
        self.prices = None;
        if ctx
            .orders()
            .for_instrument(self.instrument)
            .any(|order| order.state != OrderState::PendingCancel)
        {
            actions.cancel_all(Some(self.instrument));
        }
    }

    fn quote(&self, ctx: &Context<'_>, actions: &mut Actions, side: Side, px: Px) {
        if let Some(order) = ctx
            .orders()
            .for_instrument(self.instrument)
            .find(|order| order.side == side)
        {
            // Reserve the open quantity until its terminal report. Never top up a partial fill.
            if !order.state.is_pending() && order.px != px {
                actions.cancel(self.instrument, order.cloid);
            }
            return;
        }

        // There is no other outstanding order on this side. Leave room for this full size.
        let threshold = self.limit - self.qty;
        let has_room = match side {
            Side::Buy => self.position <= threshold,
            Side::Sell => self.position >= -threshold,
        };
        if has_room {
            actions.place(OrderSpec {
                instrument: self.instrument,
                side,
                px,
                qty: self.qty,
                tif: TimeInForce::Alo,
                reduce_only: false,
            });
        }
    }
}

impl Strategy for TouchQuote {
    fn on_event(&mut self, ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        match event {
            Event::Market(market) if market.instrument == self.instrument => match &market.kind {
                MarketEventKind::Bbo(bbo) => {
                    let Some((bid, ask)) = bbo
                        .bid
                        .zip(bbo.ask)
                        .filter(|(bid, ask)| bid.px.is_positive() && bid.px < ask.px)
                    else {
                        self.withdraw(ctx, actions);
                        return;
                    };
                    self.prices = Some((bid.px, ask.px));
                    if self.start == Start::WaitingForPrices {
                        actions.set_timer(ctx.now(), START_QUOTING);
                        self.start = Start::TimerPending;
                    }
                }
                MarketEventKind::FeedGap => {
                    self.withdraw(ctx, actions);
                    return;
                }
                _ => return,
            },
            Event::Order(report) if report.instrument == self.instrument => {
                if let OrderEventKind::Filled(fill) = report.kind {
                    match fill.side {
                        Side::Buy => self.position += fill.qty,
                        Side::Sell => self.position -= fill.qty,
                    }
                }
                return;
            }
            Event::Timer(timer)
                if timer.id == START_QUOTING && self.start == Start::TimerPending =>
            {
                self.start = Start::Quoting;
            }
            _ => return,
        }

        if self.start == Start::Quoting
            && let Some((bid, ask)) = self.prices
        {
            self.quote(ctx, actions, Side::Buy, bid);
            self.quote(ctx, actions, Side::Sell, ask);
        }
    }
}

#[cfg(test)]
mod tests;
