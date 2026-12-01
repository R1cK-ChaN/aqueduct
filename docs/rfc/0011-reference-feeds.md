# RFC 0011: Reference feeds on the strategy timeline

- Status: accepted (2026-11-30)
- Date: 2026-11-30
- Applies to: recording backtests in `hl-backtest`, `hl-run`, `hl-codec` and the example strategies

A strategy quoting a Hyperliquid perpetual can use a price from another
market once that price has reached the recorder. This RFC specifies how to
replay those observations alongside the quoted market. Whether one market
leads the other is a research question. The first reference feed uses
private Binance USDⓈ-M futures recordings. The decoder can be public and
its tests use synthetic frames. [RFC 0006 D6][timeline] · [RFC 0010 D1][dataset]

## Decisions

### D1. Quote one instrument and watch an ordered list of references

The recording backtest takes one Hyperliquid coin and values one account.
Its session identifies the quoted coin and instrument. [Recording reader][files] ·
[Accounting adapter][pnl] · [Session start][start]

**Our choice.** Keep that coin as the quoted instrument. The user may
supply zero or more reference instruments in order, each named by venue
and symbol. The first venue is `binance-usdm-futures`. Select the exact
symbol and derive its id under the existing naming rule. [RFC 0009 D5][naming] ·
[BN-9][bn9] · [BN-18][bn18]

One account can watch several markets while quoting one instrument.
Treating every reference as tradable would require simulating its orders
and accounting for its position as well.

### D2. Deliver references through the market callback

A `MarketEvent` carries an `InstrumentId`. The host already passes
`Event::Market` to `Strategy::on_event`, and the fixed-spread quoter
selects events by instrument. [Event types][events] · [Strategy host][host] ·
[Fixed-spread quoter][fixed]

**Our choice.** Deliver each reference as an ordinary `Event::Market`
with that reference's id. When book ticker and partial depth both
supply a best quote for the same symbol, deliver both in receipt order.
The callback identifies the instrument and carries no stream tag. A
later receipt can have an earlier `ts_exch`. The two quotes use the same
venue clock, so a strategy that wants the newest quote can retain the
one with the greater `ts_exch`. The example strategy makes that choice.
[Event types][events] · [BN-14][bn14]

The existing `Strategy` trait, event fields and `Context` suffice. The
strategy decides whether to compute a midpoint and how old a price it
will use. A host-maintained latest price would make those choices for
every strategy.

### D3. Convert recorded Binance frames to best quotes and trades

The recorder can subscribe to either futures route. It stores outgoing
subscription requests as `SentText` records. The quoted reader currently
emits best bid and offer (BBO) updates, admitted trades and gaps. [Recorder configuration][recorder] ·
[BN-6][bn6] · [BN-8][bn8] · [RFC 0002 D2][raw] · [Record converter][converter]

**Our choice.** Add a Binance module to `hl-codec`. Decode the three
payloads into typed venue records, retaining every depth level and ignoring
unrecognized fields. The reader applies the run's selection to these records.
This follows the codec's existing division between decoding and event
conversion. [RFC 0003 D1][layers] · [BN-13][bn13] · [BN-23][bn23]

| Decoded record for a selected symbol | Strategy event |
| --- | --- |
| `bookTicker` | Emit a `Bbo` with the bid and ask prices and their respective quantities. [BN-19][bn19] |
| `depthUpdate` | Examine the subscription requests recorded for this symbol on this connection. If they show partial depth and no diff depth, take the highest bid and the lowest ask across the supplied levels, retaining the quantity at each chosen price. Emit a `Bbo`. In every other case skip and count the record. [BN-8][bn8] · [BN-9][bn9] · [BN-20][bn20] · [BN-21][bn21] · [BN-25][bn25] |
| `aggTrade` | Emit a `Trade` with `tid` from `a`, price from `p` and the full quantity `q`. Set the aggressor to sell when `m` is true and to buy when it is false. [BN-22][bn22] · [BN-24][bn24] |

Use only subscription requests recorded on this connection by the depth
record's position. Carry that evidence across a rotation. A reconnect
starts a new subscription history. If the recording lacks the connection's
subscription requests, skip every `depthUpdate` from that connection.
A mid-connection excerpt or a rotated file supplied without its
predecessors can lack those requests. They could include a diff
subscription for the same symbol. Count each skipped depth update for
its selected reference. The reader can still convert `bookTicker` and
`aggTrade` on receipt. For aggregate trades the history on a new
subscription is unverified, so the reader has no basis for applying the
quoted venue's history cutoff.
[RFC 0002 D2][raw] · [RFC 0002 D5][lifecycle] · [BN-21][bn21] · [BN-26][bn26]

Skip subscription acknowledgements, unknown event types and records
for symbols outside the run. Count each record once in its category
across all reference streams. A payload invalid for its event type
produces no event and counts once as a reference decode error. These
four totals account for records that may identify no configured
reference. [Record converter][converter] ·
[D8](#d8-record-the-references-in-the-session-and-summary)

`MarketEvent::ts_exch` currently describes Hyperliquid block time.
For a reference BBO it records the venue's transaction time, and for a
reference trade it records the venue's trade time. Leave `E` in the raw
recording and convert `T` from milliseconds to nanoseconds by multiplying
by 1,000,000. [Event types][events] · [BN-14][bn14] · [BN-27][bn27]

Emit each qualifying BBO in receipt order even when both book streams
cover one reference. Choosing a single stream or discarding an older
exchange timestamp would hide a quote the strategy could have seen.
Treating every depth update as a partial book could turn a diff into a
fictitious best quote. Keeping all levels in the typed record leaves
depth delivery to a later decision. [BN-10][bn10] · [BN-11][bn11] ·
[BN-12][bn12] · [BN-21][bn21]

### D4. Derive reference receipt time from the recorder clocks

RFC 0008 defines the anchored process time `P`, its fallback for legacy
files and the exchange-time floor on the quoted chain. The current driver
also rejects any market input whose local time precedes its exchange
time. [RFC 0008 D4][clock] · [Record converter][converter] · [Replay driver][driver]

**Our choice.** For each reference stream, let
`P = process_start_wall_ns + recv_mono_ns` and set
`R = max(recv_wall_ns, P, previous_R)` in nanoseconds. Use the legacy
anchor fallback from RFC 0008 D4 when needed. `previous_R` is the local
time of the preceding event in this stream. Omit it only for the stream's
first event. At a chain boundary, take the new file's clock anchor and
carry the previous event's local time forward as the floor. A restart
with an earlier clock can then produce a tie while preserving receipt order.
For a record that only increments a counter, use the same receipt-time
formula to decide whether it falls within the quoted stop. Only an
emitted event updates `previous_R`.
[RFC 0008 D4][clock] · [Record converter][converter]

Deliver at `ts_local = R`. The driver enforces `ts_local >= ts_exch`
only on the quoted stream, where the RFC 0008 D4 rule still applies.
For a reference event either clock can be ahead. Raising its receipt
time to the venue timestamp would let a clock offset change when the
strategy saw the event. The driver checks that `ts_local` never
decreases across the entire merged input.
[RFC 0006 D6][timeline] · [RFC 0008 D4][clock] · [BN-14][bn14]

### D5. Merge source streams by local time

Standalone replay checks the requested network and accepts at most one
named quoted source. RFC 0008 defines how file sequence, competing chain
heads and unnumbered files determine file order. RFC 0006 requires
multi-source ties to preserve source identity and sequence.
[Recording reader][files] · [RFC 0008 D5][chains] ·
[RFC 0006 D2][ties]

**Our choice.** In a recording backtest, classify each file by the URL
in its `file_open` header. Files with a Hyperliquid URL form one quoted
stream. Keep all existing quoted-file checks and ordering rules. Every
quoted file must match the requested network, and the set may name at
most one source. A Binance futures stream file must have a nonempty
header `source`, even if it has no `file_seq`. A missing reference
source or an unrecognized URL fails the
run with an error naming the file. [File header][header] · [Recording reader][files] ·
[HL-40][hl40] · [BN-6][bn6]

Group Binance files by `source` so each reference stream has a stable
name across rotations and restarts. Within each group use RFC 0008 D5's
chain order. Each unnumbered file forms its own chain and competes with
the other chain heads by header wall time and path. Changing chains
replaces the clock anchor and preserves the stream's local-time floor
under D4. [RFC 0008 D5][chains] · [Recording reader][files]

Merge the streams in increasing `R`. At equal `R`, take the quoted
stream first, then reference streams in byte order of their source names.
Within a stream retain the ordered file, record and payload sequence.
For callbacks from a single reference gap, use the user's reference
order under D7. Exchange-time sorting could expose a later arrival early.
Making each file a stream would let rotation change the order of tied
inputs. [RFC 0006 D2][ties] · [RFC 0006 D6][timeline]

#### Worked example of two receipts

Both instruments, quotes and times below are synthetic. All times are
milliseconds from a common origin after timestamp conversion. These are
the first inputs on their respective streams.

| Input | Best bid / ask | `ts_exch` | `recv_wall` | `P` | Delivery `R` |
| --- | --- | ---: | ---: | ---: | ---: |
| Reference `SYNTHUSDT` | 41 / 43 | 112 | 105 | 106 | 106 |
| Quoted `SYNTH` | 40 / 42 | 100 | 108 | 107 | 108 |

At 106 the strategy sees the reference BBO. Its exchange time of 112
stays on the event. At 108 it sees the quoted BBO for the first time.
Sorting the two exchange stamps would have shown it the quoted BBO first,
before that input arrived.

### D6. Use only the quoted stream as matching evidence

Today the driver offers every admitted input to the simulator before its
strategy callback. A qualifying event can prove pending actions across
instruments on the simulator's modeled exchange clock. The accounting
adapter selects marks by instrument. [Replay driver][driver] ·
[RFC 0008 D2][evidence] · [Accounting adapter][pnl]

**Our choice.** A reference input closes earlier local times. Before its
strategy callback, the driver delivers already determined reports and
fires timers due strictly before its `R`. Reports and timers tied at
`R` follow all market and gap inputs there, with reports ahead of timers.
The strategy can submit a quoted order from the reference callback.

The driver calls the simulator's market-input method
(`SimGateway::on_market_event`) only for the quoted stream. Even a
reference trade past a pending order's effect time cannot establish
what happened to the order on Hyperliquid. Only quoted inputs supply
matching evidence, update simulated best prices, mark the ledger or
count toward the quoted instrument's events.
[RFC 0006 D6][timeline] · [RFC 0008 D2][evidence] · [RFC 0008 D3][schedule] · [RFC 0008 D4][clock]

Use the quoted stream's inclusive stop, derived from its final complete
record, even if that record emits no event. Its position is
`end.last_raw`. Deliver reference inputs before the first quoted input
and through the stop, including ties there. Later reference records stay
in the manifest's files and contribute no callbacks or counts. Letting
one extend the run could fire a timer after the quoted recording ended.
[RFC 0008 D7][boundaries] · [Record converter][converter]

### D7. Deliver gaps to every reference on the affected venue

The quoted reader derives a gap's time and raw position from the lifecycle
record, the new header at a process change, or the last complete record at
truncation. The quoted strategy can request cancellation in its callback.
[RFC 0008 D4][clock] · [RFC 0008 D7][boundaries] · [Record converter][converter]

**Our choice.** Disconnect, shutdown, recorded drop, process change and
truncation cause gaps on both kinds of stream.
For a reference stream, deliver one `FeedGap` callback for every
configured reference on that stream's venue, in the user's reference
order. All callbacks for this gap share the same local time and raw
position. Derive them from the stream's own stamps and file position as
for a quoted gap, including the header for a header-only truncation.
[RFC 0008 D4][clock] · [Record converter][converter]

The configured references determine the recipients even before the
reader sees a subscription or a frame for a symbol. A list built from
observed traffic could miss an affected instrument. The strategy decides
how to respond to each callback through the reference path in D6. A
quoted gap concerns only the quoted instrument and follows its existing
path. Automatic withdrawal would impose one response even on a strategy
that could still use another input.
[RFC 0008 D4][clock] · [RFC 0008 D7][boundaries]

### D8. Record the references in the session and summary

The session already names the quoted instrument, and each gap row carries
its affected instrument and raw position. RFC 0009 sets the precedent for
an optional input to select a new session version. [Session start][start] ·
[Session gap][gap] · [RFC 0009 D7][versions]

**Our choice.** With zero references, write today's session and summary
bytes, including v1 without dated rules and v2 with them. With at least
one reference, write integer `schema_version` 3. After `sim`, write
`rules` and then `references`. Use the quoted instrument's usual rule
version objects, or `[]` if no rules file was loaded. The `references`
array is nonempty and follows the user's order. Each object contains
`venue`, `symbol` and `instrument`, in that order. Write the
venue and symbol as text and the derived id as a canonical decimal
integer string. [Session encoding][encoding] · [RFC 0009 D7][versions]

List the quoted files first in the manifest, followed by each reference
stream's files in [D5](#d5-merge-source-streams-by-local-time) order.
A raw position's zero-based `file_index` indexes that list. The record
index and gap-row fields keep their existing meanings. The checker uses
the manifest, full-file hashes and headers to rebuild the streams. A
reference file can contain records past the stop. The sole `end.last_raw`
points to the quoted stream's final complete record, so the checker can
reproduce the run boundary without a field for the reference tail. It
replays through the quoted stop and compares regenerated rows in order,
field by field and in canonical bytes. [Session gap][gap] ·
[Session end][end] · [Session checker][checker] · [RFC 0008 D8][check]

In the stdout summary, insert one member, `reference_counts`, before
`pnl` only when references are present. It is an object with two
fields in order. All counts are nonnegative JSON integers, including
zero, and cover records through the quoted stop.

1. `per_reference` is an array with one entry per configured reference
   in the user's order. Write `venue`, `symbol`, `instrument` as in
   `start`, then `bbo`, `trades`, `gaps`, `skipped_depth_updates`.
   The first three counts are delivered best-price events from either
   book stream, trades and gap callbacks. The fourth counts decoded
   `depthUpdate` records for this reference that D3 could not convert.
2. `all_streams` is one object for all reference streams together. Write
   `acknowledgements`, `unknown_event_types`, `unselected_symbol_records`,
   `decode_errors`, in that order. Count each subscription acknowledgement,
   unknown event, decoded record for a symbol outside the run, or invalid
   payload once in the corresponding field. These totals need no
   instrument id and are separate from the quoted reader's counts.

The two receipts in the worked example give this value for `reference_counts`.

```json
{
  "per_reference": [
    {"venue":"binance-usdm-futures","symbol":"SYNTHUSDT","instrument":"3788510794","bbo":1,"trades":0,"gaps":0,"skipped_depth_updates":0}
  ],
  "all_streams": {"acknowledgements":0,"unknown_event_types":0,"unselected_symbol_records":0,"decode_errors":0}
}
```

This layout lets a reader identify a reference from stdout alone.
Omitting the optional fields when the run has no references preserves
existing session and summary bytes. [Current summary][summary] ·
[RFC 0009 D7][versions]

### D9. Defer reference feeds in paper trading

The paper process stamps admissions for one source under the lock used to
close a local time. Its checker replays the process's own recording.
[RFC 0008 D4][clock] · [Paper admission][admission] · [RFC 0008 D8][check]

**Our choice.** A paper process with two connections must fix the input
order while running and reproduce it byte for byte on replay of its own
recordings. A later decision must answer three questions.

- Does a single admission lock stamp every source?
- How can the scheduler close a time if a source is silent for seconds?
  [BN-15][bn15]
- Can the live process produce the source-name tie order in
  [D5](#d5-merge-source-streams-by-local-time), or must it record a common
  admission order and use that on replay?

Until that decision, `hl-live` gains no reference setting. An offline
reader has the next input or end of stream available when it closes a
time. Enabling two live connections on the strength of that offline rule
would leave the order of a quiet timer and an incoming frame unresolved.
[RFC 0008 D3][schedule] · [RFC 0008 D4][clock]

### D10. Implement the backtest before paper

RFC 0009 assigns the naming rule to the codec when reference-data work
starts. The recording CLI currently runs the fixed-spread strategy.
[RFC 0009 D6][identity-steps] · [Recording backtest usage][usage]

**Our choice.** Split the work into the four issues below. The codec can
be tested against synthetic input before the reader schedules anything.
The driver and checker can then agree on the same run before a new
strategy exercises it. Bundling paper capture with these changes would
make the offline path wait for the unresolved live ordering decision.

## Implementation order

### Step 1. Add the Binance codec

Implement the three typed records, acknowledgement and unknown-event
handling, and recognition of the futures URLs. Implement the instrument
id from RFC 0009 D5, pin its test vector and check case and venue changes.
Use synthetic frames for every Binance test, including distinct `E` and
`T` values, extra fields, a malformed known record and depths with
multiple levels. Run the raw-record encoder tests and compare
single-source replay output with its pre-step fixtures.
Both the encoded records and the replay output must be byte-identical.
[BN-6][bn6] · [D3](#d3-convert-recorded-binance-frames-to-best-quotes-and-trades) ·
[RFC 0009 D5][naming] · [RFC 0010 D1][dataset]

This step is implemented in [`hl_codec::binance`](../../crates/hl-codec/src/binance/mod.rs).

### Step 2. Read, merge and check the streams

Group files, convert records, merge the streams and deliver events and
gaps under D3 through D7. This step first produces reference market
events. Amend the rustdoc for `MarketEvent::ts_exch` and the corresponding
`hl-types` timestamp descriptions to distinguish Hyperliquid block time
from reference transaction or trade time. Implement the v3 session and
checker and the two-part stdout member in D8. [Event types][events] ·
[Timestamp][timestamp] · [Shared types][types]

- Exercise both quoted-file identity checks, an unknown URL, a Binance
  header missing `source` and an unnumbered reference file. Check that
  file errors name the file. At a reference restart with an earlier
  clock, check the new header's anchor and the preceding stream event's
  floor. Reproduce the worked example and ties across sources and a
  rotation. Accept `ts_local < ts_exch` only for a reference input and
  reject a decrease in the merged input's `ts_local`.
- Check the conversion of `T` to nanoseconds, both aggressor sides and
  best prices on unsorted levels. Test partial-only, diff-only and mixed
  subscriptions. Omit the file containing the requests from a rotation,
  then restore it. Check that missing requests suppress only depth and
  that a reconnect requires its own evidence. When both book streams
  qualify, verify two callbacks with the same instrument id in receipt
  order even when the second `ts_exch` is older.
- Put a reference trade past a pending order's effect time and a
  reference BBO at a different price from the quoted book. Check the
  reference callbacks, ordering of earlier and tied reports and timers,
  and that only quoted inputs reach the simulator's market-input method.
  Verify the pending order, simulated best prices, fills, ledger mark and
  quoted event counts.
- Exercise the D7 causes, including a shutdown before a configured
  symbol has appeared. Check a callback and gap row for every reference
  on that venue in user order at the same time and raw position. Check
  the four counters per reference and the four totals across reference
  streams, including one record in each skip category.
- Include reference records before the first quoted input, at the stop
  and after it. End the quoted stream on a record that emits no event.
  Include acknowledgements at and after the stop. Check `end.last_raw`
  against the final quoted record, the manifest against the complete
  files, and callbacks and counts against the inclusive stop. Replay v3
  with and without dated rules and compare regenerated session rows byte
  for byte. Check D8's stdout field order and compare stdout bytes across
  repeated runs. [Session check][check]

Keep RFC 0002 raw records and file headers byte-identical. With zero
references, compare stdout and v1 and v2 sessions byte for byte with the
pre-step fixtures using the same inputs, settings and recorded build
identity. [RFC 0002 D2][raw] · [RFC 0009 D7 compatibility tests][compatibility]

### Step 3. Expose the run and exercise it with a strategy

Add repeatable `--reference <venue>:<symbol>` to `hl-backtest run` and a
`--strategy` selector. Keep `fixed_spread` as the default. Add
`ReferenceMidQuoter`, selected by `reference_mid`, to exercise the
two-venue path. For its reference instrument it keeps the BBO with the
greater `ts_exch` across the two book streams. It quotes the Hyperliquid
instrument around that BBO's midpoint only while the time since that
BBO's local receipt is within the configured maximum age. A later receipt
of an older quote cannot replace the BBO or refresh its age. The quoter
rounds bids down and asks up under RFC 0009 D8. Before submitting a
price, it checks the last Hyperliquid best price it saw on the opposite
side. A bid must be below the ask, and an ask above the bid. A gap on
either instrument makes it request cancellation of its quoted orders.
[RFC 0009 D8][rounding]

Document the flags and example in the usage guide. Run the CLI on a
synthetic two-venue recording. Deliver a newer quote followed by an older
one from the other book stream and check the retained midpoint and age
at and past the limit. Exercise outward rounding, the crossing check
and both instruments' gap callbacks. Replay the session with the
recorded strategy and settings. Run the previous CLI invocation with
no references and compare its stdout and session bytes
with the pre-step fixtures at the same build identity. [Recording backtest usage][usage]

### Step 4. Decide paper admission, then implement it

Amend this RFC to answer [D9](#d9-defer-reference-feeds-in-paper-trading)
before implementing multi-source paper capture. Check a tie, a silent
source and a deadline against replay of the process's own recordings.
Require byte-identical decision and boundary rows under the session
comparison rules. Compare the existing single-source path with its
fixtures at fixed build identity as well. [RFC 0008 D8][check]

## Later work

- Record the connection's subscription roster in each `file_open`
  header so a rotated file can identify its depth subscriptions on its own.
- Deliver depth beyond the best level to strategies using the levels
  retained in D3's typed record.
- Resolve D9's live admission and replay questions before adding
  multi-source paper trading in step 4.

[timeline]: 0006-event-and-time-model.md#d6-merge-the-feeds-the-strategy-sees-by-local-time
[ties]: 0006-event-and-time-model.md#d2-break-ties-by-kind-of-work-source-and-sequence
[dataset]: 0010-public-recording-dataset.md#d1-what-we-publish
[naming]: 0009-instrument-identity.md#d5-name-binance-usd-m-futures-instruments
[identity-steps]: 0009-instrument-identity.md#d6-implement-after-both-paper-trading-changes-merge
[versions]: 0009-instrument-identity.md#record-the-versions-in-the-session
[compatibility]: 0009-instrument-identity.md#tests-the-implementation-must-pass
[rounding]: 0009-instrument-identity.md#d8-let-a-strategy-read-the-rules-in-force
[layers]: 0003-hyperliquid-market-data-decoding.md#d1-two-layers-venue-records-then-events
[raw]: 0002-raw-recording-format.md#d2-record-layout
[lifecycle]: 0002-raw-recording-format.md#d5-connection-lifecycle-is-recorded-in-the-same-file
[evidence]: 0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect
[schedule]: 0008-paper-trading.md#d3-give-the-live-loop-a-deterministic-order-of-work
[clock]: 0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines
[chains]: 0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live
[boundaries]: 0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries
[check]: 0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order
[encoding]: ../session-file.md#encoding-and-ordering
[start]: ../session-file.md#start
[gap]: ../session-file.md#gap
[end]: ../session-file.md#end
[checker]: ../../crates/hl-backtest/src/session.rs
[usage]: ../usage.md#run-a-recording-backtest
[hl40]: ../venues/hyperliquid.md#hl-40
[bn6]: ../venues/binance.md#bn-6
[bn8]: ../venues/binance.md#bn-8
[bn9]: ../venues/binance.md#bn-9
[bn10]: ../venues/binance.md#bn-10
[bn11]: ../venues/binance.md#bn-11
[bn12]: ../venues/binance.md#bn-12
[bn13]: ../venues/binance.md#bn-13
[bn14]: ../venues/binance.md#bn-14
[bn15]: ../venues/binance.md#bn-15
[bn18]: ../venues/binance.md#bn-18
[bn19]: ../venues/binance.md#bn-19
[bn20]: ../venues/binance.md#bn-20
[bn21]: ../venues/binance.md#bn-21
[bn22]: ../venues/binance.md#bn-22
[bn23]: ../venues/binance.md#bn-23
[bn24]: ../venues/binance.md#bn-24
[bn25]: ../venues/binance.md#bn-25
[bn26]: ../venues/binance.md#bn-26
[bn27]: ../venues/binance.md#bn-27
[recorder]: ../../crates/hl-recorder/example.toml
[header]: ../../crates/hl-codec/src/rawlog/file_open.rs
[files]: ../../crates/hl-backtest/src/recording.rs
[converter]: ../../crates/hl-run/src/recording.rs
[driver]: ../../crates/hl-run/src/lib.rs
[pnl]: ../../crates/hl-run/src/pnl.rs
[events]: ../../crates/hl-types/src/event.rs
[timestamp]: ../../crates/hl-types/src/time.rs
[types]: ../../crates/hl-types/src/lib.rs
[host]: ../../crates/hl-strategy/src/host.rs
[fixed]: ../../crates/hl-strategy/src/fixed_spread.rs
[summary]: ../../crates/hl-backtest/src/summary.rs
[admission]: ../../crates/hl-live/src/admission.rs
