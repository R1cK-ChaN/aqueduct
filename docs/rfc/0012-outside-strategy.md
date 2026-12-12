# RFC 0012: Run an outside strategy in backtest and paper

- Status: accepted (2026-12-10), partly superseded by [RFC 0013](0013-isolated-strategy-module.md)
- Date: 2026-12-10
- Applies to: `hl-strategy`, `hl-run`, `hl-backtest`, `hl-live` and session readers

The factory, canonical settings and built-in session layouts below still
apply. RFC 0013 supersedes the author executable, its command dispatch and
its test project (D1 and D6). It specifies module selection, verification
and the author SDK. The historical RFC preserves the original decisions
and worked example. For current commands, see the strategy author guide.
[Historical RFC][historical] · [Strategy author guide](../strategy-guide.md)

## Decisions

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
For a module, the engine checks that the first build returned nonempty,
unique keys, then builds a fresh instance from those canonical pairs. The
second build must return the same keys and values in the same order. This
applies to backtest, paper, offline config checks and replay. The session
checker builds from the recorded pairs and regenerates the entire `start`
row. Reordering equivalent keys or spelling a canonical `"7"` as `"007"`
in the file fails the byte check. [Session start][start] ·
[Session checking][checking] · [RFC 0008 D6][rows]

For the built-in quoter the driver calls `FixedSpreadFactory` once.
It validates the supplied decimals, constructs `FixedSpreadQuoter` and
returns its two canonical settings, `half_spread_quote_per_base` and
`qty_base`, in that order. The driver uses the validated half-spread to
check the price range before backtest replay and on each paper input.
Both drivers also check the simulator's timestamp range.

A module strategy supplies its own checked arithmetic. The factory only
needs domain types and ordered strings, so it can live beside `Strategy`
without IO or external dependencies. Adding a config-file method to
`Strategy` would couple event delivery to parsing and force existing
implementations to change. `Strategy::on_event`, `Event` and `Actions`
keep their current interfaces. [Fixed-spread rustdoc][fixed] ·
[Paper config rustdoc][config] · [RFC 0001 D6][callback]

### D3. Use named flags in backtest and the strategy table in paper

For a new backtest, `--strategy NAME` defaults to the selected factory's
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
their current positions, with the user's decimal spellings. For a module
run, put `strategy_name` and the factory's canonical `strategy` object in
those two slots. The other run flags, result fields and exit statuses keep
their meanings. [Fixed-spread rustdoc][fixed] · [Backtest command][backtest] ·
[Recording backtest usage][usage] · [Session start][start]

Paper takes the top-level `strategy_name` and the existing `[strategy]`
table of strings. Pass the table's key/value pairs to the same factory.
TOML key order carries no meaning. Validate the name, values, simulator
and dated rules before creating a run directory or connecting. The offline
config check performs the same validation. Session checking takes the
session path and, for v5, the module path. It obtains all settings from
the file. Command-line overrides would let the replay use settings the
writer never recorded. [Paper config rustdoc][config] · [Session checking][checking] ·
[RFC 0009 D7][versions]

### D4. Identify the external executable in a version 4 start row

Historical v4 files record `commit`, `dirty`, then `binary_sha256` for
the executable that produced them. The digest is a string of 64 lowercase
hexadecimal digits. The start row ends with the rule history after `sim`,
empty if the run had no dated rules. The work and boundary rows use the
same encoding as v1/v2. The viewer and table exporter retain these readers.
Replay of an existing v4 session requires its original executable.
[Session start][start] · [Session checking][checking]

### D5. Select the old session layout explicitly for the shipped commands

| Single-source writer and inputs | Start layout | Checker |
| --- | --- | --- |
| Built-in, no dated rules | v1, ends at `sim` | Built-in factory and matching Aqueduct identity |
| Built-in, with dated rules | v2, ends with the nonempty `rules` history | Same, with the embedded rules |

The built-in checker uses the recorded layout, verifies `commit` and
`dirty` and rebuilds from the canonical parameters and embedded rules.
At fixed build identity the built-in summary, session bytes and grids stay
the same. RFC 0013 D6 specifies selection and identity for module sessions.
[Session checking][checking] · [Grid runner][grid]

[historical]: https://github.com/R1cK-ChaN/aqueduct/blob/80b086e5c8015104755d88f802fb76827f27b9af/docs/rfc/0012-outside-strategy.md
[callback]: 0001-core-types-and-interfaces.md#d6-strategy-interface-one-callback-a-read-only-context-an-action-sink
[rows]: 0008-paper-trading.md#d6-record-one-session-per-process-run
[versions]: 0009-instrument-identity.md#record-the-versions-in-the-session
[reference-cli]: 0011-reference-feeds.md#step-3-expose-the-run-and-exercise-it-with-a-strategy
[start]: ../session-file.md#start
[checking]: ../session-file.md#writing-and-checking
[usage]: ../usage.md#run-a-recording-backtest
[host]: ../../crates/hl-strategy/src/host.rs
[fixed]: ../../crates/hl-strategy/src/fixed_spread.rs
[backtest]: ../../crates/hl-backtest/src/cli.rs
[config]: ../../crates/hl-live/src/config.rs
[grid]: ../../research/grid_run.py
