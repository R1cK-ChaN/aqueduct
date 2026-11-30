# Adverse selection

By the end of this lesson you can measure the price move after a fill and
explain why a maker's fills can look different from all its quotes.

A resting bid gives a seller a choice. Suppose a seller sees a lower
price elsewhere while the maker is still bidding 99. Selling at 99 may
now be attractive. If prices rise while the bid waits, a seller may find
a better price elsewhere and pass it by. Both times the maker offered the
same trade. The choice belonged to the seller.

**Adverse selection** occurs when the trades that reach the maker tend
to leave it buying before prices fall or selling before they rise. A
single loss does not establish that pattern.

## Two identical bids

Consider two separate one-second intervals. Both open with a market of
99 bid and 101 ask, a midpoint of `(99 + 101) / 2 = 100`. The maker
starts each interval flat and bids 99 for 2 units.

| What happens to the bid | Midpoint one second later | Change from the opening midpoint |
| --- | ---: | ---: |
| No seller takes it | 104 | 104 − 100 = +4 |
| A seller takes both units at the start | 96 | 96 − 100 = −4 |

Across both intervals the average midpoint change is `(4 − 4) / 2 = 0`.
Among intervals with a fill, the average is `−4 / 1 = −4`. The maker
held inventory during the fall. It held zero units during the rise.

A **markout** compares a fill price with a later midpoint. Its **horizon**
is the interval from the fill to that midpoint. From the maker's side, a
buy gains when the later midpoint exceeds the fill price. Here the
one-second markout per unit is `96 − 99 = −3` dollars. For both units it is
`2 × (−3) = −6` dollars before fees. The midpoint began one dollar
above the bid, which explains the difference between the price move
and the markout. The maker still owns the units.

To measure this on a recording, take the side, price, size and exchange
time from the fill report. Pair each fill with a midpoint at the same
chosen horizon after its exchange time. Record missing observations as
missing. Comparing real fills with replay also requires the real order
history for that period. [Session fill fields](../docs/session-file.md#report) · [Order comparisons, RFC 0007 D11](../docs/rfc/0007-fill-models.md#d11-calibrate-the-fill-settings-against-the-first-live-stage)

## Check yourself

1. Why does the rise to 104 contribute no markout for this maker?
2. Which subtraction gives the market move in the filled interval?
   Which gives the maker's markout per unit?
3. A different maker sells one unit at 101 and the midpoint one second
   later is 104. What is its markout, before fees?
4. What does the pair of intervals tell us about the seller's motive?

## Answers

1. The bid went unfilled, so there is no fill to value.
2. The market move is `96 − 100 = −4`. The maker bought at 99, so its
   markout is `96 − 99 = −3`.
3. A sell's markout is the fill price minus the later midpoint, or
   `101 − 104 = −3` dollars per unit.
4. It shows when a seller chose to trade and where the price went next.
   The seller's reason is unknown.
