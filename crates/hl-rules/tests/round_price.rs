//! Inclusive rounding against the price validator and strict successor.

use hl_rules::{RuleError, RuleVersion};
use hl_types::{Px, Timestamp};

fn rules(sz_decimals: u8) -> RuleVersion {
    RuleVersion::new(Timestamp::EPOCH, sz_decimals, 17).expect("supported precision")
}

fn px(text: &str) -> Px {
    text.parse().expect("exact test price")
}

#[test]
fn rounding_selects_the_neighbor_on_each_side() {
    for (precision, input, below, above) in [
        (2, "1.2345", "1.2345", "1.2345"),
        (2, "1.23449999", "1.2344", "1.2345"),
        (2, "1.23450001", "1.2345", "1.2346"),
        (2, "9.99995", "9.9999", "10"),
        (2, "12.34501", "12.345", "12.346"),
        (2, "123.456", "123.45", "123.46"),
        (2, "1234.56", "1234.5", "1234.6"),
        (2, "12345.6", "12345", "12346"),
        (4, "1.2345", "1.23", "1.24"),
        (4, "12.34501", "12.34", "12.35"),
        (4, "123.45", "123.45", "123.45"),
        (4, "1234.56", "1234.5", "1234.6"),
        (4, "12345.6", "12345", "12346"),
    ] {
        let rules = rules(precision);
        let input = px(input);
        assert_eq!(rules.price_at_or_below(input), Ok(Some(px(below))));
        assert_eq!(rules.price_at_or_above(input), Ok(Some(px(above))));
    }
}

#[test]
fn rounding_at_the_limits_of_the_price_range() {
    let rules = rules(2);
    for raw in [0, -1, i64::MIN] {
        let input = Px::from_e8(raw);
        assert_eq!(
            rules.price_at_or_below(input),
            Err(RuleError::NonPositivePrice)
        );
        assert_eq!(
            rules.price_at_or_above(input),
            Err(RuleError::NonPositivePrice)
        );
    }
    let below_grid = Px::from_e8(1);
    assert_eq!(rules.price_at_or_below(below_grid), Ok(None));
    assert_eq!(rules.price_at_or_above(below_grid), Ok(Some(px("0.0001"))));
    let top = Px::from_e8(i64::MAX);
    assert_eq!(rules.price_at_or_below(top), Ok(Some(px("92233720368"))));
    assert_eq!(rules.price_at_or_above(top), Ok(None));
}

fn check_bracket(rules: &RuleVersion, input: Px, first: Px, last: Px) {
    let below = rules.price_at_or_below(input).expect("positive input");
    let above = rules.price_at_or_above(input).expect("positive input");
    let valid = rules.check_price(input).is_ok();
    assert_eq!(below == Some(input), valid, "{rules:?} at {input}");
    assert_eq!(above == Some(input), valid, "{rules:?} at {input}");

    if let Some(lower) = below {
        assert_eq!(rules.check_price(lower), Ok(()));
        assert!(lower <= input);
        let next = rules.next_price_above(lower).expect("positive lower price");
        assert!(next.is_none_or(|next| next > input), "{rules:?} at {input}");
    } else {
        assert!(input < first, "{rules:?} at {input}");
    }
    if let Some(upper) = above {
        assert_eq!(rules.check_price(upper), Ok(()));
        assert!(upper >= input);
    } else {
        assert!(input > last, "{rules:?} at {input}");
    }
    if !valid {
        assert_eq!(
            rules.next_price_above(input),
            Ok(above),
            "{rules:?} at {input}"
        );
    }
}

#[test]
fn rounding_brackets_prices_in_every_decade_at_each_size_precision() {
    let last = px("92233720368");
    for (precision, first) in [
        (0, "0.000001"),
        (1, "0.00001"),
        (2, "0.0001"),
        (3, "0.001"),
        (4, "0.01"),
        (5, "0.1"),
        (6, "1"),
    ] {
        let rules = rules(precision);
        let first = px(first);
        for exponent in 0..=18 {
            for coefficient in [1, 7, 12_345] {
                let Some(anchor) = 10_i64.pow(exponent).checked_mul(coefficient) else {
                    continue;
                };
                for raw in (anchor - 1).max(1)..=anchor + 1 {
                    check_bracket(&rules, Px::from_e8(raw), first, last);
                }
            }
        }
        for raw in [last.as_e8() - 1, last.as_e8(), last.as_e8() + 1, i64::MAX] {
            check_bracket(&rules, Px::from_e8(raw), first, last);
        }
    }
}
