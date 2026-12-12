# Experiment record reference

Version 1 stores one registry and its experiments. [RFC 0014](rfc/0014-experiment-records.md)
defines the layout, state, access and publication rules. The examples
follow a toy module through a visible pass and a hidden failure. All
dates, identities and observations are synthetic.

## Read and write records

Run the [command](../research/experiments.py) with Python 3.12 on Linux.
`check` verifies the public files. `tree` reads just the public JSON
records and shows the parent, state, headline and change for each ID.

```bash
python3 -I -B research/experiments.py check research/example/registry
python3 -I -B research/experiments.py tree research/example/registry
python3 -I -B research/experiments.py tree research/example/registry --json
python3 -I -B research/generate_experiments.py target/example
```

The generator takes a new directory. It pairs invented observations
with toy descriptions and tagged copies of the [sample module](#source-and-module)
for browsing. Both trees are synthetic. There are no recordings to replay.

Load `experiments.py` by path from a pinned checkout to use the library.
Keep `session_tables.py` beside it for streaming session validation.

```python
from importlib.util import module_from_spec, spec_from_file_location

spec = spec_from_file_location("experiments", "research/experiments.py")
records = module_from_spec(spec)
spec.loader.exec_module(records)
tree = records.lineage("research/example/registry")
```

Pass JSON objects as dictionaries and artifacts as bytes or open binary
streams. The [example generator](../research/generate_experiments.py)
shows a complete writer. Supply times explicitly. Use existing parent
directories under the owner's control and keep the private root at mode
`0700`. Git drops directory permissions, so run `chmod 700 research/example/private`
before opening a fresh checkout of the example as a pair.

- `create_registry(root, definition, private=...)` returns the registry
  ID. Omit `schema_version` and supply a private path for hidden stages.
- `register_experiment(root, registration, source, module)` fills in both
  artifact digests and returns the experiment ID. Hash the installed
  `registration.json` before evaluation.
- `publish_stage(root, registry_id, experiment_id, stage, result, files,
  private=...)` returns `(status, public_result)`. Key `files` by stage-relative
  names such as `runs/r1/summary.json`. Omit `test_number`. Supply `private`
  for a hidden stage. Retry the same key with no result or files once
  the full stage exists. Status is `new`, `recovered` or `already_public`.
- `write_conclusion(root, experiment_id, conclusion)` accepts one conclusion.

### Choose a reader

Every call reads the definition and checks the private marker when
`private` is supplied. Invalid records raise `ValueError`.

- `read_registry(root)` returns the definition alone.
- `pending_publication(root, private=...)` compares the two directory
  trees. It returns `None` if they match, or `(experiment_id, stage)`
  after checking the one unpublished hidden result as in `read_stage`.
  Missing evidence or multiple pending stages raise an error. Retry
  the key with `publish_stage` to finish publication.
- `read_stage(root, experiment_id, stage)` reads the public result, its
  registration and the previous public result, if any. Pass `private=...`
  to read the full hidden result, including one awaiting publication.
  The reader checks the public projection when present and reads the
  parent's matching stage only for a recorded comparison.
  `read_run(root, experiment_id, stage, run_id, private=...)` selects
  one row from the same result without opening run files.
- `state(root, experiment_id)` uses the registration, published results
  and their comparisons. `read_experiment(root, experiment_id)` also reads
  the optional conclusion and follows parent registrations to find the
  root of the [tree entry](rfc/0014-experiment-records.md#d7-use-one-reader).
- `lineage(root)` reads every public entry and checks the published
  test number sequences across each line and period.
- `check(root)` validates every public record and file, including run
  files. `check(root, private=...)` also verifies all hidden evidence and
  the exact next test number for a pending stage. Both return a list of
  pending keys, empty for a public check.

## Files

Use the paths in the [layout](rfc/0014-experiment-records.md#layout).
The writer supplies the bytes or fields. The library installs the files.
Accept exactly the listed entries. Create `runs/<run ID>/` only for runs
with an engine exit status. Omit `runs/` when no run has one.
Limits include all file bytes.
One KiB is 1,024 bytes. One MiB is 1,024 KiB.

| File | Encoding | Required | Writer | Maximum | Reason |
| --- | --- | --- | --- | --- | --- |
| `registry/registry.json` | Registry | Always | Owner | 64 KiB | Read on every open. Room for hundreds of units. |
| `private/registry.json` | Marker | In a private root | Library | 256 bytes | Only the version and ID. |
| `registration.json` | Registration | Every experiment | Author, Owner | 256 KiB | Read for lineage. Allows separate parameters for many coins. |
| `source.tar` | Uncompressed Git tar archive | Every experiment | Author | 64 MiB | Room for source and build files. Bounds a source comparison. |
| `strategy.wasm` | Binary module | Every experiment | Author | 16 MiB | [Engine admission limit](rfc/0013-isolated-strategy-module.md#d1-admit-an-import-free-module-and-meter-its-execution). |
| `conclusion.json` | Conclusion | Optional | Author, Owner | 64 KiB | Two notes and references. |
| `result.json` | Result | Every full stage | Evaluator | 16 MiB | Room for thousands of runs with hourly recording names and hashes. |
| `result.json` | Public result | Public side of every hidden stage | Library | 256 bytes | Enough for the four public values. |
| `rules.json` | Dated rules JSON | With dated rules | Evaluator | 4 MiB | Room for many versions per instrument. |
| `summary.json` | Engine stdout, JSON | Every success, never on failure | Engine | 4 MiB | Includes parameters and selected rule history. |
| `engine.log` | UTF-8 stderr | With `exit_status` | Engine | 1 MiB | Room for diagnostics. Bounds log display. |
| `account.csv` | UTF-8 CSV | Optional on success | Engine | 256 MiB | Room for a day at one row per second. |
| `session.jsonl` | Sealed UTF-8 JSON Lines | Optional on success | Engine | 1,024 MiB | An active day can exceed 100 MiB. |

Bound reads before allocation. Stream large files. Reject excess bytes
instead of truncating. In the generated example every file is under 1 MiB.

## Encoding

Each library JSON file is one UTF-8 object with a final LF and no BOM.
Reject duplicate keys at any depth. Reject invalid Unicode, unpaired
surrogates and NUL in text, including escaped characters in keys and
values. Preserve case and spelling without normalization. Measure string
limits in UTF-8 bytes **after** decoding.

Each field table names one object. `yes` requires a field and `no`
allows omission. A condition requires the field exactly when true.
`?` permits JSON `null`. `T[]` is an ordered array of T. `Map<K,V>` is
an object with keys of type K and values of type V. Only maps and the
opaque `evaluator` allow writer-defined keys. Writers use table order
and sort map keys by UTF-8 bytes. Readers ignore object order and
spacing except in the [public result](#public-result).

| Type | Encoding and limit | Reason |
| --- | --- | --- |
| `Name` | String matching `[a-z][a-z0-9_]{0,63}` in full. | Short, safe stage and run names and metric keys. |
| `ID` | String `E` then a positive decimal integer. Pad to four digits with leading zeros only when shorter. At most nine digits. | Fits large registries and ordinary integer readers. |
| `RegistryID` | String of 32 lowercase hex digits. | Fixed width for a caller-supplied 128-bit identity. |
| `Commit` | Full Git object name, 40 or 64 lowercase hex digits in a string. | Supports both Git hash formats. |
| `Digest` | String of 64 lowercase hex digits. SHA-256 of the complete stored bytes, including compression or final LF. | Identifies the exact input. |
| `Day` | String `YYYY-MM-DD`, a valid Gregorian date in years 0001–9999. | One UTC calendar day. |
| `Time` | String `YYYY-MM-DDTHH:MM:SSZ`, valid UTC day and time, seconds 00–59. | Whole seconds suffice for record times. |
| `Count` | JSON integer from 0 to 9007199254740991. | Exact in browser readers. |
| `Decimal` | String of at most 64 bytes matching `-?[0-9]+(\.[0-9]+)?` in full. | Room for fixed-point totals. Bounds exact arithmetic. |
| `Label` | Nonblank string up to 256 bytes. | Fits a coin, strategy name or client identifier. |
| `Text` | Nonblank string up to 16 KiB. | Room for a short report or a diagnostic. Bounds each display. |
| `Value` | String up to 4 KiB, possibly empty. | Allows a structured parameter in one argument. |
| `FileName` | String matching `[A-Za-z0-9][A-Za-z0-9._-]*\.hlrec\.zst` in full, up to 255 bytes. | One portable recording basename. |

Use ASCII digits. Enum values are literal JSON strings. A `Boolean` is
`true` or `false`. Use decimal strings for money, quantities and all
metric values, including counts. Use integers or exact decimal arithmetic,
never binary floating point.

`Opaque` is a JSON object. Preserve all its keys and values without
interpreting them. Allow arrays, objects, strings, booleans, null and
integers in the signed range ±9007199254740991. Use strings for fractions.
Limit this object to 64 KiB as encoded, 16 containers deep counting the
object itself, and 16 KiB per decoded string or key. This bounds the cost
of carrying an evaluator's extra data through readers.

## Registry

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `schema_version` | Count | yes | Library | `1`. |
| `registry_id` | RegistryID | yes | Owner | Unique to this registry. |
| `stages` | Stage[] | yes | Owner | One or more stages in execution order. |
| `headline_metric` | Name | yes | Owner | Key in `units` to show first. |
| `units` | Map<Name,Label> | yes | Owner | Public metric names and their units. |
| `synthetic` | Boolean | yes | Owner | True for generated examples. |

```json
{"schema_version":1,"registry_id":"0123456789abcdef0123456789abcdef","stages":[{"name":"screen","hidden":false},{"name":"holdout","hidden":true}],"headline_metric":"orders","units":{"orders":"count"},"synthetic":true}
```

### Stage

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `name` | Name | yes | Owner | Unique within the registry. |
| `hidden` | Boolean | yes | Owner | Publish only the public result in the registry when true. |

### Marker

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `schema_version` | Count | yes | Library | Equal to the registry version. |
| `registry_id` | RegistryID | yes | Library | Equal to the registry ID. |

```json
{"schema_version":1,"registry_id":"0123456789abcdef0123456789abcdef"}
```

## Registration

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `relation` | Enum | yes | Author | `new_direction`, `improvement` or `control`. |
| `parent` | ID? | yes | Author | Primary parent, `null` for a [root](rfc/0014-experiment-records.md#d1-freeze-the-prediction-before-the-first-run). |
| `references` | ID[] | yes | Author | Distinct experiments credited by the author. May be empty. |
| `hypothesis` | Text | yes | Author | Claim to test. |
| `change` | Text | yes | Author | What this experiment introduces or changes. |
| `rationale` | Text | yes | Author | Why try it. |
| `expected_effect` | Text | yes | Author | Predicted effect. |
| `targets` | Map<Name,Target> | yes | Author | Predictions by target ID. May be empty. |
| `strategy_name` | Label | yes | Author | Exact module factory name. |
| `parameters` | Map<Label,Map<Label,Value>> | yes | Author | One or more exact coin names. For each, the original `--param.KEY` pairs. An empty inner map supplies none. |
| `commit` | Commit | yes | Author | Strategy source revision. |
| `source_sha256` | Digest | yes | Library | `source.tar` from that revision's tree. |
| `module_sha256` | Digest | yes | Library | `strategy.wasm` as supplied to the engine. |
| `scratch_runs` | Count | yes | Author | Exploratory runs before registration. |
| `registered_at` | Time | yes | Owner | When the owner accepted the registration. |
| `origin` | Origin | no | Author | Omit when the client and session were not recorded. |

```json
{
  "relation": "new_direction",
  "parent": null,
  "references": [],
  "hypothesis": "The toy can observe a quote without trading.",
  "change": "Use an idle module.",
  "rationale": "Check the empty action list.",
  "expected_effect": "No order is placed.",
  "targets": {"idle": {"metric": "orders", "basis": "value", "comparator": "eq", "threshold": "0"}},
  "strategy_name": "toy",
  "parameters": {"SYNTH": {"tag": "x"}},
  "commit": "1111111111111111111111111111111111111111",
  "source_sha256": "af87e4b8fffe4b38f2c6cbfb94aa95459c885fb39b9413232077d3d774f870c3",
  "module_sha256": "286757b2c5d59d32ad905d68823934b19d8f230e1656a610edddaed82d079438",
  "scratch_runs": 0,
  "registered_at": "2000-01-03T10:00:00Z",
  "origin": {"client": "toy", "session_id": "s7"}
}
```

### Target

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `metric` | Name | yes | Author | Stage metric named in `registry.json` under `units`. |
| `basis` | Enum | yes | Author | `value` selects `metrics[metric]`. `difference` selects `comparison.differences[metric]`. |
| `comparator` | Comparator | yes | Author | Compare the selected value on the left with the threshold on the right. |
| `threshold` | Decimal | yes | Author | Predicted bound in the metric's unit. |

`Comparator` is one of `lt`, `le`, `eq`, `ne`, `ge`, `gt`, meaning
less, less or equal, equal, unequal, greater or equal and greater.

If the selected value is missing, `Outcome` is `unmeasured`. A `null`
[comparison](#comparison) has no differences. For a measured value use
`met` if the comparison holds and `missed` otherwise.

### Origin

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `client` | Label | yes | Author | Registering client name. |
| `session_id` | Label | yes | Author | Opaque ID within that client. |

### Source and module

The binary examples use Base64 here only. Ignore line breaks. For
`source.tar`, decompress the decoded gzip bytes to get the Git archive.
It has one file, `toy.txt`, describing the toy.

```text
H4sIAAAAAAACA+3QQQrCMBCF4RxlTlDStETwHF4g1CJdmJF0Cu3tDV12oStF4f82D+YthhnT
rbHV3Cf5KsZ+z+qYtQzOn3zXhb6N+7wNfeicd1+wzJZKXVlUX37hXX887k9cdDtLGobxYWLp
JqukfJUy2lKyZK2VTZpn0SI23ccyNw4AAAAAAAAAAAAAAAAA8AOeFGWImAAoAAA=
```

For `strategy.wasm`, use the decoded bytes directly.

```text
AGFzbQEAAAABEwRgAAF/YAABfmABfwF/YAF/AX4DBwYAAAECAwMFAwEAAQdYBwZtZW1vcnkC
AA5hcV9hYmlfdmVyc2lvbgAADWFxX3BhbmljX3Nsb3QAAQdhcV9uYW1lAAIKYXFfcmVzZXJ2
ZQADCGFxX2J1aWxkAAQIYXFfZXZlbnQABQoyBgQAQQELBABBAAsKAEKDgICAwIABCwUAQYAQ
CwoAQpGAgIDwgAELCgBCiICAgMCJAQsLGwEAQYQICxR0b3kAAQAAAAMAAAB0YWcBAAAAeA==
```

## Result

Every metric and criterion uses a unit from the registry or this result.
A result can introduce a metric without editing the registry or disclosing
a hidden metric's name. Omit unmeasured metrics. A run and a stage can
report different sets.

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `registration_sha256` | Digest | yes | Evaluator | Digest of `registration.json` read before evaluation. Must match the stored file. |
| `verdict` | Verdict | yes | Evaluator | `pass` or `fail`. |
| `reason` | Text | on fail | Evaluator | Why the stage failed. |
| `period` | Period | yes | Evaluator | Selected days, including any left untested on failure. |
| `started_at` | Time | yes | Evaluator | Start of the evaluation. |
| `finished_at` | Time | yes | Evaluator | Finish of the evaluation, at or after `started_at`. |
| `test_number` | Count | hidden | Library | Positive ordinal assigned under [D6](rfc/0014-experiment-records.md#d6-publish-once-and-recover-by-name). |
| `units` | Map<Name,Label> | yes | Evaluator | Units for additional metrics in this result only. Cannot override registry keys. |
| `metrics` | Map<Name,Decimal> | yes | Evaluator | Measurements across the stage. |
| `criteria` | Criterion[] | yes | Evaluator | Tests applied, in display order. |
| `target_outcomes` | Map<Name,Outcome> | yes | Evaluator | Exactly one entry per registered target ID. |
| `comparison` | Comparison? | yes | Evaluator | Parent comparison or `null` under [D4](rfc/0014-experiment-records.md#d4-compare-like-runs). |
| `engine` | Engine | yes | Evaluator | One executable for the stage. |
| `settings` | Settings | yes | Evaluator | Common run arguments, including defaults. |
| `rules_sha256` | Digest? | yes | Evaluator | Digest of the stage's `rules.json`, or `null` if no rules were supplied. |
| `runs` | Run[] | yes | Evaluator | One entry per attempted run, at least one. |
| `evaluator` | Opaque | yes | Evaluator | Writer's own data. Use `{}` when empty. |

The visible `screen/result.json` has one run and one criterion.

```json
{
  "registration_sha256": "89f3f71eacee1ab14d2fcdf1b3a4cc7caefa61fa3faf039bd4eba5a9d9ce42c7",
  "verdict": "pass",
  "period": {"first_day": "2000-01-01", "last_day": "2000-01-01"},
  "started_at": "2000-01-03T10:01:00Z",
  "finished_at": "2000-01-03T10:01:01Z",
  "units": {},
  "metrics": {"orders": "0"},
  "criteria": [{"metric": "orders", "value": "0", "comparator": "eq", "threshold": "0", "outcome": "pass"}],
  "target_outcomes": {"idle": "met"},
  "comparison": null,
  "engine": {"commit": "2222222222222222222222222222222222222222", "dirty": false, "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
  "settings": {"network": "testnet", "report_latency_ms": 0, "maker_fee_bps": "0", "min_notional": "10.00", "fill_model": "strict_trade_through"},
  "rules_sha256": "70c9b5c07467152cb3612b8dabbd4053dcad95d2c4807ab4b0a4dc664bbe964f",
  "runs": [{
    "id": "r1", "coin": "SYNTH", "day": "2000-01-01", "order_latency_ms": 0,
    "recordings": [{"name": "one.hlrec.zst", "sha256": "d17c7c2a92bf0c116d61c757a26a94122c3518de5aaec27db7fe69907bd937f0"}],
    "exit_status": 0, "metrics": {"orders": "0"}, "account_interval_ms": 60000
  }],
  "evaluator": {}
}
```

The private `holdout/result.json` records a strategy failure.

```json
{
  "registration_sha256": "89f3f71eacee1ab14d2fcdf1b3a4cc7caefa61fa3faf039bd4eba5a9d9ce42c7",
  "verdict": "fail",
  "reason": "The strategy failed in r2.",
  "period": {"first_day": "2000-01-02", "last_day": "2000-01-02"},
  "started_at": "2000-01-10T10:01:00Z",
  "finished_at": "2000-01-10T10:01:02Z",
  "test_number": 1,
  "units": {},
  "metrics": {},
  "criteria": [],
  "target_outcomes": {"idle": "unmeasured"},
  "comparison": null,
  "engine": {"commit": "2222222222222222222222222222222222222222", "dirty": false, "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
  "settings": {"network": "testnet", "report_latency_ms": 0, "maker_fee_bps": "0", "min_notional": "10.00", "fill_model": "strict_trade_through"},
  "rules_sha256": null,
  "runs": [{
    "id": "r2", "coin": "SYNTH", "day": "2000-01-02", "order_latency_ms": 0,
    "recordings": [{"name": "two.hlrec.zst", "sha256": "daf3715c3d44b385a4150a49731e7108fd8faded3a6f2bb876f54c7bdb1ca621"}],
    "exit_status": 3, "diagnostic": "strategy failure \"toy\" event (market at 946771200002000000 ns): range outside linear memory",
    "metrics": {}
  }],
  "evaluator": {"batch": "b5"}
}
```

### Period

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `first_day` | Day | yes | Evaluator | First UTC day, inclusive. |
| `last_day` | Day | yes | Evaluator | Last UTC day, inclusive. Must be on or after `first_day`. |

### Criterion

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `metric` | Name | yes | Evaluator | Measurement tested. |
| `value` | Decimal | yes | Evaluator | Left operand. Must match the stage metric if present. |
| `comparator` | Comparator | yes | Evaluator | Same operators as a [target](#target). |
| `threshold` | Decimal | yes | Evaluator | Right operand in the same unit. |
| `outcome` | Verdict | yes | Evaluator | Whether the comparison passed. |

### Comparison

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `scope` | Pair[] | yes | Evaluator | All shared runs. Empty when none match. |
| `differences` | Map<Name,Decimal> | yes | Evaluator | Child minus parent for every metric both measured in the same unit over `scope`. Omit all other keys. Empty for an empty scope. |
| `engine_changed` | Boolean | yes | Evaluator | True exactly when the two `engine.sha256` values differ. |
| `rules_changed` | Boolean | yes | Evaluator | True exactly when the two `rules_sha256` values differ. Two nulls are equal. |

A second toy registry lists `net` and `fees` in the same currency.
The author gives the child these `targets`.

```json
{
  "cost": {"metric": "fees", "basis": "value", "comparator": "lt", "threshold": "100"},
  "gain": {"metric": "net", "basis": "difference", "comparator": "gt", "threshold": "5"}
}
```

The parent used an older engine. With stage fees of `"90"` and this
comparison, both targets are `met`.

```json
{"scope":[{"child":"r3","parent":"r1"}],"differences":{"fees":"-2","net":"6"},"engine_changed":true,"rules_changed":false}
```

With no shared runs, `{"scope":[],"differences":{},"engine_changed":true,"rules_changed":false}`
leaves `gain` unmeasured. `cost` still uses the stage fees.

### Pair

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `child` | Name | yes | Evaluator | Run ID in this stage. |
| `parent` | Name | yes | Evaluator | Matching run ID in the parent's stage. |

### Engine

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `commit` | Commit | yes | Evaluator | Aqueduct revision used for the build. |
| `dirty` | Boolean | yes | Evaluator | Whether tracked files differed at build time. |
| `sha256` | Digest | yes | Evaluator | Complete `hl-backtest` executable. |

### Settings

Replace underscores with hyphens and prefix each name with `--` to get
its flag. Keep the exact fee and minimum spellings. Both appear in stdout.

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `network` | Enum | yes | Evaluator | `mainnet` or `testnet`. |
| `report_latency_ms` | Count | yes | Evaluator | Report latency in whole milliseconds. |
| `maker_fee_bps` | Decimal | yes | Evaluator | Basis points from −10000 through 10000, in multiples of 0.0001. |
| `min_notional` | Decimal | yes | Evaluator | Nonnegative minimum in settlement currency. Its value times 100000000 must be a signed 64-bit integer. |
| `fill_model` | Enum | yes | Evaluator | `strict_trade_through` or `l2_queue`. |
| `jump_share` | Decimal | for l2_queue | Evaluator | Fraction from 0 to 1 in multiples of 0.00000001. |

### Run

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `id` | Name | yes | Evaluator | Unique within the stage. |
| `coin` | Label | yes | Evaluator | Key in the registered `parameters`. |
| `day` | Day | yes | Evaluator | UTC day within the period. |
| `order_latency_ms` | Count | yes | Evaluator | Order latency in whole milliseconds. |
| `recordings` | Recording[] | yes | Evaluator | Nonempty ordered list of inputs supplied, even if the engine stopped early. |
| `exit_status` | Count | on engine exit | Engine | `0` for success, `1`, `2` or `3` for [failure](strategy-guide.md#diagnose-a-failure). |
| `stop_reason` | Enum | on evaluator stop | Evaluator | `time_limit`, `memory_limit` or `output_limit`. |
| `diagnostic` | Text | on failure | Evaluator | Verbatim excerpt from `engine.log` on engine failure. The evaluator describes a stop. |
| `metrics` | Map<Name,Decimal> | yes | Evaluator | Measurements of this run. |
| `account_interval_ms` | Count | with account.csv | Evaluator | Positive row interval in milliseconds. Must divide 86400000. |

The triple of coin, day and order latency is unique in the stage.
The sum of order and report latency must fit in signed 64-bit nanoseconds.

Require exactly one of `exit_status` and `stop_reason`. A nonzero exit
or an evaluator stop fails the run. A stopped run keeps only its row,
since even stderr may be incomplete.

For a failed run, keep `metrics` empty. Any failed run forces `fail`
with a reason, empty stage metrics and criteria, all targets `unmeasured`
and `comparison: null`. Keep successful runs intact. A stage that fails
with every run successful keeps its measurements.

Here the first 19 runs succeeded. The evaluator stopped the last run.

```json
{
  "id": "r20", "coin": "SYNTH", "day": "2000-01-01", "order_latency_ms": 19,
  "recordings": [{"name": "one.hlrec.zst", "sha256": "d17c7c2a92bf0c116d61c757a26a94122c3518de5aaec27db7fe69907bd937f0"}],
  "stop_reason": "time_limit", "diagnostic": "The run exceeded its time limit.",
  "metrics": {}
}
```

### Recording

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `name` | FileName | yes | Evaluator | Original basename, unique in the run. All inputs share a directory to preserve path order. |
| `sha256` | Digest | yes | Evaluator | Digest of the compressed recording. |

## Public result

The public `holdout/result.json` is the entire public stage. Copy the
values from the full result. Encode the public object and its `period`
in their table order without escapes or whitespace except the final LF.
Write the ordinal as decimal digits without leading zeros.

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `verdict` | Verdict | yes | Library | Published decision. |
| `period` | Period | yes | Library | Selected UTC days. |
| `finished_at` | Time | yes | Library | Evaluation finish. |
| `test_number` | Count | yes | Library | Hidden test number. |

```json
{"verdict":"fail","period":{"first_day":"2000-01-02","last_day":"2000-01-02"},"finished_at":"2000-01-10T10:01:02Z","test_number":1}
```

## Conclusion

| Field | Type | Required | Writer | Meaning |
| --- | --- | --- | --- | --- |
| `conclusion` | Text | yes | Author | What the author learned. |
| `next_steps` | Text | yes | Author | Planned follow-up. |
| `references` | ID[] | yes | Author | Distinct earlier experiments. May be empty. |
| `written_at` | Time | yes | Owner | When the owner accepted the conclusion. |

```json
{"conclusion":"The toy placed no orders in screen.","next_steps":"Keep the idle example.","references":[],"written_at":"2000-01-03T10:02:00Z"}
```

## Engine files

Keep the exact bytes. The linked engine formats own their fields.
Copy only finished files. [Strategy failure](rfc/0013-isolated-strategy-module.md#d5-select-the-module-and-stop-on-a-strategy-failure)
leaves only `engine.log` to store.

### `rules.json`

Supply the [dated rules file](usage.md#dated-price-and-size-rules) used
by all runs in the stage. It must cover each selected network and coin.

```json
{"instruments":[{"network":"testnet","coin":"SYNTH","versions":[{"effective_from":"0","sz_decimals":2,"asset_id":"17"}]}]}
```

### `summary.json`

The [backtest summary](strategy-guide.md#read-the-backtest-summary) is
one line. Its `strategy` contains the factory's canonical parameters.
The registered arguments can have different spellings.

```json
{"coin":"SYNTH","network":"testnet","files":1,"strategy_name":"toy","strategy":{"tag":"x"},"order_latency_ms":0,"report_latency_ms":0,"maker_fee_bps":"0","min_notional":"10.00","fill_model":"strict_trade_through","rules":[{"effective_from":"0","sz_decimals":2,"asset_id":"17"}],"first_ts_local_ms":946684800001,"last_ts_local_ms":946684800001,"events":{"bbo":1,"l2_snapshots":0,"l2_diffs":0,"trades_live":0,"feed_gaps":0},"skipped":{"trades_replayed":0,"decode_errors":0,"rounded_values":0,"truncated_files":0},"gaps":{"disconnected":0,"shutdown":0,"dropped":0,"process_change":0,"truncated":0,"l2_decode_error":0},"time":{"negative_latency":0,"local_time_raised":0,"exchange_time_out_of_order":0,"process_clock_raised":0,"process_clock_max_raise_ns":0},"actions":{"cancel":0,"cancel_all":0,"modify":0,"place":0},"reports":{"accepted":0,"cancel_rejected":0,"canceled":0,"filled":0,"modified":0,"modify_rejected":0,"rejected":0,"rejections_by_reason":{"below_min_notional":0,"duplicate_client_order_id":0,"invalid_order":0,"unknown_order":0,"unsupported":0,"would_cross":0}},"fills":{"count":0,"bought_qty":"0","sold_qty":"0"},"open_orders_at_end":0,"late_print_misses":{"trades":0,"qty":"0"},"book":{"snapshots":0,"snapshots_rejected":0,"diffs_applied":0,"diffs_stale":0,"diffs_unsynced":0,"diffs_rejected":0,"gap_desyncs":0},"pending_at_end":{"actions":0,"reports":0,"timers":0},"report_wait_ns":{"action":{"count":0,"delayed":0,"p50":null,"p90":null,"p99":null,"max":null},"fill":{"count":0,"delayed":0,"p50":null,"p90":null,"p99":null,"max":null}},"pnl":{"excluded":["funding"],"position":"0","mark_px":"99","mark_ts_exch_ms":946684800001,"notional":"0","fees":"0","gross":"0","net":"0","max_abs_position":"0","min_net":"0","min_net_ts_exch_ms":null}}
```

### `engine.log`

Treat stderr as text. The first example is `r1`. The second is `r2`.

```text
read_decode_ms=0 replay_ms=2 callbacks=1
```

```text
hl-backtest: no grid check applied
strategy failure "toy" event (market at 946771200002000000 ns): range outside linear memory
```

### `account.csv`

Use the columns in [Write the account over time](usage.md#write-the-account-over-time).

```csv
interval_start_ms,marks,fills,bought_qty,sold_qty,mark_px,position,low_position,high_position,cash,fees,net,low_net,high_net
946684800000,1,0,0,0,99,0,0,0,0,0,0,0,0
```

### `session.jsonl`

Use the [version 5 backtest session](session-file.md#start). The toy
emitted no actions or timers, so the next row is the [end](session-file.md#end).

```jsonl
{"kind":"start","schema_version":5,"commit":"2222222222222222222222222222222222222222","dirty":false,"module_sha256":"286757b2c5d59d32ad905d68823934b19d8f230e1656a610edddaed82d079438","module_abi":1,"wasm_profile":"core-v1","wasmtime_version":"51.0.1","runtime_target":"x86_64-unknown-linux-gnu","build_fuel":1000000000,"event_fuel":100000000,"memory_bytes":268435456,"driver":"backtest","network":"testnet","source":null,"coin":"SYNTH","instrument":"3509668803","process_start_wall_ns":null,"strategy_name":"toy","strategy_tag":"1","strategy":{"tag":"x"},"sim":{"model":"strict_trade_through","order_latency_ns":"0","report_latency_ns":"0","maker_fee_bps":"0","min_order_notional_usd":"10"},"rules":[{"effective_from":"0","sz_decimals":2,"asset_id":"17"}]}
{"kind":"end","stop_ns":"946684800001000000","last_raw":{"file_index":"0","record_index":"1"},"manifest":[{"path":"one.hlrec.zst","file_seq":"0","sha256":"d17c7c2a92bf0c116d61c757a26a94122c3518de5aaec27db7fe69907bd937f0"}],"pnl":{"excluded":["funding"],"cash":"0","position":"0","mark_px":"99","mark_ts_exch_ns":"946684800001000000","notional":"0","fees":"0","gross":"0","net":"0","max_abs_position":"0","min_net":"0","min_net_ts_exch_ns":null},"open_orders":0,"pending_actions":0,"undelivered_reports":0,"outstanding_timers":0,"late_print_misses":{"trades":0,"qty":"0"}}
```
