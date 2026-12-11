# RFC 0012: Run an outside strategy in backtest and paper

- Status: accepted (2026-12-10), partly superseded by [RFC 0013](0013-isolated-strategy-module.md)
- Date: 2026-12-10
- Applies to: `hl-strategy`, `hl-run`, `hl-backtest`, `hl-live` and session readers

RFC 0013 replaces D1's author executable and D4's executable identity
for new outside strategies. In D3 it replaces factory selection and the
check command for module sessions. In D5 it replaces the external writer
and checker. D2's factory and canonical parameters, D3's parameter syntax
and D5's built-in layouts still apply. D6 and the worked example below
document the linked executable used to replay historical v4 sessions.

A strategy author should be able to keep the strategy in their own repository,
pin Aqueduct and run a recording backtest, a paper session and the offline
check from one executable. Before step 1, replay accepted a `StrategyHost<S>`
and the two commands constructed `FixedSpreadQuoter` themselves. Moving
that one choice to the author lets the drivers keep ownership of the recordings,
the simulator and the session. [Replay rustdoc][replay] · [Backtest command][backtest] ·
[Paper driver rustdoc][paper] · [RFC 0008 D5][drivers]

## Decisions

### D1. Give the author two library calls and one executable

Expose the following command entry points. Both take the arguments after
the executable name, including the subcommand, and return a process exit
code. A caller can pass paths as `OsString` and need not install signal
handlers or redirect driver output.
[RFC 0008 D5][drivers] · [Backtest replay rustdoc][replay] · [Paper command][paper-cli]

```rust
// In hl-backtest and hl-live, respectively:
pub fn run_cli<F: StrategyFactory>(args: &[OsString], program: LinkedStrategy<F>) -> ExitCode;
pub fn paper_cli<F: StrategyFactory>(args: &[OsString], program: LinkedStrategy<F>) -> ExitCode;
```

`hl_backtest::run_cli` handles `run`, including `run --check-session PATH`.
It owns argument parsing, recording order, dated rules, the simulator, the
stdout summary, session sealing and offline comparison. `hl_live::paper_cli`
handles both `paper --config PATH` and the offline `check --config PATH`. It
owns config and rules loading, capture, pacing, shutdown and checkpoints.
Keep the existing lower-level replay and fixed-spread paper APIs for their
callers. [Recording reader rustdoc][recording] · [Paper config rustdoc][config] ·
[Session checking][checking] · [RFC 0008 D5][drivers]

`hl-run` owns the small, IO-free `LinkedStrategy<F>` value. Both libraries
re-export it. `LinkedStrategy::external(factory)` selects the author program
described in D4. `LinkedStrategy::fixed_spread()` constructs the Aqueduct
factory with the built-in compatibility policy in D5. Its fields are private,
so only the supplied factory can take that second path. Each shipped `main`
passes the latter value and its argv directly to the corresponding entry
point. The author's `main` passes the former and links both drivers statically.
[Strategy host rustdoc][host] · [RFC 0008 D5][drivers]

One executable puts the same compiled callback behind all three commands.
A Cargo-feature registry in Aqueduct would require each author to contribute
their strategy here. Loading a shared object would add a second artifact to
identify and require a stable ABI across the loader boundary. Rust provides
no such ABI for this trait. [RFC 0001 D6][callback] · [Session checking][checking]

### D2. Build one strategy from a name, an instrument and string pairs

Add these public items to `hl-strategy`. A factory declares one stable,
case-sensitive name. The driver checks the selected name against `F::NAME`
and reports an unknown name before calling `build`. The driver supplies the
resolved instrument separately and creates the host with the run's
`strategy_tag` (currently 1 for a new run, the recorded byte on replay).
The tag supplies bits for order IDs. The name selects the implementation.
[Session start][start] · [Strategy host rustdoc][host]

```rust
pub struct BuiltStrategy<S> {
    pub strategy: S,
    pub parameters: Vec<(String, String)>,
}

pub trait StrategyFactory {
    const NAME: &'static str;
    type Strategy: Strategy;

    fn build(
        &self,
        instrument: InstrumentId,
        parameters: &[(String, String)],
    ) -> Result<BuiltStrategy<Self::Strategy>, String>;
}
```

`build` deterministically returns fresh initial state and every effective
setting, including defaults, in the factory's declared order and canonical
string spelling. It accepts pairs in any input order and rejects duplicate or
unknown keys, malformed values and missing required settings. Rebuilding from
its output must reproduce both the initial state and those exact pairs.
Before a new backtest or paper run and during an offline paper config check,
the drivers verify that the returned keys are nonempty and unique and that
rebuilding from those pairs returns the same keys and values in the same order.
On check, reconstruct from the recorded pairs and regenerate the entire `start`
row. Thus reordering equivalent keys or spelling a canonical `"7"` as
`"007"` in the file fails the byte check. [Session start][start] ·
[Session checking][checking] · [RFC 0008 D6][rows]

`FixedSpreadFactory` calls `FixedSpreadConfig::from_parameters`,
`FixedSpreadConfig::parameters` and `FixedSpreadQuoter::new`. The built-in
adapter uses the validated half-spread to check the price range before
backtest replay and on each paper input. The drivers retain the simulator's
timestamp-range check.
An outside strategy supplies its own checked arithmetic. The factory only
needs domain types and ordered strings, so it can live beside `Strategy`
without IO or external dependencies. Adding a config-file method to
`Strategy` would couple event delivery to parsing and force existing
implementations to change. `Strategy::on_event`, `Event` and `Actions`
keep their current interfaces. [Fixed-spread rustdoc][fixed] ·
[Paper config rustdoc][config] · [RFC 0001 D6][callback]

### D3. Use named flags in backtest and the strategy table in paper

For a new backtest, `--strategy NAME` defaults to the linked factory's
name. Each `--param.KEY VALUE` contributes one UTF-8 string pair. Consume
the next argument as the value, including an empty string if the factory
accepts it. Reject an empty key, a missing value or a second occurrence of
the same key. Keep the existing `--` marker for positional recording paths.
Distinct flag names let a grid vary two strategy parameters independently.
A single repeated `--param key=value` would collide in the grid's map of
flag names. A separate backtest parameter file would make the grid track a
second input for simple scalar settings. [Grid runner][grid] ·
[RFC 0011, implementation step 3][reference-cli] · [Session start][start]

On the built-in path, translate `--half-spread` to
`half_spread_quote_per_base` and `--qty` to `qty_base`. Reject the same
key supplied by both spellings. Keep the two positive-decimal requirements.
For the existing CLI, retain the `half_spread` and `qty` summary fields in
their current positions, with the user's decimal spellings. For an external
run, put `strategy_name` and the factory's canonical `strategy` object in
those two slots. The other run flags, result fields and exit statuses keep
their meanings. [Fixed-spread rustdoc][fixed] · [Backtest command][backtest] ·
[Recording backtest usage][usage] · [Session start][start]

Paper takes the top-level `strategy_name` and the existing `[strategy]`
table of strings. Pass the table's key/value pairs to the same factory.
TOML key order carries no meaning. Validate the name, values, simulator
and dated rules before creating a run directory or connecting. The offline
config check performs the same validation. Session checking takes only the
session path and obtains all settings from the file. Allowing command-line
overrides during a check would let the replay use settings the writer never
recorded. [Paper config rustdoc][config] · [Session checking][checking] ·
[RFC 0009 D7][versions]

### D4. Identify the external executable in a version 4 start row

For an external run, write integer `schema_version` 4. Retain `commit`
and `dirty` for the Aqueduct checkout. Sample that identity once at build
time in the shared `hl-run` dependency so both linked drivers get the same
pair. Preserve the existing `"unknown"` / `true` fallback when Git is
unavailable. Immediately after `dirty`, insert
`binary_sha256`, a string of 64 lowercase hexadecimal digits. It hashes
the entire executable that contains the strategy and both drivers. On Linux
the IO-owning driver opens `/proc/self/exe` and hashes the bytes from that
descriptor before creating a session or connecting. On other platforms,
or if hashing fails on Linux, the driver exits before creating a session
or connecting, with an error naming the unavailable `binary_sha256` digest.
The author supplies neither a build script nor
an identity string. Renaming a saved executable preserves its digest.
[Build identity rustdoc][replay] · [Session start][start] · [RFC 0008 D6][rows]

All other v4 fields have the v2 encoding and order. Always write `rules`
immediately after `sim`, with `[]` for no dated rules and the complete
ordered history otherwise. For a single source, the row ends there. Work
rows and boundaries use their existing encodings. RFC 0011 assigns v3 to
built-in backtests with references. When its reference input ships, an
external backtest with references uses v4 and appends RFC 0011's nonempty
`references` array after `rules`, with the same manifest order and checks.
Paper continues to use a single source. [Session encoding][encoding] ·
[RFC 0009 D7][versions] · [RFC 0011 D8][references] · [RFC 0011 D9][paper-refs]

The external checker compares the local Aqueduct commit and dirty flag
and the digest of the checking process with all three recorded fields.
Report the first mismatch with its recorded and local values and stop
before invoking the factory. A malformed or missing digest is an invalid
v4 start. With matching identity, verify the manifest hashes, build fresh
components and compare the regenerated start, work and boundary rows in
canonical bytes, including a paper checkpoint when checking a partial
session. Preserve the checker's existing dirty-build warning. Two author
builds can pin the same Aqueduct commit and export identical names and
parameters while implementing different callbacks. A package version or a
second Git hash plus a dirty bit cannot distinguish edits within one dirty
checkout. The digest can, at the cost of requiring the saved executable or
a byte-identical rebuild for verification. Any rebuild that changes the
executable's bytes produces a new digest, even when the edit is unrelated
to the strategy. Keep each executable that wrote a session for as long as
that session must remain checkable. [Session checking][checking] ·
[RFC 0008 D8][offline]

### D5. Select the old session layout explicitly for the shipped commands

| Single-source writer and inputs | Start layout | Checker |
| --- | --- | --- |
| Built-in, no dated rules | v1, ends at `sim` | Built-in factory and matching Aqueduct identity |
| Built-in, with dated rules | v2, ends with the nonempty `rules` history | Same, with the embedded rules |
| External, with or without dated rules | v4, includes `binary_sha256` and `rules` | Same external program and matching identities (D4) |

Use the recorded version to decode and to regenerate the row in its original
encoding. The built-in checker accepts v1 and v2 under the existing commit
and dirty comparison, including the warning on matching dirty builds. It
rebuilds the strategy by name and canonical parameters, even after the
original rules file is gone. A historical v2 session still needs a matching
Aqueduct build. For the built-in quoter, two executables built from that
checkout can still write with `hl-live` and check with `hl-backtest`.
Reject v4 on the built-in path and reject v1/v2 on the external path. A
shared name cannot establish the origin of an old strategy. Adding even
an optional hash to v2 would change the bytes its checker regenerates.
[Session checking][checking] · [RFC 0009 D7][versions] · [RFC 0011 D8][references]

At fixed build identity, the documented built-in commands, their summary
and session bytes, and the existing `research/grid_run.py` grids keep
working. An external grid points `binary` at the author's executable and can
put `--param.timer_id` on an axis. The grid already hashes the binary and
reads `commit` and `dirty` from a saved start. The table exporter and viewer
need v4 decoding to inspect the new sessions. Teach both readers the new
layout when adding v4, keeping their v1/v2 validation tests. Apply the
exporter's built-in `fixed_spread` parameter checks only to legacy layouts.
An external factory of that name owns its own string keys. [Usage][usage] ·
[Grid runner][grid] · [Session start][start] · [Table exporter][tables] · [Viewer][viewer]

### D6. Exercise the installed interface from a separate Cargo project

CI builds the worked example outside Aqueduct's workspace members with
the checkout under test as its pinned dependency. Keep the smoke project's
own manifest and lockfile. In a clean temporary directory run its executable
on the compressed public fixture below, assert the external name and
canonical parameter, then require a `timer_set` and a matching `timer_fired`
for that ID. Run its actual `run --check-session` command and require exit 0
and the `session matches` line with its row count. A unit test calling generic
replay would still pass if either CLI silently constructed the shipped quoter.
[Replay rustdoc][replay] ·
[RFC 0008 D8][offline] · [Session timers][timers] · [Recording example][fixture-usage]

Change the callback's timer ID calculation in the temporary author's source
tree. Build again with the same name and parameters, leaving the Aqueduct
checkout untouched so its commit and dirty flag both match. Checking the
first session with the second executable must exit 1 at `start.binary_sha256`
before any callback.
Keep the first executable and verify it still passes. Run the paper config
check with the same factory offline. Existing loopback tests can exercise
the external paper writer and its offline checker without a public connection.
[Session checking][checking] · [RFC 0008 D8][offline]

## Worked example

The author's repository contains an `aqueduct/` Git submodule pinned to
a revision implementing D1–D5, a pure `pulse/` library and an `app/`
binary. Both manifests use that same checkout. Use its pinned Rust toolchain
and commit the application's `Cargo.lock`. Cargo takes release settings
from the application's root manifest. Enable overflow checks there to
preserve fixed-point arithmetic in release builds. The strategy asks for one
timer at the first market callback. [Fixed-point rustdoc][arithmetic] ·
[Aqueduct release profile][profile] · [Strategy host rustdoc][host] · [Actions rustdoc][actions]

`pulse/Cargo.toml`

```toml
[package]
name = "pulse"
version = "0.1.0"
edition = "2024"

[dependencies]
hl-strategy = { path = "../aqueduct/crates/hl-strategy" }
hl-types = { path = "../aqueduct/crates/hl-types" }
```

`pulse/src/lib.rs`

```rust
use hl_strategy::{Actions, BuiltStrategy, Context, Strategy, StrategyFactory};
use hl_types::{Event, InstrumentId, TimerId};

pub struct PulseFactory;
pub struct Pulse(Option<TimerId>);

impl StrategyFactory for PulseFactory {
    const NAME: &'static str = "pulse";
    type Strategy = Pulse;

    fn build(
        &self,
        _instrument: InstrumentId,
        parameters: &[(String, String)],
    ) -> Result<BuiltStrategy<Pulse>, String> {
        let [(key, value)] = parameters else {
            return Err("expected one timer_id".into());
        };
        if key != "timer_id" {
            return Err(format!("unknown parameter {key}"));
        }
        let id = value.parse::<u64>().map_err(|e| format!("timer_id: {e}"))?;
        Ok(BuiltStrategy {
            strategy: Pulse(Some(TimerId(id))),
            parameters: vec![("timer_id".into(), id.to_string())],
        })
    }
}

impl Strategy for Pulse {
    fn on_event(&mut self, ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        if matches!(event, Event::Market(_))
            && let Some(id) = self.0.take()
        {
            actions.set_timer(ctx.now(), id);
        }
    }
}
```

`app/Cargo.toml`

```toml
[package]
name = "pulse-run"
version = "0.1.0"
edition = "2024"

[dependencies]
pulse = { path = "../pulse" }
hl-backtest = { path = "../aqueduct/crates/hl-backtest" }
hl-live = { path = "../aqueduct/crates/hl-live" }

[profile.release]
overflow-checks = true
```

`app/src/main.rs`

```rust
use std::{env, process::ExitCode};

use hl_backtest::LinkedStrategy;
use pulse::PulseFactory;

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let program = LinkedStrategy::external(PulseFactory);
    match args.first().and_then(|arg| arg.to_str()) {
        Some("run") => hl_backtest::run_cli(&args, program),
        Some("paper" | "check") => hl_live::paper_cli(&args, program),
        _ => {
            eprintln!("usage: pulse-run <run|paper|check> ...");
            ExitCode::from(2)
        }
    }
}
```

From `app/`, with the application's lockfile in place, run the commands
below using fresh output paths. The fixture is the input to the documented
quickstart. The compressed file must remain available for the check.
Here `007` becomes `"timer_id":"7"` in the session. [Recording example][fixture-usage] ·
[Session checking][checking]

```bash
cargo build --locked --release
zstd -q -o target/sample.hlrec.zst ../aqueduct/crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec
target/release/pulse-run run --strategy pulse --param.timer_id 007 --coin PONS \
  --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps 1.5 \
  --session-out target/pulse.jsonl target/sample.hlrec.zst
target/release/pulse-run run --check-session target/pulse.jsonl
```

For paper, copy `../aqueduct/crates/hl-live/example.toml` to `paper.toml`
in `app/`. Set the existing top-level `strategy_name = "pulse"` and replace
the entire `[strategy]` table with the following table. Keep the example's
source and simulator settings. The paper command prints the sealed session
path on shutdown. Pass that path to the same executable's
`run --check-session`. [Paper config rustdoc][config] · [Paper usage][paper-usage] ·
[Session checking][checking]

```toml
[strategy]
timer_id = "7"
```

```bash
target/release/pulse-run check --config paper.toml
target/release/pulse-run paper --config paper.toml
```

## Implementation order

1. **Extract the shipped commands into library entry points (implemented).**
   Move the existing command paths behind D1's two calls and make both shipped
   binaries their callers. Introduce D2's factory contract and the built-in
   constructor as the first client. Test the same args, fixed-spread range
   checks, summaries, paper config and session bytes at fixed build identity.
   This can ship with only the built-in constructor available.
2. **Add v4 to the session format and its readers.** Specify the new row
   in `docs/session-file.md`, implement its encoder, parser and identity
   comparison, and update the table exporter and viewer. Use synthetic
   starts and sealed and checkpointed sessions to test matching, missing
   and wrong digests, empty and populated rules, and unchanged v1/v2 checks.
   The shipped writers still select their existing layouts.
3. **Enable the external program in the command drivers (implemented).** Expose the
   external constructor, wire in the executable digest, and route D3's CLI
   and paper settings to the supplied factory for new runs and checks.
   Exercise duplicate keys, bad names, noncanonical recorded strings, fixed
   aliases and the offline paper config check. Document the working commands
   in `docs/usage.md` when they ship.
4. **Run the outside project in CI (implemented).** Build the
   [strategy template](../../templates/strategy/) against the revision under
   test with its own lockfile and execute D6, including the mismatched
   executable case. Keep a built-in grid invocation as a compatibility check.

## Later work

RFC 0011 owns reference-stream replay and the decision on paper admission.
Exercise D4 with an outside strategy that uses a reference once that
backtest input ships. Live order submission and risk controls are outside
these entry points. [RFC 0011 D8][references] · [RFC 0011 D9][paper-refs] ·
[RFC 0001 D9][gateway]

[callback]: 0001-core-types-and-interfaces.md#d6-strategy-interface-one-callback-a-read-only-context-an-action-sink
[gateway]: 0001-core-types-and-interfaces.md#d9-hl-gateway-holds-the-trait-the-live-client-goes-behind-a-feature
[drivers]: 0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live
[rows]: 0008-paper-trading.md#d6-record-one-session-per-process-run
[offline]: 0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order
[versions]: 0009-instrument-identity.md#record-the-versions-in-the-session
[references]: 0011-reference-feeds.md#d8-record-the-references-in-the-session-and-summary
[paper-refs]: 0011-reference-feeds.md#d9-defer-reference-feeds-in-paper-trading
[reference-cli]: 0011-reference-feeds.md#step-3-expose-the-run-and-exercise-it-with-a-strategy
[start]: ../session-file.md#start
[encoding]: ../session-file.md#encoding-and-ordering
[checking]: ../session-file.md#writing-and-checking
[timers]: ../session-file.md#timers
[usage]: ../usage.md#run-a-recording-backtest
[paper-usage]: ../usage.md#paper-session
[fixture-usage]: ../usage.md#research-tools
[host]: ../../crates/hl-strategy/src/host.rs
[arithmetic]: ../../crates/hl-types/src/fixed.rs
[profile]: ../../Cargo.toml
[actions]: ../../crates/hl-strategy/src/actions.rs
[fixed]: ../../crates/hl-strategy/src/fixed_spread.rs
[replay]: ../../crates/hl-backtest/src/lib.rs
[recording]: ../../crates/hl-backtest/src/recording.rs
[backtest]: ../../crates/hl-backtest/src/cli.rs
[paper]: ../../crates/hl-live/src/lib.rs
[paper-cli]: ../../crates/hl-live/src/cli.rs
[config]: ../../crates/hl-live/src/config.rs
[grid]: ../../research/grid_run.py
[tables]: ../../research/session_tables.py
[viewer]: ../../site/viewer/session.mjs
