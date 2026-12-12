# RFC 0013: Run an outside strategy as an isolated module

- Status: accepted (2026-12-11)
- Date: 2026-12-11
- Applies to: outside strategies in `hl-backtest run`, `hl-live paper` and offline checking

A backtest result can serve as evidence when the engine owns the recording,
clock, matching, ledger and output. An author's linked executable can read
ahead or write a different result. The shipped engines will load a core
WebAssembly module in process and give it one callback's observations at a
time. The operator supplies the engine and verifies results with that engine.
The same module runs in backtest, paper and replay, including its compiled
floating-point library. [Issue 102][issue] · [RFC 0012](0012-outside-strategy.md)

## Decisions

### D1. Admit an import-free module and meter its execution

Pin Wasmtime `=51.0.1` in the workspace with default features off and
`cranelift` and `runtime` enabled. Read at most 16 MiB plus one byte.
Reject excess bytes, non-binary or non-core Wasm, every import (of any
kind), a start section, and missing or mistyped ABI exports. Require one
unshared wasm32 memory with 64 KiB pages and at most one 32-bit
`funcref` table. Ignore additional exports. Instantiate with an empty
import list. Pass the exact bytes the engine hashes to `Module::from_binary`.
[Wasmtime configuration][wasm-config]

For `core-v1`, disable `WasmFeatures::all()` with `Config::wasm_features`,
then enable exactly `WasmFeatures::WASM2` minus `SIMD | GC_TYPES`.
This set includes the six default target features reported
by Rust 1.100's `rustc --target wasm32-unknown-unknown --print cfg`.
Threads and relaxed SIMD are disabled. Use synchronous Cranelift at
`OptLevel::Speed`, explicitly target the engine build's Cargo `TARGET`
(disables native CPU feature detection), enable `cranelift_nan_canonicalization`
and `consume_fuel`, disable `memory_init_cow`, and enable epoch interruption with the same
compiler settings in every driver. The engine advances the epoch only on
an explicit paper shutdown as described in D5.
Fuel charged for initialization must be independent of the host's
copy-on-write support. Stack usage depends on compiled frames, so record
the target too. Give the execution thread 8 MiB of native stack for the
512 KiB Wasm limit. [Feature set][wasm-features] · [Wasmtime determinism][wasm-determinism]

| Resource | ABI v1 limit |
| --- | --- |
| Linear memory, initial and grown | 256 MiB (268,435,456 bytes) |
| Table, initial and grown | 65,536 elements |
| Wasmtime `max_wasm_stack` setting | 524,288 bytes |
| Input or output, per frame | 1,048,576 bytes including framing |
| Orders plus timers, per event | 4,096 |
| Initialization plus build, per fresh store | 1,000,000,000 fuel |
| Event, including reserving input | 100,000,000 fuel |
| Order-report and timer callbacks, combined per module run | Capacity 100,000 (starts full), refill 10,000 per logical second |

These fixed limits stop endless loops and runaway memory growth while
leaving room for a callback to refit a small regression or rescan a long
window. The larger build budget covers initialization and parameter
parsing. Operators who need a bound on a whole run apply it outside the
engine. Set store limits before instantiation. Use `Store::set_fuel` once
before instantiating each fresh store and once before each event's first
guest call. Helpers share that phase's balance. Discard unused fuel at
the next reset. Fuel limits the work a single callback can do.

The callback allowance bounds chains of timer firings and order reports
that a module can cause within a given span of logical time. Before each
such callback, refill from elapsed nanoseconds on the engine's logical
clock, keeping fractional credit up to the cap. Charge one whole credit
before entering the module.
If less than one credit is available, report a strategy failure (exit 3)
with the cause and limit. Market callbacks use no credit.

Reject resource minima above their caps. The store limiter traps a grow
beyond the module's maximum or the profile cap, including when the guest
would ignore a failed grow. A host allocation error returned by the runtime
within admitted bounds ends the run as an engine error (exit 1). Wasmtime
handles runtime allocation failure on a best-effort basis. Operators can
bound compilation and total process memory outside the engine. [Wasmtime OOM handling][wasm-oom]
[Store fuel][wasm-fuel] · [Resource limiter][wasm-limiter]

### D2. Module exports and construction

`crates/hl-wasm-wire` owns the IO-free v1 codec shared by
`crates/hl-wasm-host` and `crates/hl-wasm-guest`. Only the host depends on
Wasmtime. One `hl_wasm_guest::export_strategy!(TouchQuoteFactory);` in
the author's library takes a factory expression and emits the following
core exports on `wasm32-unknown-unknown`. The `StrategyFactory` and
`Strategy::on_event` signatures stay the same. The SDK calls the author's
Rust implementation on the guest side. The engine uses one
`ModuleStrategy: Strategy` adapter in replay and paper.

| Export | Core type | Result |
| --- | --- | --- |
| `memory` | unshared 32-bit linear memory | Holds every byte exchanged. |
| `aq_abi_version` | `() -> i32` | Exactly 1. |
| `aq_panic_slot` | `() -> i32` | Offset of a dedicated 1,028-byte diagnostic area, stable for the instance. |
| `aq_name` | `() -> i64` | Range of the raw nonempty UTF-8 bytes of the factory's case-sensitive `NAME`. |
| `aq_reserve` | `(i32) -> i32` | Offset of a writable guest inbox for the given unsigned byte length. |
| `aq_build` | `(i32) -> i64` | Consume that many inbox bytes, initialize once and return the build reply. |
| `aq_event` | `(i32) -> i64` | Consume one event frame of that length and return its decisions. |

An i64 range packs the unsigned offset in bits 63–32 and the byte length
in bits 31–0. The engine checks export types, calls version, slot and name
in that order on both instances. Require the same name on both and check
the selected name before build. For each build or event the engine calls
reserve with the frame length, writes the frame, then
calls the corresponding export with the same length. Before each copy,
check the byte cap and validate the range against current memory using
widened, checked arithmetic. Inbox and result may reuse storage. Neither
may overlap the panic slot. The guest owns the buffers. Copy the result
before the next guest call and release host memory slices before reentry.

The SDK installs an abort-mode panic hook before evaluating the factory
expression, once per instance. After slot lookup the engine clears its
length before each guest call. Without allocating, the hook writes up to
1,024 bytes of UTF-8 panic text into fixed storage, truncating at a character boundary, and writes the little-endian u32 length
at byte zero last. On a trap the engine reads the bounded slot directly,
without calling guest code. Report the engine's trap reason and append
escaped guest text on the same stderr line only for a valid nonempty slot. [Rust panic hooks][wasm-hook]

Use two fresh stores and instances of the same compiled bytes, with the
same initialization and fuel in both. Build A from the user's pairs and
reject empty or duplicate returned keys. Copy the canonical pairs and
discard A. Build B from those pairs and require the identical ordered
keys and values. B serves the first and all subsequent events. This
prevents globals, memory and allocator state from the probe affecting the
run, and gives the recorded spelling the same initial state on replay.
A first ordinary factory rejection follows the command's argument/config
error path. A second rejection or a violated round-trip is a strategy
failure. [Factory contract](0012-outside-strategy.md#d2-build-one-strategy-from-a-name-an-instrument-and-string-pairs)

### D3. ABI v1 bytes

Fields below concatenate left to right, without padding or a terminator.
Use little-endian fixed-width integers, two's complement for signed
values, and one byte for every tag, boolean or enum. `[T]` is a u32 count
then that many T, `?T` is 0 for absent or 1 then T, and `str` is a u32
byte count then valid UTF-8. This layout permits checked reads from a byte
slice and fixes the encoding independently of compiler struct layout.
Validate counts against remaining bytes before allocation. Every decoder
must consume exactly its frame and reject unknown tags, invalid UTF-8,
short fields, excess bytes and over-limit frames.

```text
inst = u32                         ts = i64 nanoseconds since epoch
px, qty, fee = i64 raw e8          cloid = u128 numeric value (little-endian)
oid, tid, timer_id = u64           pair = key:str value:str
level = px qty orders:u32          version = effective_from:ts sz_decimals:u8 asset_id:u64

build in     = strategy_tag:u8 inst [pair]
build out    = 0 [pair] | 1 error:str
event in     = rules_delta event
rules_delta  = 0 (unchanged) | 1 (clear) | 2 version (replace)
event        = 0 timer_id ts_local:ts
             | 1 inst ts_exch:ts ts_local:ts market
             | 2 inst cloid ts_exch:ts ts_local:ts report
market       = 0 bids:[level] asks:[level]                              (L2Snapshot)
             | 1 remove_bids:[u32] remove_asks:[u32] set_bids:[level] set_asks:[level] (L2Diff)
             | 2 bid:?level ask:?level                                 (Bbo)
             | 3 tid px qty aggressor:side                             (Trade)
             | 4                                                       (FeedGap)
report       = 0 oid (Accepted) | 1 reject (Rejected)
             | 2 tid oid side px qty liquidity fee (Filled)
             | 3 px qty (Modified) | 4 reject (ModifyRejected)
             | 5 cancel_reason (Canceled) | 6 reject (CancelRejected)
event out    = [order_request] [timer_request]
order_request = 0 predicted:cloid inst side px qty tif reduce_only:bool (Place)
              | 1 inst cloid px qty (Modify) | 2 inst cloid (Cancel)
              | 3 instrument:?inst (CancelAll)
timer_request = at:ts timer_id
```

Tag values in each row start at zero and increase from left to right.

| Field | Values in wire order |
| --- | --- |
| `bool` | false, true |
| `side` | Buy, Sell |
| `tif` | Alo, Gtc, Ioc |
| `liquidity` | Maker, Taker |
| `cancel_reason` | Requested, Venue |
| `reject` | WouldCross, BelowMinNotional, InvalidOrder, DuplicateClientOrderId, UnknownOrder, Unsupported |

A build with tag 1, instrument 0x01020304 and no parameters encodes as
`01 04 03 02 01 00 00 00 00`. A successful empty build reply is five
zero bytes. An empty event reply is eight. Preserve order within each
list. Timer IDs may repeat and deadlines may be in the past. The
scheduler keeps its existing clamping and tie order.

Before **every** callback, including order reports and timers, the adapter
queries `ctx.rules(build_instrument)` at the engine's `ctx.now()`. Send
clear or replace on the first event, then unchanged unless the complete
option or version differs. Replace carries exactly the version visible
now, even when time crossed several versions between callbacks. Decode
it with `RuleVersion::new` (size decimals 0 through 6). The SDK
applies the delta before delivering the event and exposes that one version
for the build instrument and `None` for every other ID. Add
`StrategyHost::set_current_rule(&mut self, instrument: InstrumentId, version: Option<RuleVersion>)`
to update the guest host in place. Preserve its orders, clock and
sequence. The driver and simulator keep their full dated book. [Rules](../../crates/hl-rules/src/history.rs) ·
[Context](../../crates/hl-strategy/src/host.rs)

### D4. Engine authority over actions

Both instances of `StrategyHost` (engine and SDK) start empty with the
same tag, epoch clock and zero placement sequence. Both advance the clock
by `max(now, event.ts_local())`, apply the incoming order report before
the callback, and mark requested orders pending after it. The SDK uses the
shared implementation for fill-before-ack, partial fills, overlapping
modifies/cancels, terminal removal and late reports. Duplicating only the
public order fields would lose the outstanding request counts. A module's
order table is private scratch state, never a source for the engine's
table, reports, ledger or IDs. [Order state](../../crates/hl-strategy/src/orders.rs) ·
[ID allocator](../../crates/hl-strategy/src/actions.rs)

Decode the **entire** reply within the byte and request limits. Stage it
in an empty reusable `Actions` sink with the engine's clock, tag and
next sequence. Each place calls the engine's `Actions::place`. Reject an
ID that differs from `predicted` or has already been issued. Require the
full build instrument for every explicit instrument. Modify/cancel must
refer to an ID the engine issued for this run and instrument, including
an earlier place in this same reply.
Retain issued IDs after terminal reports, so a late cancel can receive
the normal gateway rejection. Invented IDs and IDs of other strategies or
instruments fail even if their tag bits match. Advance the issued-ID
registry and replace the real action sink only when all requests pass.
Forward representable prices, sizes and times under the existing gateway
and scheduler rules, including ordinary venue-model rejections. A valid
prefix followed by an invalid timer or order emits nothing and spends no
IDs. [Requests](../../crates/hl-types/src/order.rs) · [Scheduler](../../crates/hl-run/src/lib.rs)

The adapter latches its first error in an engine-owned handle and returns
with an empty sink. On each delivery the scheduler checks that handle
immediately after `StrategyHost::on_event`, before tracing, journaling,
submitting or scheduling the reply. Paper's observation wrapper forwards
the same failure handle. Propagate the error through report
and timer drains, inclusive closure, checkpoint and finish. Stop further
callbacks, including other reports already polled in the same batch.
Actions and fills committed before this callback retain their meaning.
Every placed order belongs to this run's one authorized instrument. A
future live gateway must scope both forms of `CancelAll` to this strategy's
orders and apply its own risk, authorization and signing controls after
validation. It can deliver real acknowledgments, fills and rejections in
the same order-report frames. The engine owns credentials and handles
outstanding live orders on failure. Live submission and reference feeds
are outside this change. [Gateway contract](../../crates/hl-gateway/src/lib.rs)

### D5. Select the module and stop on a strategy failure

`hl-backtest run --strategy-module PATH` selects a module. Omit the flag
for the linked fixed-spread quoter. `--strategy` defaults to the selected
factory's name. An explicit `--strategy NAME` must match it exactly before
build. Keep `--param.KEY VALUE` and the existing run flags. Only the built-in accepts
`--half-spread` and `--qty`. The module summary uses `strategy_name` and
the canonical `strategy` object in their RFC 0012 D3 positions. Accept
one nonempty OS path, absolute or relative to the working directory.
Step 2 rejects `--session-out` on module runs with exit 2 until step 3
supplies the writer. [Backtest CLI](../../crates/hl-backtest/src/cli.rs)

`hl-live paper --config PATH` and `hl-live check --config PATH` use the
optional top-level TOML string `strategy_module`, a nonempty path relative
to the config file or absolute. Its absence selects the built-in. Keep the
required top-level `strategy_name` and the string-valued `[strategy]`
table. Both commands validate the module, name, canonical parameters,
simulator and dated rules before creating a run directory or connecting.
Offline success still prints `paper config OK`. Both commands report the
SHA-256 of the immutable bytes selected at startup. [Paper config](../../crates/hl-live/src/config.rs)

Success exits 0. Command syntax and new-backtest parameter/name errors
exit 2. Paper config errors, checker input/identity/row mismatches and
file I/O errors exit 1. An explicit first-build rejection of supplied
parameters follows the parameter-error path. Invalid module bytes or ABI,
forbidden imports, a trap, panic, limit violation, malformed reply or
broken canonical rebuild exits 3 in every command. Prefix the stderr
diagnostic with `strategy failure`, then give the name (module path before
name lookup), phase and cause. An event failure also gives the callback
kind and logical time. Stop before submitting any part of its response or running the next
callback. The backtest prints no summary and creates no session on strategy failure.

For a paper failure after capture starts, stop the source, join its thread
and flush the successful session prefix. Leave `session.jsonl.part`,
previously sealed raw files and any open raw `.hlrec.zst.part` in the run
directory. Do not drain timers, finish the driver, publish a new checkpoint
or `end`, rename the session or print a success path. The last published
midnight checkpoint is still checkable, with the existing “nothing to check
yet” result (exit 1) before the first. Earlier fills stand. On SIGINT or SIGTERM, allow one second for a module
session to drain admitted work. If the module is still running, the
engine interrupts execution at a Wasmtime epoch check and retains the same
unsealed prefix (operator interruption, exit 1). A signal is external to
replay. A successful seal still requires draining through the recorded stop.
Fuel bounds guest instructions, not elapsed seconds. The signal watcher samples the flag at most
50 ms apart. It increments the epoch after the grace period. Wasmtime checks
the epoch at guest function entries, loop headers and metered bulk operations.
Source join and file I/O add their own latency. The failed
call contributes no actions or timers. [Paper driver](../../crates/hl-live/src/lib.rs) ·
[Capture](../../crates/hl-live/src/output.rs)

### D6. Record and verify the module and its execution limits

A module run writes `schema_version: 5`. In the existing canonical
`start` field order, insert these required fields immediately after
`dirty`, in order.

| Field | JSON value |
| --- | --- |
| `module_sha256` | 64 lowercase hex digits in a string, SHA-256 of the complete Wasm artifact |
| `module_abi`, `wasm_profile`, `wasmtime_version` | Integer `1`, string `"core-v1"`, string `"51.0.1"` (the pinned Wasmtime version) |
| `runtime_target` | String, the engine build's Cargo `TARGET` triple, also passed to Wasmtime |
| `build_fuel`, `event_fuel`, `memory_bytes` | Integers `1000000000`, `100000000`, `268435456` |

Continue with `driver` through `sim` as in v2, then the complete `rules`
array (possibly empty). Work, diagnostic, checkpoint and end rows keep
their encodings. Read the module once, hash the same bytes used to compile,
and record neither its path nor `binary_sha256`. The shared engine
`commit` and `dirty` work across the two executables. Fuel accounting is
part of replay identity. A different runtime or budget can make the
same callback exhaust fuel. Bump the profile name when its execution
settings change. Runs and checkers expose no limit overrides.
[Session format](../session-file.md) · [Build identity](../../crates/hl-run/build.rs)

`hl-backtest run --check-session SESSION [--strategy-module PATH]`
accepts either option order, each once, with no run settings. Repeated
flags, missing values and an empty path are syntax errors (exit 2). Select by
the recorded schema, including on a partial session.

| Version | Check |
| --- | --- |
| 1, 2 | Built-in only. Preserve current build checks, dirty warning, summaries and bytes at fixed build identity. A supplied module exits 1. |
| 3 | Reserved for RFC 0011 reference feeds. Continue to reject it until that feature ships. |
| 4 | Exit 1 with “v4 requires the original linked strategy executable”. Its author executable can still replay it. The exporter and viewer retain v4 support. |
| 5 | A missing module path exits 1. Before any guest code, check `commit`, `dirty` and all new identity fields in start-row order against the selected artifact and local runtime policy. Stop at the first mismatch with the field and recorded/local values. |
| Other | Unsupported version, exit 1. |

For v5, check the recording manifest as today, rebuild from the recorded
canonical pairs with fresh instances, then compare canonical start,
work and boundary bytes. Preserve the dirty warning, sealed/checkpoint
success lines and the exclusive cutoff for open paper checks. Test a
renamed module, a one-byte difference with the same factory name, altered
fuel and both sides of midnight. Update the shared conformance cases and
strict Python and JavaScript readers with the v5 writer. [Checker](../../crates/hl-backtest/src/session.rs) · [Conformance cases](../session-file-conformance.json)

### D7. Build and debug a strategy

The template is one library named `touch_quote`, with
`crate-type = ["cdylib", "rlib"]`, its own lockfile, and release settings
`overflow-checks = true` and `panic = "abort"`. The factory macro emits
its exports only for the module target. Authors can use `std` collections
and scalar `f64` math, run native unit tests and print with
`cargo test --locked -- --nocapture`. Install the pinned toolchain's
`wasm32-unknown-unknown` target and build the actual strategy with
`cargo build --locked --release --target wasm32-unknown-unknown`.
Pass `target/wasm32-unknown-unknown/release/touch_quote.wasm` to the engine.
On this target `println!` does nothing. File, network and environment
operations have no access to their host equivalents. Use a failing native
test for debug prints and the same module and fixture in the engine to
reproduce its actual decisions or panic. [Rust target support][wasm-target]

## Replay cost

The issue's single runs on 412,783 callbacks took 202 ms native, 232 ms
as an unmetered module and 11,845 ms over pipes, with identical session
rows. Reading took about 4,300 ms and the module was 72 KB with zero
imports. The per-event pipe round trip motivated the in-process design.
[Issue 102][issue]

The reviewer ran the prototype with the D1 configuration at `7b65c65`
on three recorded hours. The results matched the linked build. Across
five runs, median replay was 73 ms linked and 160 ms metered for 412,783
callbacks, an extra 0.21 µs per callback. With 5–8 s of reading and
decoding, the extra 87 ms adds about 1–2% to the run. The largest
`touch_quote` callback used 6,570 fuel for a 998-byte L2 diff.
[Issue 102][issue]

For this RFC we built the supplied prototype and the public template at
`602338d` in release mode with Rust 1.100 and Wasmtime 51.0.1. On the
repository fixture, all three paths produced the same summary and all 194
session rows byte for byte. The compiled module was 72,659 bytes and
its import count was zero. The synthetic input and flags in step 2 gave
796,981 callbacks on 400,000 market frames. Each path ran once to warm up.

| Prototype | Timed runs | Median read/decode | Median replay |
| --- | ---: | ---: | ---: |
| Linked template | 7 | 379 ms | 174 ms |
| Wasm, unmetered | 7 | 377 ms | 284 ms |
| Pipes | 1 | 428 ms | 22,250 ms |

On this synthetic input the unmetered module added 110 ms of replay, or
0.14 µs per callback. The read/decode and replay medians sum to 553 ms
linked and 661 ms unmetered. Step 2 measures the implemented ABI with
limits active. Reuse buffers and typed exports across callbacks. Keep
compilation and file decoding outside the replay timer in both paths.

## Implementation order and tests

1. **This RFC.** Mark the linked executable sections of RFC 0012 superseded.
2. **Runtime, SDK and backtest.** Add the three crates in D2, pin host-only
   dependencies in the workspace, then implement D1–D4 and the D5 run
   command. Keep the strategy crates free of IO. Test golden bytes for
   every variant and each field width, including e8, negative timestamps
   and both optional levels. Cover no rules, a transition exactly at
   `ctx.now()` and several skipped versions on market, report and timer
   callbacks. Use a factory whose output depends on its store's build count
   and a noncanonical input whose spelling affects its state. First-event
   decisions must match a check built from canonical parameters.

   Run the template factory through the SDK and a test-only native host on
   the public recording and dated synthetic inputs. Compare summary and
   every work row in order, including CLOIDs, fills, timer registration and
   firing. Cover fill before accept, overlapping requests, terminal and
   same-batch targets. Exercise imports, endless work, memory growth,
   stack exhaustion, a panic with and without a valid slot, wrong version
   or signature, invalid ranges, counts, tags and foreign IDs. Follow a
   valid place with a bad request and verify no action, timer, ID or
   ledger effect from the reply. Exercise `std::fs`, `std::net`,
   `std::env` and `println!` with a host sentinel and captured stdout.
   Assert the D5 exits, including failures during build and timer delivery.

   Measure the **metered** release build with identical template parameters.
   Generate 400,000 synthetic frames with seed 1 using
   `research/bench_replay.py generate --records 400000 --seed 1 --out synth.hlrec`
   (invoke with `python3 -I`), compress once, and run the test-only native
   and module paths on that file. Warm each once, alternate seven timed runs
   per path without a session and require identical summaries and callback
   counts. Use testnet `SYNTH`, `--param.qty_base 1`, zero order and report
   latency and zero maker fee. For each pair, divide the extra module replay
   time in µs by the number of strategy callbacks, including reports and timers. With
   limits active, the median over at least five release pairs must be at
   most 0.5 µs per callback. Report that median, the callback count, module
   bytes and both paths' median `read_decode_ms` and `replay_ms`. Also time
   each whole command from launch to exit, including module compilation
   and file decoding, and report the change in median whole-run time in
   milliseconds and percent.
3. **Paper and verification.** Implement D5 paper admission and D6 writer,
   checker, spec and readers together. Test loopback paper, its offline
   config check, a failure before the run directory exists and a failure
   after a checkpoint with a prior fill. Check its partial file offline.
   Compare sealed and checkpointed v5 sessions. On the public backtest
   fixture, give the test-only native writer the same v5 start identity
   and compare every byte from `start` through `end` against the module.
   Paper's timing diagnostics retain their existing exclusion from replay.
   Assert the three numeric limits in D6. Change module bytes, runtime
   identity, each limit and canonical spelling independently.
   Test v1/v2 with and without a module, the v4 diagnostic, and Python/JS
   conformance. Compare built-in summary, session and check output bytes
   at fixed build identity against the prior revision.
4. **Switch the template and remove the linked path.** Ship D7 and update
   the guide and usage with build, run, paper, debug and check commands.
   CI builds and tests the template outside the workspace, runs the public
   fixture, verifies the session, then changes the callback, rebuilds and
   expects a digest mismatch on the old session. Extend the guide's
   completeness test to check SDK macro, ABI exports, limits, flags, paper
   keys, identity fields and exits against the implementation. Remove
   `LinkedStrategy::external`, the template binary, author-only CLI wrappers,
   pulse executable example and executable-hashing path. Keep generic replay
   for native tests, built-in fixed-spread and the read-only v4 readers.
   Run the existing built-in grid and the workspace, template and
   documentation checks. [Template test][template-test] · [Guide test][guide-test]

[issue]: https://github.com/R1cK-ChaN/aqueduct/issues/102
[template-test]: ../../tools/check_strategy_template.py
[guide-test]: ../../tools/tests/test_strategy_guide.py
[wasm-config]: https://docs.rs/wasmtime/51.0.1/wasmtime/struct.Config.html
[wasm-features]: https://docs.rs/wasmparser/0.263.0/wasmparser/struct.WasmFeatures.html
[wasm-determinism]: https://docs.wasmtime.dev/examples-deterministic-wasm-execution.html
[wasm-fuel]: https://docs.rs/wasmtime/51.0.1/wasmtime/struct.Store.html#method.set_fuel
[wasm-oom]: https://docs.rs/wasmtime/51.0.1/wasmtime/struct.OutOfMemory.html
[wasm-limiter]: https://docs.rs/wasmtime/51.0.1/wasmtime/trait.ResourceLimiter.html
[wasm-hook]: https://doc.rust-lang.org/std/panic/fn.set_hook.html
[wasm-target]: https://doc.rust-lang.org/rustc/platform-support/wasm32-unknown-unknown.html
