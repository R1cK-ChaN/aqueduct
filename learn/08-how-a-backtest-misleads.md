# How a backtest misleads

After this lesson you can take a simulated fill, name the assumption that could change it, and identify an observation that would test it.

The bundled minute in one market tests the replay pipeline. Its fills cannot establish a strategy's performance. A paper session and its replay can agree on every order and still give a maker the wrong fill. Both use the same simulated venue. To test the venue model, the comparison in the RFC uses the account's own orders from a small live run. Match each live order to replay by client order ID (`cloid`). Compare its sends and reports in order against the public recording from the same period. [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) · [RFC 0007 D11](../docs/rfc/0007-fill-models.md#d11-calibrate-the-fill-settings-against-the-first-live-stage)

## Limits in the current run

### A trade at the quote

A public trade, or *print*, has a price and a size. A resting simulated bid needs a sell strictly below it. A sell at the bid gives it zero fill, even if the quantity ahead might have run out. A sell through the bid can fill part of the order. Eligible orders share the printed size. Compare live and replayed partial fills at the same price, including the ones present on only one side of the comparison. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0007 D2](../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price) · [HL-6](../docs/venues/hyperliquid.md#hl-6) · [HL-90](../docs/venues/hyperliquid.md#hl-90)

Suppose our bid for 3 units rests at 100 with 2 units ahead. Someone sells 4 at 100. If that queue holds, the first 2 go to earlier bids. Our fill is min(3, 4 − 2) = 2, leaving 3 − 2 = 1 open. The strict rule gives 0. At a later midpoint of 98, ignoring fees, the two units would be worth 2 × (98 − 100) = −4 relative to their cost. Missing this fill makes the marked result 0 − (−4) = 4 too high. A rise after the fill would reverse the error. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0007 D2](../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price)

### A cancel or modify in the trade's block

A cancel that wins a race can avoid a fill. A modify that wins can expose the new price to the trade. Today a qualifying event proves a pending action only when its exchange time is strictly later than the action's effect time. This rule can pick the wrong winner within a block. The proposed block model tests both extremes when batch order is unknown, from historical takers first to our action first. Compare the private outcome of each such race with the two possibilities, including partial fills of the old order. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0007 D3](../docs/rfc/0007-fill-models.md#d3-share-trade-through-volume-in-price-time-order) · [RFC 0006 D3](../docs/rfc/0006-event-and-time-model.md#d3-use-blocks-in-the-later-execution-model) · [HL-3](../docs/venues/hyperliquid.md#hl-3)

### A print arriving after the order has changed

A late print can cross a price the simulator has already canceled or replaced. It counts eligible missed trades and quantity in `late_print_misses` without changing the ledger. If a falling price prompted a bid withdrawal, the missed buy can hide a loss. The count alone gives no dollar amount. Compare private fills on old order versions with the late prints and the subsequent midpoint. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)

### A constant delay before an action takes effect

Replay adds the configured order latency to each send. A cancel whose real delay is longer can leave a bid exposed after replay has removed it. A faster live placement can earn fills the replay misses. Measure the intervals from send to reported effect separately for placements, modifies and cancels, including the slow cases. [RFC 0006 D4](../docs/rfc/0006-event-and-time-model.md#d4-model-market-data-order-and-report-latency-separately) · [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)

### A private report timed from public evidence

The configured report delay sets an earliest delivery time. Receipt of the public evidence can push delivery later. If a private fill report arrived first, replay can quote for too long with the old inventory. A slow private report can leave the live maker behind replay instead. Compare effect time, private receipt and public receipt for the same order, and count how often the private report arrived first. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)

### Time spent making a decision

A callback runs the strategy's code when it receives an event. The strategy's logical clock charges zero time for this work. A slow decision can therefore produce a simulated send earlier than a real one, giving a cancel or replacement time it would have lost. Compare measured callback duration and time spent waiting for the callback with actual send times. Paper records both kinds of delay. [RFC 0008 D3](../docs/rfc/0008-paper-trading.md#d3-give-the-live-loop-a-deterministic-order-of-work) · [RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run)

### An order during a feed gap

After a disconnect, the strategy asks to cancel. Simulated resting orders and cached best prices can persist while the cancel waits for qualifying evidence. A fill during the gap can go unseen. A live cancel that finishes during the gap can also remove a quote sooner than replay does. Reconcile the last orders before the gap with private fills, cancel reports and the first confirmed order state after it. [RFC 0008 D7](../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries)

### Admission and rejection

Replay checks the order against the rules supplied to the simulator. Its post-only check can pass with a missing opposite quote. Without a dated rules file, the run also skips the dated price and size checks. Replay can accept an order the venue would reject, or reject on an old quote just as the market moves away. Testnet can exercise the error path. Compare actual admissions and rejection reasons with replay during normal live order flow, including orders near the minimum notional. The register identifies the uncertainty at that boundary. [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) · [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0007 D10](../docs/rfc/0007-fill-models.md#d10-validate-new-orders-at-arrival) · [RFC 0009 D7](../docs/rfc/0009-instrument-identity.md#d7-supply-dated-rules-to-backtest-and-paper-runs) · [HL-15](../docs/venues/hyperliquid.md#hl-15) · [HL-27](../docs/venues/hyperliquid.md#hl-27)

### A single maker fee rate

Each simulated fill uses the configured maker rate. If its fee is smaller than the actual charge, simulated net profit is too high by the difference for that fill. A larger fee has the opposite effect. Reconcile the signed fee on each private fill, including rebates, against the replayed charge. The published schedule leaves per-fill rounding unspecified. [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) · [session fees](../docs/session-file.md#report) · [HL-29](../docs/venues/hyperliquid.md#hl-29) · [HL-30](../docs/venues/hyperliquid.md#hl-30)

### A request budget

The simulator gives requests no budget. If a real request hits a limit, replay can quote again too soon or withdraw a stale price too easily. Count sends, limit responses and outstanding orders during bursts. Compare those observations with the account's allowance and the requests sharing its IP address. [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) · [HL-32](../docs/venues/hyperliquid.md#hl-32) · [HL-33](../docs/venues/hyperliquid.md#hl-33) · [HL-63](../docs/venues/hyperliquid.md#hl-63)

### A quote that changes the market

Replay plays the same public trades after inserting a hypothetical quote. A better bid might attract a seller who never traded in the recording. It might also prompt a rival to step ahead of it. Fills can be too few or too many. Compare actual fills and later prices with replay at the same sends. The same seller's response with the quote absent cannot be observed on that occasion. [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) · [RFC 0007 D6](../docs/rfc/0007-fill-models.md#d6-run-the-strategy-twice-for-fills-inside-the-spread)

## Limits of the proposed fill models

RFC 0007 names two proposed estimates using quantity at each price (level 2, or L2). F0 makes conservative queue assumptions. F1 estimates where cancellations occurred. A third design, F2, tracks individual orders (level 4, or L4) and needs their insertion positions as well. These are research designs. The quickstart uses strict trade-through. [RFC 0007 D1](../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together) · [RFC 0008 D1](../docs/rfc/0008-paper-trading.md#d1-use-the-same-evidence-in-both-drivers)

### Gaps in order-level history

Even a list of individual orders can leave their relative positions unknown. An added order placed behind ours by mistake moves our estimated fill forward. A missing cancellation ahead of us delays it. Check that every interval used for F2 has the starting orders, their insertion positions and the subsequent changes. Compare the reconstructed queue with observed order and fill sequences over the same interval. [RFC 0007 D1](../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together) · [Insertion positions, HL-119](../docs/venues/hyperliquid.md#hl-119)

### Separate simulated accounts

Each strategy runs in its own simulated account. Two independent runs could each claim the same trade or use the same funds. Adding their fills could overstate what one account could execute. Compare the orders competing for each trade and the funds available to a shared account. [RFC 0007 D1](../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together)

### Joining a displayed queue

The proposed queue starts with the external size displayed at the close of the placement block. At a displayed price, prints there begin to count after that block. A fill between placement and the closing observation can be missed. Counting an earlier print again would grant too much progress. Check the insertion time, size ahead and private fills against ordered changes within the block. [RFC 0007 D2](../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price)

### Cancellations ahead or behind

A pair of depth observations reveals only a net change. An addition can hide a cancellation between them. Removing inferred cancellations from the back can leave too much size ahead. Assigning a share to the front can bring a fill forward if the departures were behind. Check order-level additions and removals against the estimated size ahead and the next actual fill. [RFC 0007 D2](../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price) · [RFC 0007 D4](../docs/rfc/0007-fill-models.md#d4-use-the-expected-queue-position-from-powerprob)

### A level outside visible depth

The proposed model freezes its queue estimate while a price is out of view. On return it caps the estimate at the displayed size. If orders ahead have left and others joined behind, the cap can leave the maker too far back. If orders jumped ahead, the estimate can be too small. Use deeper order-level data over the blind interval to identify which orders left or joined and which ones the next trade filled. [RFC 0007 D2](../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price)

### Orders jumping the queue

The proposed model pays zero priority fee and assigns a share of early additions ahead of a young post-only order. Too small a share brings its fills forward. Too large a share delays them. Compare actual insertions at the price by order age and priority fee. Order-level data needs the insertion position to recover the queue. [RFC 0007 D1](../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together) · [RFC 0007 D5](../docs/rfc/0007-fill-models.md#d5-allow-fee-paying-alo-orders-to-jump-the-queue) · [HL-8](../docs/venues/hyperliquid.md#hl-8) · [HL-9](../docs/venues/hyperliquid.md#hl-9) · [HL-119](../docs/venues/hyperliquid.md#hl-119)

### Priority paid by a taker

An immediate-or-cancel order (IOC) asks to trade immediately and cancel any remainder. The proposed model pays no priority fee. It has no separate setting for paid IOC priority. If a paid taker gets to a resting order earlier, replay can give our cancel time to beat a trade that filled in reality. Compare sends, fees, block order and fills by order type and priority fee. [RFC 0007 D5](../docs/rfc/0007-fill-models.md#d5-allow-fee-paying-alo-orders-to-jump-the-queue) · [HL-10](../docs/venues/hyperliquid.md#hl-10) · [HL-11](../docs/venues/hyperliquid.md#hl-11) · [HL-16](../docs/venues/hyperliquid.md#hl-16)

### Fills inside the spread

One proposed run gives a price-improving quote eligible historical trades at its price or worse for the taker. A second suppresses those fills while the quote improves the historical best. The first can overstate fills if traders would have withdrawn. The second can miss a real execution. Compare the outcomes of actual inside-spread orders with both runs. Each run needs its own decisions because a different fill changes inventory. [RFC 0007 D1](../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together) · [RFC 0007 D6](../docs/rfc/0007-fill-models.md#d6-run-the-strategy-twice-for-fills-inside-the-spread)

### Priority and order identity after a modify

The proposed queue keeps priority on a same-price size reduction and resets it after a price change or size increase. A wrong reset can delay a fill. Keeping priority by mistake can advance it. The model also keeps the old order after a failed modify. If that order is gone in reality, replay leaves too much size exposed. The register leaves the general identifier and failure behavior open. Compare the identifiers, remaining sizes and relative fill order of equal-fee orders before and after each kind of modify. [RFC 0007 D7](../docs/rfc/0007-fill-models.md#d7-reset-queue-priority-on-a-price-change-or-size-increase) · [HL-18](../docs/venues/hyperliquid.md#hl-18) · [HL-19](../docs/venues/hyperliquid.md#hl-19) · [HL-20](../docs/venues/hyperliquid.md#hl-20) · [HL-21](../docs/venues/hyperliquid.md#hl-21)

### Taking liquidity at the visible prices

Today's model accepts post-only orders. For future IOC and marketable good-till-canceled (GTC) orders, the proposed model lets historical takers go first, walks the remaining visible sizes, then discards its own consumption after the block. A real order that arrived earlier or found more depth could fill more or at a better price. Reusing consumed liquidity in the next block can overstate later fills. Compare the execution sequence, size and price at each level with the account's orders and subsequent book changes. [RFC 0008 D1](../docs/rfc/0008-paper-trading.md#d1-use-the-same-evidence-in-both-drivers) · [RFC 0007 D8](../docs/rfc/0007-fill-models.md#d8-walk-visible-depth-for-our-ioc-and-marketable-gtc-orders) · [HL-17](../docs/venues/hyperliquid.md#hl-17)

### Time at a one-tick spread

A spread of one tick leaves no valid price between the bid and ask. Queue assumptions then matter for a maker trying to quote at the best price. Counting updates can overstate the share of the day spent there if updates cluster during those intervals. The proposed measure weights each valid spread by its duration and breaks at gaps. Compare time at one tick, time observed on both sides and time missing using dated price rules. [RFC 0007 D9](../docs/rfc/0007-fill-models.md#d9-measure-the-time-an-instrument-spends-at-one-tick)

## Costs and account constraints outside the fill model

### Funding

Funding is a payment attached to holding a perpetual position. The reported net excludes it. Skipping a payment owed makes net too high. Skipping a receipt makes it too low. Match the account's funding debits and credits to the position held at each payment. [RFC 0007 scope](../docs/rfc/0007-fill-models.md#implementation-work) · [RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) · [session ledger](../docs/session-file.md#end)

### Margin

Margin is collateral needed to support a position. The fill model omits this account constraint. It can therefore grant orders and sustained positions that the account could not support. Compare available collateral and open exposure at each real order refusal or venue cancellation. [RFC 0007 scope](../docs/rfc/0007-fill-models.md#implementation-work) · [HL-36](../docs/venues/hyperliquid.md#hl-36)

### Liquidation

Liquidation is the forced reduction or closure of a position when collateral is insufficient. Replay can carry inventory past that point, missing the cost of a forced exit and any change to later exposure. Compare the account's liquidation records, execution prices and remaining position with the replay over the same interval. [RFC 0007 scope](../docs/rfc/0007-fill-models.md#implementation-work) · [HL-36](../docs/venues/hyperliquid.md#hl-36)

## Check yourself

1. In the example at 100, how many units do we buy if the queue holds? How much does strict trade-through fill?
2. Which timestamps would distinguish a slow order from a slow report?
3. A level loses size with no trade at that price. What evidence would show whether the loss brought our order forward?
4. Why run the strategy again with inside-spread fills suppressed?

## Answers

1. The 4 units sold first consume the 2 ahead, so min(3, 4 − 2) = 2 reach us. Strict trade-through fills 0 at equality. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)
2. Compare send to reported effect for order delay and reported effect to private receipt for report delay. Pair the private receipt with the public event's receipt to test the public-evidence floor. [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)
3. Identify the removed orders and their places relative to ours. A cancellation behind us leaves the quantity ahead unchanged. [RFC 0007 D2](../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price)
4. A different fill changes inventory. Later orders in the first run were chosen from that inventory. The second run computes the decisions from its own fills. [RFC 0007 D6](../docs/rfc/0007-fill-models.md#d6-run-the-strategy-twice-for-fills-inside-the-spread)
