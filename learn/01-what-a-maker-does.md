# What a maker does

By the end of this lesson you can identify the maker in a trade and work out
what the maker holds if only one side of a quote trades.

A **limit order** names a size and a price. The size is the number of
units offered. A buyer sets the most they will pay per unit. A seller
sets the least they will accept. The **order
book** holds orders waiting for someone to trade with them. An order waiting
in the book is **resting**.

A **maker** offers to buy or sell by leaving an order in the book. A
**taker** trades against that order. Supplying **liquidity** lets someone
else trade the available quantity now at a known price. When
some or all of the quantity trades, the maker has a **fill**. The maker
can be the buyer or the seller. [Maker and taker in recorded fills, HL-110](../docs/venues/hyperliquid.md#hl-110)

A maker's **quote** gives a price and size to buy (a **bid**), to sell
(an **ask** or **offer**), or both. The highest bid and lowest ask form
the **best bid and offer** (BBO). The **spread** is the best ask minus
the best bid. [Best bid and offer, HL-78](../docs/venues/hyperliquid.md#hl-78)

## Two sides of a quote

Suppose a maker starts with zero units. Its bid for 2 units at 99 and its
ask for 2 units at 101 are the best prices. Prices are in dollars per unit.
The spread is `101 − 99 = 2`. The **midpoint**, halfway between the two
prices, is `(99 + 101) / 2 = 100`. The **half-spread** is `2 / 2 = 1`.

A seller takes the bid. The maker pays `2 × 99 = 198` dollars and now
holds `0 + 2 = 2` units. This **inventory**, or **position**, is the
quantity bought minus the quantity sold. Until the maker sells, each
dollar the price falls reduces the value of those two units by `2 × 1 = 2`
dollars.

If a buyer later takes the ask, the maker receives `2 × 101 = 202`
dollars and its position returns to `2 − 2 = 0`. The difference,
`202 − 198 = 4` dollars before fees, is what the maker earns in this
example for waiting first for a seller and then for a buyer. A resting
ask gives the maker no sale proceeds until someone trades with it.

## Check yourself

1. If a seller trades against the resting bid, who is the maker?
2. With only the bid filled, what position does the account hold? How
   much cash has the ask brought in?
3. If only the ask had filled from the opening position, what would the
   position be, and which price move would make buying those units back
   more expensive?

## Answers

1. The buyer who posted the bid. The seller is the taker.
2. It holds 2 units. The open ask has brought in zero cash.
3. The position would be `0 − 2 = −2` units. A rise in price would make
   buying the two units back more expensive.
