# One round trip

By the end of this lesson you can reconstruct cash, position and profit
from two fills, including the cost of holding the position between them.

A **round trip** opens a position and then brings it back to zero, or
**flat**. Start with zero trading cash and zero units. Here **trading cash**
counts sales proceeds minus purchase costs, before fees. It records money
from these trades. **Notional** is price times quantity, counted as a
positive amount on either side. [Session account fields](../docs/session-file.md#end)

Assume each fill costs 0.1% of its notional, or `0.1 / 100 = 0.001`.
This is a made-up fee rate. A **fill report** tells the strategy how
much traded, at which price and with what fee. The session records a fee
paid as positive and a **rebate** (money credited on a fill) as negative.
[Session fill fields](../docs/session-file.md#report) · [Fee sign, HL-29](../docs/venues/hyperliquid.md#hl-29)

## Buy at 99, sell at 101

Prices are dollars per unit. The maker buys 2 units at its bid and later
sells both at its ask.

| Event | Trading cash in dollars | Position in units | Fee on this fill in dollars |
| --- | ---: | ---: | ---: |
| Start | 0 | 0 | |
| Buy 2 at 99 | 0 − 2 × 99 = −198 | 0 + 2 = 2 | 198 × 0.001 = 0.198 |
| Sell 2 at 101 | −198 + 2 × 101 = 4 | 2 − 2 = 0 | 202 × 0.001 = 0.202 |

Total notional is `198 + 202 = 400` dollars. Fees total
`0.198 + 0.202 = 0.400` dollars. With no inventory left, **gross profit**
(before fees) equals trading cash. **Net profit** (after fees) is
`4 − 0.400 = 3.600` dollars. [Profit and loss fields](../docs/usage.md#run-a-recording-backtest)

## The same buy, then a lower sale

Keep the first fill and its fee. Before the maker sells, suppose the best
prices move to 95 and 97. Use the new midpoint, `(95 + 97) / 2 = 96`,
as the **mark**, a price for valuing the open position. Gross profit at
that moment is cash plus the value of the inventory, `−198 + 2 × 96 = −6`.
After the buy fee, net profit is `−6 − 0.198 = −6.198` dollars. This
valuation uses a price at which no sale has taken place.
[Session account fields](../docs/session-file.md#end) · [Accounting, RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run)

Now suppose the maker replaces the old ask and sells both units at 97.

| Event | Trading cash in dollars | Position in units | Fee on this fill in dollars |
| --- | ---: | ---: | ---: |
| After the same buy | −198 | 2 | 0.198 |
| Sell 2 at 97 | −198 + 2 × 97 = −4 | 2 − 2 = 0 | 194 × 0.001 = 0.194 |

Notional totals `198 + 194 = 392` dollars. The fees total
`0.198 + 0.194 = 0.392`. Net profit is `−4 − 0.392 = −4.392` dollars.
The maker sold each of its two units for `99 − 97 = 2` dollars less than
it paid, before either fee.

## Check yourself

1. After the first buy, how much trading cash and how many units does
   the account hold?
2. Why does the first round trip show 400 dollars of notional and only
   4 dollars of gross profit?
3. In the second example, what distinguishes the valuation at 96 from
   the sale at 97?
4. In the first round trip, suppose the sell report had a fee of
   −0.202 instead. What would the total fees and net profit be?

## Answers

1. Trading cash is `0 − 198 = −198` dollars and position is `0 + 2 = 2`
   units. The fee of 0.198 dollars is counted separately.
2. Notional adds the two amounts traded, `198 + 202 = 400`. Gross
   profit when flat takes the difference, `202 − 198 = 4`.
3. The mark of 96 values two units still held. The fill at 97 brings in
   `2 × 97 = 194` dollars and closes the position.
4. The rebate would exceed the buy fee. Fees would total
   `0.198 + (−0.202) = −0.004` dollars, giving net profit of
   `4 − (−0.004) = 4.004` dollars.
