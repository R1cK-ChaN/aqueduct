//! Strategy selection and input checks shared by the command drivers.

use hl_strategy::{FixedSpreadFactory, StrategyFactory};
use hl_types::{MarketEvent, MarketEventKind, Px};

/// The strategy factory linked into a command and its quote price check.
#[derive(Debug)]
pub struct LinkedStrategy<F: StrategyFactory> {
    factory: F,
    half_spread: Option<fn(&F::Strategy) -> Px>,
}

impl LinkedStrategy<FixedSpreadFactory> {
    /// Selects the shipped fixed-spread strategy and its input limits.
    pub fn fixed_spread() -> Self {
        Self {
            factory: FixedSpreadFactory,
            half_spread: Some(|quoter| quoter.half_spread()),
        }
    }
}

impl<F: StrategyFactory> LinkedStrategy<F> {
    /// Selects an author's factory. Its strategy checks its own price arithmetic.
    /// Pass this value to both command entry points from the same executable.
    pub fn external(factory: F) -> Self {
        Self {
            factory,
            half_spread: None,
        }
    }

    /// Whether this program uses author-defined parameters and the v4 session layout.
    pub fn is_external(&self) -> bool {
        self.half_spread.is_none()
    }

    /// Selects the factory by the configured or recorded strategy name.
    pub fn select(&self, name: &str) -> Result<&F, String> {
        if name != F::NAME {
            return Err(format!(
                "unknown strategy_name {name:?}, linked strategy is {:?}",
                F::NAME
            ));
        }
        Ok(&self.factory)
    }

    /// Takes the quote price check from the strategy before it moves into its host.
    pub fn price_range(&self, strategy: &F::Strategy) -> QuotePriceRange {
        QuotePriceRange {
            half_spread: self.half_spread.map(|get| get(strategy)),
        }
    }
}

/// The price arithmetic a driver checks before delivering a quote input.
#[derive(Debug, Clone, Copy)]
pub struct QuotePriceRange {
    half_spread: Option<Px>,
}

impl QuotePriceRange {
    /// Checks that both quotes fit at the mid price of a two-sided BBO.
    pub fn validate(&self, event: &MarketEvent) -> Result<(), &'static str> {
        if let Some(half_spread) = self.half_spread
            && let MarketEventKind::Bbo(bbo) = &event.kind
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use hl_strategy::{BuiltStrategy, FixedSpreadQuoter};
    use hl_types::{Bbo, InstrumentId, Level, Qty, Timestamp};

    #[test]
    fn unknown_name_reports_both_names_before_invoking_the_factory() {
        struct MustNotBuild;

        impl StrategyFactory for MustNotBuild {
            const NAME: &'static str = "linked";
            type Strategy = FixedSpreadQuoter;

            fn build(
                &self,
                _: InstrumentId,
                _: &[(String, String)],
            ) -> Result<BuiltStrategy<FixedSpreadQuoter>, String> {
                panic!("unknown strategy reached build")
            }
        }

        let program = LinkedStrategy::external(MustNotBuild);
        let error = program
            .select("Linked")
            .and_then(|factory| factory.build(InstrumentId::new(1), &[]))
            .expect_err("strategy names are case-sensitive");
        assert!(error.contains("\"Linked\""), "{error}");
        assert!(error.contains("\"linked\""), "{error}");
    }

    #[test]
    fn quote_price_range_includes_representable_quotes_at_both_limits() {
        let check = QuotePriceRange {
            half_spread: Some(Px::from_e8(1)),
        };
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
            assert_eq!(check.validate(&event).is_ok(), fits, "mid={mid}");
        }
    }
}
