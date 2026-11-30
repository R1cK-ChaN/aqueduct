# Glossary

Use this glossary to read a fill, follow its timing, and describe how it
changes the account. Each term links to its lesson.

## A–F

| Term | Meaning |
| --- | --- |
| [Acceptance (acknowledgement)](06-time.md) | A report confirming that an order was accepted. An order can be accepted before any of it fills. [Session reports](../docs/session-file.md#report) |
| [Action](04-prices-and-sizes.md) | An instruction from the strategy to place, change or cancel an order. [Session actions](../docs/session-file.md#action) |
| [Admission of a frame](09-from-backtest-to-paper.md) | The paper process accepts a received frame into the ordered stream it records and processes. [RFC 0008 D4](../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |
| [Admission of an order](08-how-a-backtest-misleads.md) | The order passes the checks for entry, such as the post-only check on a maker quote. [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) |
| [Adverse selection](03-adverse-selection.md) | A tendency for the maker's buy orders to fill before prices fall or its sell orders to fill before prices rise. |
| [Ask (offer)](01-what-a-maker-does.md) | An order offering to sell a stated quantity at a stated price. |
| [Backtest (recording replay)](07-first-run.md) | A run that feeds recorded market data to a strategy and reconstructs what it would do under a specified model. [RFC 0008 D5](../docs/rfc/0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live) |
| [Basis point (bp, bps)](07-first-run.md) | One basis point is one hundredth of a percent, or 0.0001 of the amount to which the rate applies. |
| [Best bid and offer (BBO)](01-what-a-maker-does.md) | The best bid is the highest price offered by buyers. The best ask is the lowest price offered by sellers. [HL-78](../docs/venues/hyperliquid.md#hl-78) |
| [Bid](01-what-a-maker-does.md) | An order offering to buy a stated quantity at a stated price. |
| [Block and batch](06-time.md) | A batch groups order-book actions for processing. A block contains the batches processed at one point in the chain. [HL-1](../docs/venues/hyperliquid.md#hl-1) |
| [Book (order book)](01-what-a-maker-does.md) | The collection of orders currently waiting to buy or sell, arranged by price and side. |
| [Build identity](07-first-run.md) | The Git commit of the binary and a flag saying whether tracked files had changes when it was built. The session checker compares this identity with the one in the file. [Session checks](../docs/session-file.md#writing-and-checking) · [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) |
| [Calibration](08-how-a-backtest-misleads.md) | Checking a model's estimates against observations, such as the sizes that actually filled in an account. [RFC 0007 D11](../docs/rfc/0007-fill-models.md#d11-calibrate-the-fill-settings-against-the-first-live-stage) |
| [Callback](08-how-a-backtest-misleads.md) | A piece of strategy code the host runs when it delivers an event, such as an order report. |
| [Callback lag and duration](09-from-backtest-to-paper.md) | Lag is elapsed time from admission of an input until its callback starts. Duration is elapsed time from the start of that callback to its end. [Session diagnostics](../docs/session-file.md#diagnostic) · [RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [Cancel and cancel-all](07-first-run.md) | A cancel requests withdrawal of one order. A cancel-all requests withdrawal of all orders in the specified scope. [Session actions](../docs/session-file.md#action) |
| [Cash (trading cash)](02-one-round-trip.md) | Proceeds from sales minus the cost of purchases, before fees. [Session account](../docs/session-file.md#end) |
| [Client order ID (cloid)](07-first-run.md) | The identifier the strategy assigns to an order. It links the placement, later changes and reports for that order. [Session actions](../docs/session-file.md#action) · [Session reports](../docs/session-file.md#report) |
| [Clock floor](06-time.md) | A lower bound on a timestamp. The anchored monotonic clock supplies one lower bound for the local delivery time of a market event. [RFC 0008 D4](../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |
| [Counterfactual fill](08-how-a-backtest-misleads.md) | In the proposed model, this is a fill attributed to a hypothetical order while it improves the historical best price on its side. A separate run suppresses those fills to see how subsequent decisions change. [RFC 0007 D6](../docs/rfc/0007-fill-models.md#d6-run-the-strategy-twice-for-fills-inside-the-spread) |
| [Cross (would_cross)](07-first-run.md) | A bid crosses when it can trade against an existing ask on arrival. An ask crosses when it can trade against an existing bid. [HL-15](../docs/venues/hyperliquid.md#hl-15) · [RFC 0007 D8](../docs/rfc/0007-fill-models.md#d8-walk-visible-depth-for-our-ioc-and-marketable-gtc-orders) |
| [Dated rules](04-prices-and-sizes.md) | Versions of the order rules with stated start times. They let a replay with that history check the price and size that applied at the order's effect time. [RFC 0009 D7](../docs/rfc/0009-instrument-identity.md#check-a-placement-or-modification-at-its-effect-time) |
| [Decimal places and significant figures](04-prices-and-sizes.md) | Decimal places count digits to the right of the point, so a whole price can be written with none. Significant figures count digits from the first nonzero digit through the last digit of precision. |
| [Depth](08-how-a-backtest-misleads.md) | The quantity available to trade at one price or across a range of prices. Visible depth covers the levels shown in the observations. |
| [Diagnostic](09-from-backtest-to-paper.md) | A measurement of the running process, such as the longest callback in a minute. Timing diagnostics are excluded from replay equality. [Session diagnostics](../docs/session-file.md#diagnostic) · [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) |
| [Effect time](04-prices-and-sizes.md) | The time assigned to an action or fill on the modeled exchange timeline. The strategy can learn of that outcome later. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [Eligible event (qualifying event)](06-time.md) | For this single-coin replay, an admitted BBO or live trade can establish an earlier action once its exchange time exceeds the action's effect time. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [Event](06-time.md) | An input delivered to the strategy, such as a price change or a fill report. |
| [Exchange time (ts_exch)](06-time.md) | The timestamp that dates an event on the exchange timeline. It can precede the local time at which the strategy sees the event. [HL-95](../docs/venues/hyperliquid.md#hl-95) · [RFC 0006 D1](../docs/rfc/0006-event-and-time-model.md#d1-admit-market-events-on-receipt-and-keep-both-timestamps) |
| [Exposure](08-how-a-backtest-misleads.md) | The quantity at risk if prices move, including inventory a resting order could add if it filled. |
| [F0, F1 and F2](08-how-a-backtest-misleads.md) | F0 and F1 are proposed presets using displayed size and trades, with different assumptions about queue changes and races. F2 would track the positions of individual orders. [RFC 0007 D1](../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together) |
| [Fee and rebate](02-one-round-trip.md) | A fee is a charge on a fill, and a rebate is a credit. The session fee is positive for a charge and negative for a credit. [Session reports](../docs/session-file.md#report) · [HL-29](../docs/venues/hyperliquid.md#hl-29) |
| [Feed gap](07-first-run.md) | A break in the input history, such as a disconnect or dropped data. A gap marks a time when the previous book may no longer describe the market. [RFC 0008 D7](../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries) |
| [Fill](01-what-a-maker-does.md) | The execution of some or all of an order. The fill price and filled quantity describe what changed hands. |
| [Fill ID (tid) and order ID (oid)](07-first-run.md) | In session reports, oid identifies the simulated order and tid identifies one fill. An order can have several fills. [Session reports](../docs/session-file.md#report) · [RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [Fill report](02-one-round-trip.md) | The message that records an execution, including which side traded, the price and quantity, and the fee. [Session reports](../docs/session-file.md#report) |
| [FixedSpreadQuoter](07-first-run.md) | The example strategy tries to keep a bid and an ask a configured distance from the midpoint, each for a configured quantity. [Quoter](../crates/hl-strategy/src/fixed_spread.rs) · [RFC 0008 D1](../docs/rfc/0008-paper-trading.md#d1-use-the-same-evidence-in-both-drivers) |
| [Flat](02-one-round-trip.md) | A position is flat when its net quantity is zero. |
| [Frame](09-from-backtest-to-paper.md) | One message received over a feed connection. A public trades frame can describe several trades. [HL-82](../docs/venues/hyperliquid.md#hl-82) |
| [Funding](07-first-run.md) | The backtest excludes funding from net profit. The summary lists it under `pnl.excluded`. [Account fields](../docs/usage.md#run-a-recording-backtest) |

## G–O

| Term | Meaning |
| --- | --- |
| [Good-till-canceled (GTC), marketable](08-how-a-backtest-misleads.md) | A marketable GTC limit order can trade on arrival and leave its unfilled remainder resting. [HL-17](../docs/venues/hyperliquid.md#hl-17) |
| [Gross and net profit (PnL)](02-one-round-trip.md) | Profit and loss measures the change in account value. In the lesson, gross is trading cash plus the marked position, and net subtracts the fees. [Session account](../docs/session-file.md#end) |
| [Half-spread](01-what-a-maker-does.md) | Half the distance between bid and ask. For a symmetric quote it is the distance from the midpoint to either side. |
| [Hash](07-first-run.md) | A digest computed from a file's bytes. The session checker compares recorded file hashes with freshly computed ones. [Session checks](../docs/session-file.md#writing-and-checking) · [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) |
| [Horizon](03-adverse-selection.md) | The interval after a fill at which its markout is measured. |
| [Host](09-from-backtest-to-paper.md) | The part of the program that delivers events to a strategy and keeps the order state it can read. [RFC 0008 D5](../docs/rfc/0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live) |
| [Immediate-or-cancel (IOC)](08-how-a-backtest-misleads.md) | An instruction to execute what is immediately available within the limit and cancel the remainder. [HL-16](../docs/venues/hyperliquid.md#hl-16) |
| [Inclusive stop](07-first-run.md) | The last local time covered by a completed replay. Work due at that time counts, and work due later is left outstanding. [RFC 0008 D7](../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries) |
| [Inside-spread quote](08-how-a-backtest-misleads.md) | A resting quote between the historical best bid and ask that offers a better price on its side. [RFC 0007 D6](../docs/rfc/0007-fill-models.md#d6-run-the-strategy-twice-for-fills-inside-the-spread) |
| [Instrument and coin](07-first-run.md) | An instrument is the asset or contract being traded. In the recording run the coin name and network select the instrument. [RFC 0009 D1](../docs/rfc/0009-instrument-identity.md#d1-derive-an-id-from-the-venue-and-the-exact-symbol) |
| [Inventory (position)](01-what-a-maker-does.md) | The signed quantity held, equal to units bought minus units sold when starting flat. |
| [JSON Lines (JSONL)](07-first-run.md) | A text format with one JSON object per line. A reader can follow a session one row at a time. |
| [L0](09-from-backtest-to-paper.md) | The first small live stage, in which actual orders provide evidence about private timing, fills and rejections. [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) · [RFC 0007 D11](../docs/rfc/0007-fill-models.md#d11-calibrate-the-fill-settings-against-the-first-live-stage) |
| [Late print miss](07-first-run.md) | A received trade through a superseded price that could have filled the old order under the model. The counter records the trade and affected quantity separately from booked fills. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [Ledger](07-first-run.md) | The account record of cash, position and fees from which profit and loss can be calculated. [Session account](../docs/session-file.md#end) |
| [Level (price level)](05-queue-and-fills.md) | One price on one side of the order book. Several resting orders can share the level. |
| [Level 2 (L2) and level 4 (L4)](08-how-a-backtest-misleads.md) | L2 groups displayed quantity by price. The proposed L4 model tracks individual orders and needs data about their insertion positions. [RFC 0007 D1](../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together) |
| [Limit order](01-what-a-maker-does.md) | An order that sets the most a buyer will pay or the least a seller will accept. |
| [Liquidation](08-how-a-backtest-misleads.md) | The fill model omits liquidation. The register lists it as one reason the venue can cancel an order. [RFC 0007 scope](../docs/rfc/0007-fill-models.md#implementation-work) · [HL-36](../docs/venues/hyperliquid.md#hl-36) |
| [Liquidity](01-what-a-maker-does.md) | Quantity someone can trade immediately at a stated price. A maker supplies it by resting an order. |
| [Logical receipt time (ts_local)](06-time.md) | The time assigned to an input on the strategy's timeline. Recorded order and clock bounds can raise it above the raw wall-clock receipt time. [RFC 0008 D4](../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |
| [Lot](04-prices-and-sizes.md) | One allowed increment of order size. |
| [Maker](01-what-a-maker-does.md) | The party whose resting order another trader takes. [HL-110](../docs/venues/hyperliquid.md#hl-110) |
| [Margin](08-how-a-backtest-misleads.md) | The fill model omits margin checks. The register covers order cancellation for insufficient margin. [RFC 0007 scope](../docs/rfc/0007-fill-models.md#implementation-work) · [HL-36](../docs/venues/hyperliquid.md#hl-36) |
| [Mark (mark price)](02-one-round-trip.md) | A price used to value inventory still held. The accounting examples use the midpoint. [Session account](../docs/session-file.md#end) |
| [Market data and public feed](06-time.md) | Public observations of trading, including quotes and trades. The feed carries those observations to the receiving process. |
| [Market impact](08-how-a-backtest-misleads.md) | Changes in other orders, prices or trades caused by a participant's own order. |
| [Market-data latency](06-time.md) | The time from a market event to its receipt. The recording measurement subtracts exchange time from the raw wall-clock receipt time. [RFC 0006 D4](../docs/rfc/0006-event-and-time-model.md#d4-model-market-data-order-and-report-latency-separately) |
| [Markout](03-adverse-selection.md) | A fill's value relative to a later midpoint, measured over a stated horizon. It is later midpoint minus fill price for a buy, with the subtraction reversed for a sell. |
| [Maximum absolute position](07-first-run.md) | The largest magnitude of the position held, treating positions of either sign alike. [Session account](../docs/session-file.md#end) · [RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [Midpoint (mid)](01-what-a-maker-does.md) | The average of the best bid and best ask. |
| [Millisecond (ms)](04-prices-and-sizes.md) | One thousandth of a second. |
| [Minimum net profit](07-first-run.md) | The lowest defined net valuation during the run, including the initial zero. Its timestamp records the first occurrence of a negative minimum. [Session account](../docs/session-file.md#end) · [RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [Minimum notional](07-first-run.md) | A threshold on the value of a submitted order, computed from price times size. [HL-27](../docs/venues/hyperliquid.md#hl-27) · [RFC 0007 D10](../docs/rfc/0007-fill-models.md#d10-validate-new-orders-at-arrival) |
| [Modify](07-first-run.md) | An instruction to change an existing order's price or remaining open quantity. [Session actions](../docs/session-file.md#action) |
| [Monotonic clock](06-time.md) | A clock that measures elapsed time without stepping backward. Adding its elapsed time to the process start wall time puts it on an epoch timeline. [RFC 0008 D4](../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |
| [Nanosecond (ns)](06-time.md) | One billionth of a second. One millisecond equals one million nanoseconds. |
| [Network (mainnet)](07-first-run.md) | The session records `mainnet` or `testnet`. The network and exact coin name determine the instrument ID. [Session start](../docs/session-file.md#start) · [RFC 0009 D1](../docs/rfc/0009-instrument-identity.md#d1-derive-an-id-from-the-venue-and-the-exact-symbol) |
| [Notional](02-one-round-trip.md) | The price multiplied by the quantity. Traded notional adds these amounts over fills on both sides. [Session account](../docs/session-file.md#end) |
| [One-tick spread](08-how-a-backtest-misleads.md) | A spread with no valid quote price strictly between the best bid and ask. |
| [Open order and open quantity](05-queue-and-fills.md) | A resting order can fill up to its open quantity, the amount still available after any earlier fills. |
| [Order latency](06-time.md) | The modeled interval from sending an action to its effect time. [RFC 0006 D4](../docs/rfc/0006-event-and-time-model.md#d4-model-market-data-order-and-report-latency-separately) |
| [Order priority](05-queue-and-fills.md) | The order in which resting quotes get access to incoming volume. [HL-6](../docs/venues/hyperliquid.md#hl-6) |
| [Order rejection reason](07-first-run.md) | A label describing why an instruction failed, such as a post-only order that would cross or a change naming an unknown order. [Session reports](../docs/session-file.md#report) · [RFC 0007 D8](../docs/rfc/0007-fill-models.md#d8-walk-visible-depth-for-our-ioc-and-marketable-gtc-orders) · [HL-15](../docs/venues/hyperliquid.md#hl-15) |
| [Order version](07-first-run.md) | The price and open quantity in force after placement or a successful change. A new version supersedes the previous terms. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [Out-of-order exchange time](06-time.md) | An update arrives with an exchange timestamp earlier than one already received. The strategy sees the updates in receipt order. [RFC 0008 D1](../docs/rfc/0008-paper-trading.md#d1-use-the-same-evidence-in-both-drivers) · [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |

## P–Z

| Term | Meaning |
| --- | --- |
| [Paper trading](09-from-backtest-to-paper.md) | Running a strategy on incoming public market data and submitting its order requests to a simulator. [RFC 0008 D5](../docs/rfc/0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live) |
| [Partial fill](05-queue-and-fills.md) | An execution that leaves some of the order's quantity open. |
| [Pending action](06-time.md) | A submitted action whose outcome the simulator has yet to establish from an eligible received event. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [Percentile (p50, p90, p99)](07-first-run.md) | In increasing order, count observations from one and take the first whose rank reaches the chosen percentage of the count. The report-wait summary uses the 50th, 90th and 99th percentiles. [Summary fields](../docs/usage.md#run-a-recording-backtest) |
| [Perpetual contract](04-prices-and-sizes.md) | The contract type covered by the register's price entries for significant figures and decimal places. [HL-23](../docs/venues/hyperliquid.md#hl-23) · [HL-24](../docs/venues/hyperliquid.md#hl-24) |
| [Place (placement)](07-first-run.md) | An instruction to create a new order at a stated price and size. [Session actions](../docs/session-file.md#action) |
| [Post-only (ALO)](05-queue-and-fills.md) | An order intended to add liquidity by resting. The crossing check determines whether it could trade immediately. [HL-15](../docs/venues/hyperliquid.md#hl-15) · [RFC 0007 D8](../docs/rfc/0007-fill-models.md#d8-walk-visible-depth-for-our-ioc-and-marketable-gtc-orders) |
| [Price grid](04-prices-and-sizes.md) | The set of valid prices for an order. |
| [Price-time priority](05-queue-and-fills.md) | Better-priced orders have priority. At a single price, older orders usually take precedence, subject to the applicable priority rules. [HL-6](../docs/venues/hyperliquid.md#hl-6) · [HL-8](../docs/venues/hyperliquid.md#hl-8) |
| [Print (public trade)](05-queue-and-fills.md) | A record that buyers and sellers traded a quantity at a price. |
| [Priority fee and queue jump](08-how-a-backtest-misleads.md) | A priority fee pays for preferential treatment of an order. A queue jump moves a newer order ahead of one waiting at its price. [HL-8](../docs/venues/hyperliquid.md#hl-8) · [RFC 0007 D5](../docs/rfc/0007-fill-models.md#d5-allow-fee-paying-alo-orders-to-jump-the-queue) |
| [Private order history](08-how-a-backtest-misleads.md) | The account's own sent instructions and received outcomes, including fills and cancellations. |
| [Private report](08-how-a-backtest-misleads.md) | A message to an account about its own order or fill. Its arrival provides evidence of what that account learned and when. |
| [Public-evidence floor](06-time.md) | The receipt time of a public event that establishes the modeled outcome is a lower bound on when the corresponding report can reach the strategy. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [Quantity (size)](01-what-a-maker-does.md) | The number of units an order offers to trade or a fill records as traded. |
| [Queue position and quantity ahead](05-queue-and-fills.md) | Position is an order's place among orders at the same price. The quantity ahead is the amount that has to trade or leave before its turn. |
| [Quote](01-what-a-maker-does.md) | A stated price and size at which a participant will buy or sell. A two-sided quote includes both a bid and an ask. |
| [Race](08-how-a-backtest-misleads.md) | Competing events whose order changes the outcome, such as a cancel and a trade against the order it would remove. [RFC 0007 D3](../docs/rfc/0007-fill-models.md#d3-share-trade-through-volume-in-price-time-order) |
| [Receipt order](06-time.md) | The order in which inputs reached the process. Replay follows that sequence so a decision uses the information available at the time. [RFC 0006 D1](../docs/rfc/0006-event-and-time-model.md#d1-admit-market-events-on-receipt-and-keep-both-timestamps) |
| [Recording](07-first-run.md) | Saved market-feed messages and records about the connection that supplied them. [RFC 0008 D5](../docs/rfc/0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live) |
| [Rejection](04-prices-and-sizes.md) | A refusal of an order instruction. A rejected placement leaves no order from that request. |
| [Report](04-prices-and-sizes.md) | A message that gives the outcome of an order instruction or reports a fill. [Session reports](../docs/session-file.md#report) |
| [Report latency](06-time.md) | The configured delay from an outcome's effect time toward its delivery. Waiting for received evidence or an earlier report on the same order can delay delivery further. [RFC 0006 D4](../docs/rfc/0006-event-and-time-model.md#d4-model-market-data-order-and-report-latency-separately) · [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [Report wait](07-first-run.md) | The extra time a delivered report waited beyond its configured latency. The summary expresses it in nanoseconds. [Summary fields](../docs/usage.md#run-a-recording-backtest) · [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [Request budget (allowance)](08-how-a-backtest-misleads.md) | A bound on how many requests can be made or on their combined weight. [HL-32](../docs/venues/hyperliquid.md#hl-32) · [HL-33](../docs/venues/hyperliquid.md#hl-33) |
| [Resting order](01-what-a-maker-does.md) | An order waiting in the book for another participant to trade with it. |
| [Round trip](02-one-round-trip.md) | A sequence of fills that opens a position and closes it again. |
| [Sealed session](09-from-backtest-to-paper.md) | A completed session whose final row has been written and whose raw files are available to check. [RFC 0008 D7](../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries) · [Session checks](../docs/session-file.md#writing-and-checking) |
| [Sequence number (seq)](07-first-run.md) | The position of an action, report, gap or timer row among the ordered events written to a session. [RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [Session and session file](07-first-run.md) | A session covers one strategy run. Its file records the settings, the sequence of actions and reports, and the account at the end of a completed run. [RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [Signed fee](02-one-round-trip.md) | The sign specifies the direction of the fee payment. Subtracting a negative fee adds its rebate to net profit. [Session reports](../docs/session-file.md#report) · [HL-29](../docs/venues/hyperliquid.md#hl-29) |
| [Simulator](05-queue-and-fills.md) | A program that models how an order would be handled and generates the corresponding outcomes. [RFC 0008 D5](../docs/rfc/0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live) |
| [Size precision](04-prices-and-sizes.md) | How finely the units traded in a market can be divided when specifying an order quantity. |
| [Spread](01-what-a-maker-does.md) | The best ask minus the best bid, expressed in price units. |
| [Standard output and standard error](07-first-run.md) | Standard output (stdout) carries a command's regular results. Standard error (stderr) carries separate messages such as timing diagnostics. |
| [Strategy](07-first-run.md) | The code that decides which order instructions to issue from the information it has. |
| [Strict trade-through](05-queue-and-fills.md) | The current fill rule requires an opposing trade at a price beyond the resting quote. A trade at the quote gives zero under this rule. [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0007 D3](../docs/rfc/0007-fill-models.md#d3-share-trade-through-volume-in-price-time-order) |
| [Subscription history](07-first-run.md) | Trades sent again when a subscription starts. The recording reader uses the connection cutoff to distinguish pre-connection history from live trades. [HL-81](../docs/venues/hyperliquid.md#hl-81) · [RFC 0008 D2](../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [Taker](01-what-a-maker-does.md) | The party who trades against someone else's resting order. [HL-110](../docs/venues/hyperliquid.md#hl-110) |
| [Testnet](08-how-a-backtest-misleads.md) | A separate network for exercising the order path, including signing and responses. [RFC 0008 D8](../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) |
| [Tick](04-prices-and-sizes.md) | The step from one valid price to the next at that part of the grid. |
| [Timer](07-first-run.md) | A request for the strategy to receive a callback at a specified time. [RFC 0008 D3](../docs/rfc/0008-paper-trading.md#d3-give-the-live-loop-a-deterministic-order-of-work) · [RFC 0008 D6](../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [Validation](04-prices-and-sizes.md) | Checking a proposed order against the applicable constraints before accepting it. |
| [Venue](04-prices-and-sizes.md) | The market where orders are accepted, matched and reported. |
| [Wall clock](06-time.md) | A clock that gives calendar time. A correction can move it forward or backward. [RFC 0008 D4](../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |

## Reading a fill

A maker starts flat and bids for 2 units at 99 dollars each. A seller
takes 1 unit. The maker's new position is `0 + 1 = 1` unit, and its bid
has `2 − 1 = 1` unit still open. One second after the fill, the midpoint
is 97. The buy has a one-second markout of `97 − 99 = −2` dollars per
unit before fees. [Partial fills](05-queue-and-fills.md) · [Markouts](03-adverse-selection.md)

## Check yourself

1. Which trader supplied liquidity?
2. Which quantity would disappear if the maker canceled the rest of the
   bid before another trade?
3. What two prices give the markout, and did the maker sell at either
   price in this example?

## Answers

1. The maker supplied liquidity by leaving the bid in the book.
2. The one open unit would leave the book. The maker would still hold
   the one unit it had bought.
3. The fill price was 99 and the later midpoint was 97. Their difference
   for a buy is `97 − 99 = −2` dollars per unit. The maker has made no sale.
