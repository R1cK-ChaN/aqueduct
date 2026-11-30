# Prices and sizes

By the end of this lesson you can check two parts of a proposed quote
and identify the cost of a rejected placement.

The **price grid** is the set of allowed prices. A **tick** is the
distance from one valid price to the next. **Size precision** determines
which quantities an order can express. A **lot** is one allowed step in
size. A quote needs a valid price and a valid size.

A **perpetual contract** has no expiry date. For a Hyperliquid perpetual,
look up the price entries for
significant figures, decimal places and whole prices. For the quantity,
consult the size entry for the instrument. [Significant figures, HL-23](../docs/venues/hyperliquid.md#hl-23) · [Decimal places, HL-24](../docs/venues/hyperliquid.md#hl-24) · [Whole prices, HL-25](../docs/venues/hyperliquid.md#hl-25) · [Size precision, HL-26](../docs/venues/hyperliquid.md#hl-26)

## A rejected bid

Suppose a lookup for a fictional market gives adjacent prices of 100.00
and 100.01 dollars, and adjacent sizes of 2.0 and 2.1 units. At this
price one tick is `100.01 − 100.00 = 0.01` dollars. One lot is
`2.1 − 2.0 = 0.1` units.

| Proposed bid price | Proposed size | Result of these two checks |
| ---: | ---: | --- |
| 100.005 | 2.0 | Price falls between adjacent prices. |
| 100.01 | 2.05 | Size falls between adjacent sizes. |
| 100.01 | 2.0 | Both values are on the grid. |

Suppose the maker starts with no bid. The first proposal reaches the
market at 20 milliseconds (ms) and is rejected. A millisecond is one
thousandth of a second. A corrected bid begins
resting at 80 ms. Rounding up to 100.01 has increased the amount the
maker is willing to pay for two units by `2 × (100.01 − 100.005) = 0.01`
dollars.

During the `80 − 20 = 60` ms between attempts, the maker had no resting
bid. A seller traded at 50 ms, inside that interval. A filled quantity
or a lost profit cannot be inferred from the delay alone. Even a valid
bid would have needed a seller willing to meet its price and enough
quantity to reach it.

In a session, an **action** is an instruction the strategy sent. A
**report** records an outcome, such as a rejection or a fill.
[Session actions](../docs/session-file.md#action) · [Session reports](../docs/session-file.md#report)

With a dated rules file, the simulator checks each placement or change
using the version at its **effect time**, when the action takes effect
in the model. A grid failure gives an `invalid_order` report. The
submitted price and size are on the corresponding action row. Without
a rules file these two grid checks are skipped. [Validation, RFC 0007 D10](../docs/rfc/0007-fill-models.md#d10-validate-new-orders-at-arrival) · [Rule lookup, RFC 0009 D7](../docs/rfc/0009-instrument-identity.md#check-a-placement-or-modification-at-its-effect-time) · [Rejection reason, RFC 0009 D7](../docs/rfc/0009-instrument-identity.md#rejection-reason) · [Dated rules in a run](../docs/usage.md#dated-price-and-size-rules)

## Check yourself

1. Which field prevents a bid for 2.05 units at 100.01 from passing the
   two checks?
2. At the same size of 2 units, how much more would the maker commit at
   100.01 than at 100.00?
3. What can be measured about the rejection even if the maker never
   learns whether its bid would have filled?

## Answers

1. The price is allowed. The quantity is between the allowed sizes of
   2.0 and 2.1 units.
2. The change is `2 × (100.01 − 100.00) = 0.02` dollars.
3. The bid was absent from 20 ms to 80 ms, for `80 − 20 = 60` ms.
