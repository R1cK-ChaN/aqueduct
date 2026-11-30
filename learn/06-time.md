# The time on an event

After this lesson you can tell when a strategy saw a quote, when its order
could take effect, and when it could learn the outcome.

## The event and its arrival

An **event** is an item delivered to the strategy, such as a change to
the best prices or a report about its order.

A **block** groups batches of actions processed by the venue. The
**exchange time** (`ts_exch`) on these public trades and best bid and
offer updates is their block time. [Blocks, HL-1](../docs/venues/hyperliquid.md#hl-1) · [Public timestamps, HL-95](../docs/venues/hyperliquid.md#hl-95)

An update's **logical receipt time**,
`ts_local`, dates the input on the strategy's timeline. The backtest gives
the strategy the market updates in receipt order. A later arrival can
describe an earlier market. The strategy can act on that update only when
it arrives.
[RFC 0006 D1](../docs/rfc/0006-event-and-time-model.md#d1-admit-market-events-on-receipt-and-keep-both-timestamps),
[RFC 0008 D1](../docs/rfc/0008-paper-trading.md#d1-use-the-same-evidence-in-both-drivers).

To measure **market-data latency**, subtract exchange time from the
recorder's raw wall-clock receipt time. For scheduling, the reader also
has a monotonic clock that measures elapsed time. It adds that elapsed time
to the wall time at process start. For a market event it takes the latest
of this value, raw wall receipt, exchange time and the previous logical
receipt, if any. This preserves recorded order when the wall clock steps
backward. The clock fields use nanoseconds (ns). One millisecond equals
one million nanoseconds.
[RFC 0006 D4](../docs/rfc/0006-event-and-time-model.md#d4-model-market-data-order-and-report-latency-separately),
[RFC 0008 D4](../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines).

**Order latency** is the configured delay from decision to simulated
effect. The model needs a received BBO or eligible live trade for the
selected coin with exchange time strictly after the effect time to
establish what happened. **Report latency** is a separate delay from the
effect to a report. Delivery also waits for receipt of the evidence and
for any preceding report on that order. The receipt time thus sets a
lower bound on what the strategy can know.
[RFC 0006 D4](../docs/rfc/0006-event-and-time-model.md#d4-model-market-data-order-and-report-latency-separately),
[RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect).

## A bid waiting for evidence

Use milliseconds from a common origin. Assume raw wall and logical
receipt times agree here. Order latency is 10 ms and report latency is
5 ms. The strategy submits just one order.

| Exchange time | Local receipt | Input and consequence |
| ---: | ---: | --- |
| 100 | 120 | The BBO is 99 bid, 101 ask. The strategy sends a bid for 2 at 99. The quote is already `120 − 100 = 20` ms old. |
| 130 | 140 | The best bid moves to 100 and the ask stays at 101. Our modeled effect time is `120 + 10 = 130`. Equality leaves the order pending. |
| 135 | 150 | A sell of 1 at 98 arrives. Its exchange time is later than 130, and our bid at 99 is below the ask of 101. The bid passes the post-only check and is accepted with effect time 130. The sell trades through 99 and fills `min(2, 1) = 1` at 99 with effect time 135. |

At its modeled effect time the bid was based on information
`130 − 100 = 30` ms old. Its acknowledgement is due at
`max(130 + 5, 150) = 150`. Its fill report is due at
`max(135 + 5, 150, 150) = 150`, including the preceding report's time.
At 150 the strategy handles the trade first, then the acknowledgement,
then the fill. It now knows it has `2 − 1 = 1` unit still open.
[RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect),
[RFC 0008 D3](../docs/rfc/0008-paper-trading.md#d3-give-the-live-loop-a-deterministic-order-of-work),
[HL-6](../docs/venues/hyperliquid.md#hl-6).

## Check yourself

1. How old was the first BBO when the strategy submitted its bid?
2. The second BBO arrived at 140. Why did the bid still have to wait?
3. Which times would a session report show for the fill?
4. Suppose report latency were 20 ms with the same inputs. When would the
   fill report be due?

## Answers

1. `120 − 100 = 20` ms. The strategy saw the BBO at receipt.
2. Its exchange time was 130, equal to the bid's effect time. Proof needs
   a strictly later exchange time. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect).
3. Exchange effect time 135 and local delivery time 150, both expressed
   here in milliseconds. The session stores the corresponding nanoseconds.
   [Session reports](../docs/session-file.md#report),
   [RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run).
4. The acknowledgement is due at `max(130 + 20, 150) = 150`.
   The fill is due at `max(135 + 20, 150, 150) = 155` ms.
   [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect).
