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
with that reference's id. Use the existing `Strategy` trait, `hl-types`
and `Context`. The strategy decides which observations to use, whether
to compute a midpoint and how old a price it will use. A host-maintained
latest reference price in `Context` would make those choices for every
strategy.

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

Use only subscription evidence available by the depth record's position.
Carry it across a rotation on the same connection. A reconnect needs its own
requests. If a recording starts mid-connection and the available requests
cannot establish partial depth alone for that symbol, count the record
as skipped. Admit selected aggregate trades on receipt. The subscription
history for that feed is unverified, so the reader has no basis for
applying the quoted venue's history cutoff here.
[RFC 0002 D2][raw] · [RFC 0002 D5][lifecycle] · [BN-21][bn21] · [BN-26][bn26]

Skip and count a subscription acknowledgement, an unknown event type or a
record for a symbol outside the run's references. A payload invalid for
its event type increments the decode-error count once and produces no
event, as in the quoted reader. For each converted quote or trade set
`ts_exch` to the payload's `T` converted to nanoseconds. Leave `E` in
the raw recording. [Record converter][converter] · [BN-14][bn14]

This gives a strategy the best prices and trades available in its input
files. Choosing a single stream for the user would discard usable recorded
data. Treating every depth update as a partial book could turn a diff into
a fictitious best quote. Keeping all levels in the typed record leaves
depth delivery to a later decision. [BN-10][bn10] · [BN-11][bn11] ·
[BN-12][bn12] · [BN-21][bn21]

### D4. Derive reference receipt time from the recorder clocks

RFC 0008 defines the anchored process time `P`, its fallback for legacy
files and the exchange-time floor on the quoted chain. The current driver
also rejects any market input whose local time precedes its exchange
time. [RFC 0008 D4][clock] · [Record converter][converter] · [Replay driver][driver]

**Our choice.** Within a recorded reference chain, let
`P = process_start_wall_ns + recv_mono_ns` and set
`R = max(recv_wall_ns, P, previous_R)` in nanoseconds. The last term is
the preceding event's `R`, omitted for the first event. Deliver at
`ts_local = R`, including when `ts_exch` is later. Keep RFC 0008 D4 on
the Hyperliquid chain. Taking the maximum with the reference venue's
timestamp would let an offset on its clock change when the strategy saw the event.
[RFC 0006 D6][timeline] · [RFC 0008 D4][clock] · [BN-14][bn14]

### D5. Merge source streams by local time

Standalone replay checks the requested network and accepts at most one
named quoted source. RFC 0008 defines how file sequence, competing chain
heads and unnumbered files determine file order. RFC 0006 requires
multi-source ties to preserve source identity and sequence.
[Recording reader][files] · [RFC 0008 D5][chains] ·
[RFC 0006 D2][ties]

**Our choice.** Classify each input file by its `file_open` header.
All files with a Hyperliquid URL form one quoted stream in today's file
order. Group files with a Binance futures stream URL by header `source`.
Each such group is one reference stream and uses the same chain-ordering
rules internally. Any other URL fails the run with an error naming the
file. [File header][header] · [RFC 0008 D5][chains] · [HL-40][hl40] · [BN-6][bn6]

Merge the streams in increasing `R`. At equal `R`, take the quoted
stream first, then reference streams in byte order of their source names.
Within a stream retain its position in ordered file, record and payload
sequence. The user's instrument list can therefore have a different order
from simultaneous callbacks. All the keys for the merge come from the
recordings. Exchange-time sorting could expose a later arrival early.
Making each file a stream would let rotation change the order of tied
inputs. [RFC 0006 D2][ties] · [RFC 0006 D6][timeline]

#### Worked example of two receipts

Both instruments, quotes and times below are synthetic. All times are
milliseconds from a common origin after timestamp conversion. These are
the first inputs on their respective chains.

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

**Our choice.** A reference input advances local time. Deliver already
determined reports and fire timers due strictly before its `R` first.
Work tied at `R` follows all market and gap inputs there, with reports
ahead of timers. The strategy can submit actions from the callback.
The driver bypasses `hl-sim` for the reference input. Only the quoted
stream can prove an action, produce a simulated fill or update simulated
best prices. Omit reference inputs from ledger marks and the quoted
instrument's event counts.
[RFC 0006 D6][timeline] · [RFC 0008 D2][evidence] · [RFC 0008 D3][schedule] · [RFC 0008 D4][clock]

Use the quoted stream's inclusive stop, derived from its final complete
record, even if that record emits no event. Deliver reference inputs before
the first quoted input and through the stop, including ties there.
Exclude later reference inputs. A reference trade cannot establish whether
a Hyperliquid order filled. Letting a reference file extend the run could
fire a timer after the quoted recording ended.
[RFC 0008 D7][boundaries] · [Record converter][converter]

### D7. Deliver gaps for the instruments a stream carries

The quoted reader derives a gap's time and raw position from the lifecycle
record, the new header at a process change, or the last complete record at
truncation. The quoted strategy can request cancellation in its callback.
[RFC 0008 D4][clock] · [RFC 0008 D7][boundaries] · [Record converter][converter]

**Our choice.** A disconnect, recorded drop, process change or truncation
on a reference stream delivers one `FeedGap` for each configured reference
instrument whose data that stream carries. Derive the gap time from that
stream's own stamps using the quoted reader's rule, including the header
for a header-only truncation. The strategy decides how to respond to
that instrument's gap. The simulator ignores it. A quoted gap keeps its
existing behavior and says nothing about reference coverage.
A run-wide gap or automatic withdrawal would impose
one response even on a strategy that could still use another input.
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
the manifest, file hashes and headers to rebuild the streams, replays the
recorded configuration through the quoted stop, and compares regenerated
rows in order, field by field and in canonical bytes. [Session gap][gap] ·
[Session end][end] · [Session checker][checker] · [RFC 0008 D8][check]

In the stdout summary, insert one member, `reference_counts`, before
`pnl` only when references are present. It is an array in the user's
order. Each entry begins with the three reference identity fields in the
same order as in `start`. Then write `bbo`, `trades`, `gaps` and
`skipped_records`, in that order. Each is a nonnegative JSON integer.
`bbo` counts best-price events from either book stream admitted under D3.
The two receipts in the worked example give this single entry.

```json
{"venue":"binance-usdm-futures","symbol":"SYNTHUSDT","instrument":"3788510794","bbo":1,"trades":0,"gaps":0,"skipped_records":0}
```

This layout lets a reader identify a reference from stdout alone. Adding
empty reference arrays to all runs would change existing session and
summary bytes for an input the user never supplied. [Current summary][summary] ·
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
Use synthetic frames for every Binance test, including extra fields, a malformed known
record and depths with multiple levels. Run the raw-record encoder tests
and compare single-source replay output with its pre-step fixtures.
Both the encoded records and the replay output must be byte-identical.
[BN-6][bn6] · [D3](#d3-convert-recorded-binance-frames-to-best-quotes-and-trades) ·
[RFC 0009 D5][naming] · [RFC 0010 D1][dataset]

### Step 2. Read, merge and check the streams

Group files, convert records with the connection's subscription evidence,
derive local times, merge streams and deliver events and gaps under D3
through D7. Implement the v3 session, summary and offline checker under
D8. Compare no-reference stdout and v1 and v2 session fixtures byte for
byte, with the same inputs, settings and recorded build identity.
[RFC 0009 D7 compatibility tests][compatibility]

Test partial-only, diff-only, mixed and unknown subscriptions, a rotation
and a reconnect. Check the best-price selection on unsorted levels and
both aggressor sides. Reproduce the worked example and ties across
sources and a rotation. Put a reference trade past a pending order's
effect time and a reference BBO at a different price from the quoted
book. Check the callbacks, quoted best prices, pending order, ledger mark
and separate counts. Exercise a gap on a shared source and reference
inputs before the first quoted event, at the stop and after it. Check v3
with and without rules, including manifest positions. Replay twice and
compare the bytes. [Session check][check]

### Step 3. Expose the run and exercise it with a strategy

Add repeatable `--reference <venue>:<symbol>` to `hl-backtest run` and a
`--strategy` selector. Keep `fixed_spread` as the default. Add
`ReferenceMidQuoter`, selected by `reference_mid`, to exercise the
two-venue path. It quotes the Hyperliquid instrument around the midpoint
of a reference BBO. It quotes only after receiving the reference and
only while the time since its local receipt is within the configured
maximum age. It rounds bids down and asks up under RFC 0009 D8.
Before submitting a price, it checks the last Hyperliquid best price
it saw on the opposite side. A bid must be
below the ask, and an ask above the bid. A gap on either instrument makes
it request cancellation of its quoted orders. [RFC 0009 D8][rounding]

Document the flags and example in the usage guide. Run the CLI on a
synthetic two-venue recording, check freshness at and past the age limit,
outward rounding, the crossing check and both gap callbacks. Replay its
session with the recorded strategy and settings. Run the previous CLI
invocation with no references and compare its stdout and session bytes
with the pre-step fixtures at the same build identity. [Recording backtest usage][usage]

### Step 4. Decide paper admission, then implement it

Amend this RFC to answer [D9](#d9-defer-reference-feeds-in-paper-trading)
before implementing multi-source paper capture. Check a tie, a silent
source and a deadline against replay of the process's own recordings.
Require byte-identical decision and boundary rows under the session
comparison rules. Compare the existing single-source path with its
fixtures at fixed build identity as well. [RFC 0008 D8][check]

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
[recorder]: ../../crates/hl-recorder/example.toml
[header]: ../../crates/hl-codec/src/rawlog/file_open.rs
[files]: ../../crates/hl-backtest/src/recording.rs
[converter]: ../../crates/hl-run/src/recording.rs
[driver]: ../../crates/hl-run/src/lib.rs
[pnl]: ../../crates/hl-run/src/pnl.rs
[events]: ../../crates/hl-types/src/event.rs
[host]: ../../crates/hl-strategy/src/host.rs
[fixed]: ../../crates/hl-strategy/src/fixed_spread.rs
[summary]: ../../crates/hl-backtest/src/summary.rs
[admission]: ../../crates/hl-live/src/admission.rs
