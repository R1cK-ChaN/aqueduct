# Market export reference

[`hl-backtest market`](usage.md#export-a-recording-for-market-replay) writes
one coin's market for reuse across sessions. Open `index.json` to locate a
chunk. Each chunk is UTF-8 JSON Lines, one object per line with a final LF.

## Index

| Field | Meaning |
| --- | --- |
| `network`, `coin` | Selected network (`mainnet` or `testnet`) and coin name. |
| `commit` | Engine build's Git commit, or `unknown` when unavailable. |
| `recordings` | Input files in replay order. Each has a `name` (basename) and `sha256` of the compressed bytes. |
| `chunk_ms` | Chunk length in whole milliseconds. |
| `chunks` | Chunks in increasing order of `start_ms`. |
| `depth_spans` | Exchange-time intervals with a usable book. Each has an inclusive `start_ns` and an exclusive `end_ns`. |

| Chunk field | Meaning |
| --- | --- |
| `file` | Relative file name. Names sort in chronological order. |
| `start_ms` | Inclusive start in Unix epoch milliseconds. |
| `counts` | Integer counts for `depth`, `quote`, `trade` and `gap`, excluding carried rows. |
| `bytes`, `sha256` | Size and SHA-256 of the entire file, including carries and newlines. |

Millisecond values and byte sizes are JSON integers. All SHA-256 values
are strings of 64 lowercase hexadecimal digits.

Chunks include their start and exclude their end. Only intervals with events
are listed. For a quiet interval, open the last chunk starting at or before
the requested time and use its final state. Before the first chunk there is
no state. Depth coverage starts at a valid snapshot, ends at a gap and
resumes at the next valid snapshot. An open span includes the last recorded
exchange timestamp and ends one nanosecond later.

## Rows

Every row has `kind`, `ts_exch_ns` (exchange time) and `ts_local_ns` (when
the strategy could observe the event). A recorded gap uses its raw wall
timestamp for `ts_exch_ns`. All `*_ns` values are signed decimal strings in
Unix epoch nanoseconds. Compare them as integers, for example with JavaScript
`BigInt`. Prices (`px`) and quantities (`qty`) are exact decimal strings.

| `kind` | Other fields |
| --- | --- |
| `depth` | `bids` and `asks` replace the entire visible book. Each is an array of `[px, qty, orders]`, best price first. `orders` is a positive integer or `null` when unknown. |
| `quote` | `bid` and `ask` each contain `[px, qty]` or `null`. Replace both sides, including any absent side. |
| `trade` | `px`, `qty`, `aggressor` (`buy` or `sell`) and `tid` (unsigned decimal string). |
| `gap` | `cause` is `disconnected`, `shutdown`, `dropped`, `process_change`, `truncated`, `l2_decode_error` or `book_error` (a rejected update broke synchronization). Clear the book and quote. |

Each accepted snapshot and applied difference produces one full `depth` row.
Stale differences and differences received without a valid book produce
none. Quotes and trades remain visible during a break in depth.

## Read one chunk

Start with an empty book and quote. A chunk carries the last depth and
the last quote known just before its start, each independently. A gap
clears both. A new quote can carry over on its own before the next snapshot.
Carried rows come first, depth before quote when both are present. They
have `carried: true` and retain both original timestamps. Use them as
initial state only. Trades and gaps never carry over.

The remaining rows belong to the chunk by exchange time and appear in engine
delivery order. **Exchange time can go backwards, even within a chunk.**
For an exchange-time view, stably sort these rows by numeric `ts_exch_ns`,
keeping file order on ties, then apply all rows through the requested time.
Stopping at the first later timestamp in file order can miss an earlier
quote or trade. Each depth already includes the updates applied in delivery
order.

For a local-time view, show a row only once `ts_local_ns` has been reached.
An event can arrive after its exchange-time chunk ends, even after events in
the next chunk. To replay across that boundary, omit carried copies and merge
the original rows by local time, preserving delivery order within each file.
