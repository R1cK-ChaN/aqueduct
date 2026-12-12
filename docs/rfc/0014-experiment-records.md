# RFC 0014: Record experiments and their lineage

- Status: accepted (2026-12-13)
- Date: 2026-12-12
- Applies to: experiment writers and readers under `research/`

A [backtest summary](../strategy-guide.md#read-the-backtest-summary)
describes one run. An experiment also records what the author predicted,
which experiment they changed and why they stopped. A hidden test gives
the author a verdict without the numbers they could tune against.
[Field reference](../experiment-records.md) · [Issue 108][issue]

## Terms

A **registry** holds experiments with the same ordered list of stages.
An **experiment** tests one strategy module and its registered parameters.
A **run** is one invocation of `hl-backtest run`. A **stage** groups runs
under one verdict. Its **period** names the UTC days selected for the
test. Evaluation can take place much later.

The **author** supplies a prediction and may write a conclusion. The
**evaluator** runs the tests and supplies the measurements and verdicts.
The **owner** controls the directories and trusts the evaluator with
hidden results. An author can be a program.

## Layout

```text
registry/
  registry.json
  E0001/
    registration.json
    source.tar
    strategy.wasm
    conclusion.json
    stages/
      screen/
        result.json
        rules.json
        runs/<run ID>/
          summary.json
          engine.log
          account.csv
          session.jsonl
      holdout/
        result.json
private/
  registry.json
  E0001/stages/holdout/
    result.json
    rules.json
    runs/<run ID>/
```

Here `screen` is visible and `holdout` is hidden. A full stage has the
same layout in either root. The [file table](../experiment-records.md#files)
gives the conditions for each file. The experiment directory gives its
ID. Stage and run directories must match the declared names and IDs.

## Decisions

### D1. Freeze the prediction before the first run

Write every file once, including the registry definition. Assign
consecutive IDs starting at `E0001`. Publish the source, module and
[registration](../experiment-records.md#registration) together. Use
that module and the registered parameters for every stage. A correction
takes a new ID. Editing the original could turn an observation into a
prediction.

A `new_direction` has no parent. An `improvement` or `control` has exactly
one. Following parents reaches the root of the **line**. All its branches
belong to that line. References can cross lines and give credit without
changing ancestry. The parent and every reference, including one in a
conclusion, must exist and have a smaller ID than the experiment itself.
This rules out cycles without a graph search.

### D2. Derive state from published stages

Keep stage names and tests in the records so each owner can choose how
to judge an experiment. A [target](../experiment-records.md#target)
predicts a stage value or its difference from the parent. The author
can predict an improvement before the parent's value is known.
A criterion records a test the evaluator applied. The evaluator supplies
the outcomes and verdict.

An engine failure or a run stopped at an evaluator limit triggers the
[failed run rule](../experiment-records.md#run). An evaluator fault,
such as a full disk, leaves the test incomplete. Publish no result.

Publish in list order without gaps. Start the first stage at or after
registration. Each later stage requires a published pass in the previous
stage. Its start cannot precede that finish. A failure ends the experiment.
There is no deadline. Derive the state from public results. Storing it
separately would require a second write that could fall behind.

| Last published stage | State |
| --- | --- |
| None | `registered` |
| Failed | `<name>_failed` |
| Passed with another stage to come | `<name>_passed` |
| Passed the final stage | `confirmed` |

Write the optional [conclusion](../experiment-records.md#conclusion)
once a stage is public. Its time cannot precede the first finish.
It leaves the state unchanged. Later stages can still run. JSON keeps
headings in the author's text from becoming fields.

### D3. Keep enough to repeat one run

Use the module interface in [RFC 0013](0013-isolated-strategy-module.md).
Keep the tested bytes. A rebuild from the same source can differ. The
engine and recordings are large and shared, so keep their identities.
The executable digest also pins the runtime, target and engine limits.
A commit alone would not identify a dirty build.

To repeat a successful run, a reader uses the [full result](../experiment-records.md#result).

1. Check its registration digest and the registered source and module
   digests. Check the dated rules when present. Find a trusted engine by
   executable digest. Resolve every recording name under one supplied
   recording directory and verify its digest. Stop on a missing file or
   mismatch. Use the verified bytes throughout.
2. Pass `run`, `--strategy-module`, `--strategy`, and one `--param.KEY`
   and value per registered pair for the run's coin. Supply `--coin`,
   `--order-latency-ms`, the [settings](../experiment-records.md#settings)
   and `--rules-file` when present. Use separate arguments. After `--`,
   pass the recorded names in order under the same common prefix. Paths
   [break ties](../usage.md#run-a-recording-backtest) between inputs.
3. Require exit 0 and compare stdout with `summary.json` byte for byte,
   including the newline. A reader can request fresh output files.
   Neither output paths nor timings in stderr enter the comparison.

### D4. Compare like runs

Compare with the direct parent's result for the **same stage**. Set
`comparison` to `null` if either stage had a failed run, there is no
parent or the parent has yet to publish that stage. Check availability
when committing the full result. A later parent result leaves the
comparison unchanged.

A shared run has the same coin, day, order latency, settings and ordered
recording names and digests on both sides. Compare decimal settings by
value. The strategy and its parameters may differ. Record all such pairs
in child run order. They form the [comparison scope](../experiment-records.md#comparison).

Keep pairs when the engine or rules digest changes. A rebuild or a rule
for another coin can change a digest. Flag each change once per comparison
since the engine and rules apply to the whole stage. The evaluator uses
only the shared runs for each difference. Subtracting whole-stage values
would mix different grids.

Use the last **visible** published stage for the headline, even after a
hidden verdict. Look up the registry's headline key in that stage's
`metrics` for the value and in `comparison.differences` for the change.
With no shared runs, keep the headline and leave the difference missing.
With no visible result, both are missing. Show missing values as `null`
in JSON and `n/a` in text. Zero is a measurement.

### D5. Give the author only the public files

The author reads `registry/` and submits registrations and conclusions
to the owner. Only the owner writes the trees. The owner supplies both
acceptance times so the author cannot backdate a prediction. The evaluator
runs under the owner's authority. Restrict `private/` and all work
directories to the owner. Directory permissions protect the numbers even
when the author writes a reader.

Require both roots for hidden publication or access to hidden data.
Whenever both are supplied, verify the [private marker](../experiment-records.md#marker). Reject
equal or nested roots, including aliases. A registry-only call never
searches for the other root. Open entries relative to the supplied
directory handles. Reject symlinks and special files.
Never follow paths from a session, log or archive.
Validate IDs and names before using them as path components.

Build the [public result](../experiment-records.md#public-result) from
its four fields alone. Only the public part may inform later public
records, including comparisons and conclusions.

For equal public inputs, visible names, bytes and sizes must be identical.
File times can reveal when publication happened.

### D6. Publish once and recover by name

Use local filesystems with atomic rename and directory sync. Build each
new file or directory in owner-only space outside both trees on the
destination filesystem. For a stage, write `result.json` last. Validate
the new record. Sync files and then directories from the leaves up.
Rename once into an absent destination. Sync both parents before
acknowledging the write or starting the next publication. After an
interruption, discard unfinished work and sync any surviving rename
before relying on it.

Serialize creation with an exclusive `flock` on the public parent
directory. A visible-only registry needs no private root. For a registry
with hidden stages, install the private root first. A retry may reuse
its matching marker with no experiments. Install the public root with
its registry file in one rename. Never recreate a lost private root.

Use `flock` on the public root directory as in
[the grid runner](../../research/grid_run.py). Readers take a shared
lock for a consistent view. Writers wait for an exclusive lock, recheck
the records and hold it through the last sync. Allocate the next ID
under that lock. Publish the whole experiment directory so a stopped
writer leaves no gap. Include an empty `stages/`. A Git checkout can
omit that empty directory. Recreate and sync it if missing just before
the first public stage rename. A conclusion takes one file rename.
A visible stage takes one directory rename, including its runs.
A second publication returns the existing stage.

The publication key is registry ID, experiment ID and stage name.
Inspect existing destinations **before** considering new input.
For hidden stages, count passes and failures together across all stage
names within one line and exact period. Numbers start at one and have
no gaps or duplicates. Use publication order, since an older experiment
can finish later. Complete any pending public copy before allocating
the next number. Store it in the full result to avoid a counter file.

| Full stage in private | Public stage | Action under the lock |
| --- | --- | --- |
| Absent | Absent | Check eligibility. Create and sync missing private parents. Install the complete private stage, then continue with the next row. |
| Present | Absent | Validate the stored stage. Build its public part and rename that directory into place. |
| Present | Present | Verify the public bytes against the stored projection. Return the original publication. |
| Absent | Present | Refuse a paired read or write. The evidence is missing. |

Refuse damage or a mismatch. Empty private parents carry no state.
Only the public rename advances the state. A paired check recognizes a
valid private-only stage as pending. Readers still see the prior state.

Until the private rename the caller retains the evaluated inputs for
retry. From that rename on, a retry needs only the key. Ignore replacement
input, even a different verdict. Report whether the stage was new,
recovered or already public. This handles concurrent publishers and a
lost reply. Publication never invokes the engine.

### D7. Use one reader

Use a single standard-library Python module under `research/` for the
library and command. Support `python3 -I -B` from the repository root and
import by file path without installation. The owner and evaluator supply
all times. The library reads no clock.

| Operation | Contract |
| --- | --- |
| `create_registry` | Take the roots and registry definition. Return the registry ID. |
| `register_experiment` | Take the prediction and both artifacts. Return the assigned ID. |
| `publish_stage` | Take the key and, for a new stage, the evaluation and its files. Return the publication status and public record. |
| `write_conclusion` | Take the ID and conclusion. Reject a second write. |
| `read_registry`, `read_experiment`, `read_stage`, `read_run` | Return public records by default. Only an explicit request for a named hidden stage or run can return its private data. |
| `state`, `lineage` | Derive one state or the public tree in numeric ID order. |
| `check` | Validate the registry or the supplied pair without changing either tree. |

On a write, validate the new record and all its files in full. Under
the lock, read only the installed JSON records needed for the decision.
For example, registration needs the registry definition and the list
of IDs. Publication can also need a prediction, earlier results, a
parent comparison or the hidden test numbers for a line and period.
Recovery uses the installed private result. Each rename installs a
complete record, so writers never reopen existing archives, modules,
rules or run files.

Use `check` to validate every record and file in the supplied trees.
Full validation covers the field tables, file sets, sizes, local
digests, relationships, stages, test numbers, comparison scopes,
digest change flags and target outcomes.
Check run settings against the summary and any retained session. Allow
for the [engine's canonical spelling](../experiment-records.md#summaryjson).
Only replay needs an executable and recordings. The library never runs
a module, extracts an archive or recomputes a measurement.

`check DIR` and `tree DIR` take only the registry. Check the registry
file first, then experiments by ID, stages in list order and runs in
result order. Check the facts available to that reader. For example,
the public reader checks successive finish times. Only the owner can
check a hidden start. Report the first invalid public file and field.
For any private error return just `invalid private record`. Suppress
underlying exceptions, paths, values and sizes in output and logs.

`tree DIR` prints the lineage. `tree DIR --json` returns the registry
object under `registry` and an `experiments` array. Each entry contains
`id`, `root`, `registration`, `stages` (public results
by stage name), `conclusion`, `state`, `headline_stage`, `headline` and
`difference`. Use `null` for absent derived values and conclusions.
Take the parent, references and origin from the registration. Use its
date for a recorded origin. Leave an omitted origin unknown. Read and
validate only these JSON records before printing the tree.
Escape control characters, line separators and bidirectional controls
in all command output, including errors. JSON escapes preserve the text.

## Compatibility

Version 1 starts a new registry. Reject unknown versions and unknown
fields at every level. The [named maps and `evaluator`](../experiment-records.md#encoding)
allow new data without changing the schema. A change to the closed
fields or their meaning needs a new version. Keep old registries intact.
The [engine files](../experiment-records.md#engine-files) retain their
own formats. Neither an existing session nor a grid needs conversion.

[issue]: https://github.com/R1cK-ChaN/aqueduct/issues/108
