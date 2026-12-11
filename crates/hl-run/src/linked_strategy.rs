//! Strategy selection and input checks shared by the command drivers.

use std::collections::BTreeMap;

use hl_strategy::{BuiltStrategy, FixedSpreadFactory, StrategyFactory};
use hl_types::{InstrumentId, MarketEvent, MarketEventKind, Px};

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

    /// Builds the strategy for a new run and verifies that its parameters round-trip.
    /// Only errors from building the caller's input use `map_build_error`.
    pub fn build_checked(
        &self,
        name: &str,
        instrument: InstrumentId,
        parameters: &[(String, String)],
        map_build_error: impl FnOnce(String) -> String,
    ) -> Result<BuiltStrategy<F::Strategy>, String> {
        let factory = self.select(name)?;
        let first = factory
            .build(instrument, parameters)
            .map_err(map_build_error)?;
        let violation = |detail: String| {
            format!("strategy {name:?} factory broke the parameter round-trip rule: {detail}")
        };
        let mut seen = BTreeMap::new();
        for (key, value) in &first.parameters {
            if key.is_empty() {
                return Err(violation(format!(
                    "empty parameter key with value {value:?}"
                )));
            }
            if let Some(previous) = seen.insert(key, value) {
                return Err(violation(format!(
                    "duplicate parameter key {key:?} with values {previous:?} and {value:?}"
                )));
            }
        }

        let second = factory
            .build(instrument, &first.parameters)
            .map_err(|error| violation(format!("second build failed: {error}")))?
            .parameters;
        for index in 0..first.parameters.len().max(second.len()) {
            let before = first.parameters.get(index);
            let after = second.get(index);
            if before != after {
                let describe = |pair: Option<&(String, String)>| match pair {
                    Some((key, value)) => format!("{key:?}={value:?}"),
                    None => "<missing>".to_owned(),
                };
                return Err(violation(format!(
                    "first build {}, second build {}",
                    describe(before),
                    describe(after)
                )));
            }
        }
        Ok(first)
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
    use hl_strategy::{FixedSpreadConfig, FixedSpreadQuoter};
    use hl_types::{Bbo, Level, Qty, Timestamp};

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
            .build_checked("Linked", InstrumentId::new(1), &[], |error| error)
            .expect_err("strategy names are case-sensitive");
        assert!(error.contains("\"Linked\""), "{error}");
        assert!(error.contains("\"linked\""), "{error}");
    }

    type Pairs = &'static [(&'static str, &'static str)];

    struct TestFactory {
        first: Pairs,
        second: Result<Pairs, &'static str>,
    }

    impl StrategyFactory for TestFactory {
        const NAME: &'static str = "test_strategy";
        type Strategy = FixedSpreadQuoter;

        fn build(
            &self,
            instrument: InstrumentId,
            parameters: &[(String, String)],
        ) -> Result<BuiltStrategy<Self::Strategy>, String> {
            let owned = |pairs: Pairs| {
                pairs
                    .iter()
                    .map(|&(k, v)| (k.to_owned(), v.to_owned()))
                    .collect::<Vec<_>>()
            };
            let (output, half_spread) = if parameters.is_empty() {
                (self.first, 1)
            } else {
                assert_eq!(parameters, owned(self.first));
                (self.second?, 2)
            };
            Ok(BuiltStrategy {
                strategy: FixedSpreadQuoter::new(FixedSpreadConfig {
                    instrument,
                    half_spread: Px::from_e8(half_spread),
                    qty: Qty::from_e8(1),
                }),
                parameters: owned(output),
            })
        }
    }

    #[test]
    fn factory_must_round_trip_each_parameter_in_order() {
        let original: Pairs = &[("rate", "7"), ("limit", "10")];
        let cases: &[(Pairs, Result<Pairs, &str>, &str)] = &[
            (
                &[("", "7")],
                Ok(&[("", "7")]),
                r#"empty parameter key with value "7""#,
            ),
            (
                &[("rate", "7"), ("rate", "9")],
                Ok(&[("rate", "7"), ("rate", "9")]),
                r#"duplicate parameter key "rate" with values "7" and "9""#,
            ),
            (
                original,
                Ok(&[("rate", "007"), ("limit", "010")]),
                r#"first build "rate"="7", second build "rate"="007""#,
            ),
            (
                original,
                Ok(&[("limit", "10"), ("rate", "7")]),
                r#"first build "rate"="7", second build "limit"="10""#,
            ),
            (
                original,
                Ok(&[("rate", "7")]),
                r#"first build "limit"="10", second build <missing>"#,
            ),
            (
                &[("rate", "7")],
                Ok(original),
                r#"first build <missing>, second build "limit"="10""#,
            ),
            (
                original,
                Err("unknown key limit"),
                "second build failed: unknown key limit",
            ),
        ];
        for &(first, second, problem) in cases {
            let program = LinkedStrategy::external(TestFactory { first, second });
            let error = program
                .build_checked(TestFactory::NAME, InstrumentId::new(1), &[], |error| error)
                .unwrap_err();
            assert_eq!(
                error,
                format!(
                    r#"strategy "test_strategy" factory broke the parameter round-trip rule: {problem}"#
                )
            );
        }
    }

    #[test]
    fn successful_round_trip_returns_the_first_strategy() {
        let pairs: Pairs = &[("rate", "7")];
        let program = LinkedStrategy::external(TestFactory {
            first: pairs,
            second: Ok(pairs),
        });
        let built = program
            .build_checked(TestFactory::NAME, InstrumentId::new(1), &[], |error| error)
            .unwrap();
        assert_eq!(built.strategy.half_spread(), Px::from_e8(1));
        assert_eq!(built.parameters, [("rate".into(), "7".into())]);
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
