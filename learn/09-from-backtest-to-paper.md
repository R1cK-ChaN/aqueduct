# From backtest to paper

After this lesson you can use a paper session to check the program's
decisions and identify which questions require evidence from real orders.

## What changes when the feed is live

In a backtest the program reads a saved recording. In **paper trading**,
the process running the strategy receives public market data as it
arrives. Each message is a **frame**. Admitting a frame means including
it in the ordered input. The process saves those frames and uses the same
stream to drive the simulator. Orders go to the simulator. The public feed supplies
the market input, and the session file holds the strategy's actions and
the simulator's reports.
[RFC 0008 D5](../docs/rfc/0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live),
[RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run),
[HL-41](../docs/venues/hyperliquid.md#hl-41).

This setup can reveal a slow callback, a drop or a disconnect on the
process's own connection. A **callback** is the piece of strategy code
the host calls when it delivers an event. On a reported gap, the example
quoter asks to cancel its orders. The cancel can remain pending while
the feed is silent. Earlier quotes may still be resting in the simulator
when data returns.
[RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run),
[RFC 0008 D7](../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries).

## Measuring a callback

Suppose a market update enters the process at elapsed time 80 ms.
Its callback starts at 87 ms and ends at 90 ms on the same monotonic
clock. The wait before the callback, or **lag**, is `87 − 80 = 7` ms.
The **duration** of the callback is `90 − 87 = 3` ms. If this is the only
market callback in its minute, the minute's diagnostic row has a maximum
lag of `7 × 1,000,000 = 7,000,000` ns and a maximum duration of
`3 × 1,000,000 = 3,000,000` ns. The strategy timeline still uses the
event's logical delivery time to date its actions.
[Session diagnostics](../docs/session-file.md#diagnostic),
[RFC 0008 D3](../docs/rfc/0008-paper-trading.md#d3-give-the-live-loop-a-deterministic-order-of-work),
[RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run).

Once a session is sealed, the offline checker verifies the build identity
and the hashes of the recorded files. It uses those files and the saved
settings to regenerate each action, report, gap and timer in order. It
also compares the final account and the work still pending at the stop.
Timing diagnostics describe the process that took the measurements and
are excluded from this comparison. The first differing decision can
explain a mismatch even when the final cash figures agree.
[Session checks](../docs/session-file.md#writing-and-checking),
[RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order).

## Evidence from an actual order

A paper fill shows what the shared simulator did. A testnet session can
exercise signing and the path that sends an order. At the first small
live stage, called **L0**, an actual order can supply its accepted or
rejected outcome, any fills and fees, and the time each private report
arrived. Matching the real and replayed orders by client order ID makes
it possible to compare filled sizes, timing and whether a cancel beat
a trade. The reaction a particular trader would have had to a different
quote remains unknown.
[RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order),
[RFC 0007 D11](../docs/rfc/0007-fill-models.md#d11-calibrate-the-fill-settings-against-the-first-live-stage).

## Check yourself

1. With the three callback timestamps above, how long did the input wait
   and how long did the strategy spend handling it?
2. On replay, the callback takes 2 ms. Can the sealed session still match?
3. A paper cancel is pending when the feed disconnects. What evidence is
   missing?
4. Which record could show whether a real cancel beat an incoming trade?

## Answers

1. It waited `87 − 80 = 7` ms. The strategy ran for `90 − 87 = 3` ms.
2. Yes. The 2 ms describes this execution. The checker compares the
   regenerated decisions, reports and account independently of that
   observation. [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order).
3. The simulator needs a received, eligible market event with exchange
   time later than the cancel's effect time. The disconnect alone gives
   it no such evidence. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect).
4. The account's private order and fill reports, joined to its submitted
   cancel by client order ID and compared with the market recording.
   [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order).
