# Queue position and fills

After this lesson you can work out how much of an incoming order reaches a
waiting quote, then apply the simulator's fill rule to a recorded trade.

## Two sellers at the same price

Under **price-time priority**, a buyer gets the lowest available ask first.
A seller gets the highest bid first. At one price, the older order normally
gets the first chance to trade. An order's **queue position** tells us who
is ahead of it. The Hyperliquid register describes the matching order and
the priority exceptions for post-only orders, orders meant to rest.
[HL-6](../docs/venues/hyperliquid.md#hl-6),
[HL-8](../docs/venues/hyperliquid.md#hl-8),
[HL-9](../docs/venues/hyperliquid.md#hl-9).

Suppose the best ask is 101. Another seller has 2 units waiting at 101
when we add 3 at that price. Assume the queue keeps its order. A buyer
wants 4 units. The first seller gets 2, leaving `4 − 2 = 2` for us.
We sell `min(3, 2) = 2` at 101. This is a **partial fill**. Our **open
quantity**, the amount still waiting, is `3 − 2 = 1`. A buyer taking
only the first 2 units would leave `2 − 2 = 0` for us.

## Applying the rule in the recording backtest

A **print** is a record of a trade. In the current simulator an opposite
trade must go strictly through our quote. A buy above our ask or a sell
below our bid qualifies. A print exactly at our price gives us zero. The
simulator spends the print's quantity once across eligible orders, best
price first and then oldest first. Each fill uses our resting price.
RFC 0007's models for estimating the quantity ahead and filling at the
quote are later designs.
[RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect),
[RFC 0007 D3](../docs/rfc/0007-fill-models.md#d3-share-trade-through-volume-in-price-time-order),
[RFC 0007 D2](../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price),
[HL-6](../docs/venues/hyperliquid.md#hl-6).

Now replay two synthetic prints with our single ask for 3 resting at 101.
Both trades have exchange times after our order took effect. A buy of 4 at
101 leaves all 3 open. A later buy of 2 at 102 trades through our ask,
so the model fills `min(3, 2) = 2` at 101 and leaves `3 − 2 = 1` open.
The buy at 101 is the case where knowing our place in line would matter.
[RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect).

## Check yourself

1. Under price-time priority, which ask comes first for a buyer willing
   to pay 101, an older ask at 101 or a newer ask at 100?
2. In the queue above, how much could we sell if the buyer took exactly
   the 2 units ahead?
3. In the replay, why did the smaller of the two buys produce the fill?
   At what price?

## Answers

1. The ask at 100. A better price takes priority over age.
2. Zero. The first seller takes the whole order.
3. The buy at 102 went strictly through 101. Our 2 units sold at our
   resting price of 101. [RFC 0007 D3](../docs/rfc/0007-fill-models.md#d3-share-trade-through-volume-in-price-time-order).
