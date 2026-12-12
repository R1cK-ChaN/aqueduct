//! Input validation for the built-in fixed-spread strategy.

use hl_strategy::{FixedSpreadFactory, StrategyFactory};
use hl_types::{MarketEvent, MarketEventKind, Px};

/// Selects the built-in factory by its configured or recorded name.
pub fn select_fixed_spread(name: &str) -> Result<FixedSpreadFactory, String> {
    if name != FixedSpreadFactory::NAME {
        return Err(format!(
            "unknown strategy_name {name:?}, built-in strategy is {:?}",
            FixedSpreadFactory::NAME
        ));
    }
    Ok(FixedSpreadFactory)
}

/// Checks that both fixed-spread quotes fit at the midpoint of a two-sided BBO.
pub fn validate_quote_prices(event: &MarketEvent, half_spread: Px) -> Result<(), &'static str> {
    if let MarketEventKind::Bbo(bbo) = &event.kind
        && let (Some(bid), Some(ask)) = (bbo.bid, bbo.ask)
    {
        let mid = bid.px.midpoint(ask.px).as_e8();
        let spread = half_spread.as_e8();
        if mid.checked_add(spread).is_none() || mid.checked_sub(spread).is_none() {
            return Err("quote price with this half spread exceeds the price range");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hl_types::{Bbo, InstrumentId, Level, Qty, Timestamp};

    #[test]
    fn quote_price_range_includes_representable_quotes_at_both_limits() {
        let half_spread = Px::from_e8(1);
        for (mid, fits) in [
            (i64::MIN, false),
            (i64::MIN + 1, true),
            (i64::MAX - 1, true),
            (i64::MAX, false),
        ] {
            let level = Some(Level {
                px: Px::from_e8(mid),
                qty: Qty::from_e8(1),
                orders: 1,
            });
            let event = MarketEvent {
                instrument: InstrumentId::new(1),
                ts_exch: Timestamp::EPOCH,
                ts_local: Timestamp::EPOCH,
                kind: MarketEventKind::Bbo(Bbo {
                    bid: level,
                    ask: level,
                }),
            };
            assert_eq!(
                validate_quote_prices(&event, half_spread).is_ok(),
                fits,
                "mid={mid}"
            );
        }
    }
}
