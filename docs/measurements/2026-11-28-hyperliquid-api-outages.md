# Hyperliquid API outages, 2026-11-28 and 2026-12-05

What happened to the public WebSocket during each outage, and how long did
the recorder wait between the last failed connection and the next attempt?

## Site and inputs

The samples cover 08:00–09:00 UTC on each date in Tokyo, the measurement
site for [HL-150](../venues/hyperliquid.md#hl-150). Each hour has one
Hyperliquid input and two Binance futures comparison inputs. The recordings
are unpublished. The SHA-256 values identify the compressed bytes.

| File | SHA-256 |
| --- | --- |
| `hl-20261128T08-1795852800108.hlrec.zst` | `f716de86e45f7ca4c39b6c20763ea8d9b8c0269d9e4e1951e31ff6c0023f2379` |
| `binance-public-20261128T08-1795852800031.hlrec.zst` | `9164731d9eed775058f2856dedcabb8d4597fc021293baf74476b52b353c72e4` |
| `binance-market-20261128T08-1795852800006.hlrec.zst` | `54fc1500863a80f8371bf61d4c5ec7b6ec09736be570d70cdd77c27d147a6b87` |
| `hl-20261205T08-1796457600115.hlrec.zst` | `5bdbef6f109a24a69c666b1690680b836e20abc20a41301a7efb129458d302af` |
| `binance-public-20261205T08-1796457600033.hlrec.zst` | `ebbde36c096511f032b828a97bd828eb00596df505486a8541b8e88da13bf01b` |
| `binance-market-20261205T08-1796457600033.hlrec.zst` | `fd3e9e5d39e882d0711dd25ab08920da0b1d883f0eec0be0402cceadfeb360db` |

## Method

For each input, set `file` to its path and select records whose kind is
`Meta`. Convert the first field (receive wall time in nanoseconds) to UTC.

```sh
hl-recorder dump "$file" 5000000 | awk '$3 == "Meta"'
```

Follow the Hyperliquid lifecycle events in order. Measure each retry wait
from `connect_failed` to the next `connecting`. Check the Binance files for
connection lifecycle events over the same hours.

For the L2 gaps, set up a fresh local ClickHouse database and run the loader
migrations as described in the [local setup guide](../../schema/local/README.md).
For each sample hour, set `file` to the Hyperliquid input listed above and load it.

```sh
target/release/hl-loader load rawlog --no-carry "$file"
```

Each file continues a connection from an earlier, unpublished file, so the
books start empty and the sampled instrument's L2 rows begin at its first
in-hour subscription snapshot (after the 08:09:53 UTC reconnect on November 28
and after the 08:30:42–08:30:43 UTC server close and reconnect on December 5),
before that hour's measured gap.

Run the query once for each hour. Set `hour_utc` to `2026-11-28 08:00:00`
or `2026-12-05 08:00:00` and `instrument` to the `hl.instruments.instrument_id`
of the same liquid main-dex perpetual in both samples. The query returns
the receive times on either side of the largest gap between loaded L2 rows
within the hour. The results table rounds that gap to the nearest tenth
of a second.

```sql
WITH toDateTime({hour_utc:String}, 'UTC') AS hour_start
SELECT
    previous_recv,
    ts_recv,
    (toUnixTimestamp64Nano(ts_recv) - toUnixTimestamp64Nano(previous_recv)) / 1e9 AS gap_seconds
FROM
(
    SELECT
        ts_recv,
        lagInFrame(toNullable(ts_recv)) OVER (ORDER BY ts_recv) AS previous_recv
    FROM hl.l2_snapshot FINAL
    WHERE source = 'ws_public'
      AND instrument_id = {instrument:UInt32}
      AND ts_recv >= hour_start
      AND ts_recv < hour_start + INTERVAL 1 HOUR
)
WHERE previous_recv IS NOT NULL
ORDER BY gap_seconds DESC, ts_recv
LIMIT 1
```

## Results

The Hyperliquid endpoint was `wss://api.hyperliquid.xyz/ws`. All times are UTC.

| Observation | 2026-11-28 | 2026-12-05 |
| --- | --- | --- |
| Existing connection: `disconnected`, `no frame for 3000 ms` | 08:09:53.386 | 08:39:20.608 |
| New connection opens, then `no frame for 3000 ms` | 08:09:53.915 → 08:09:59.980 | 08:39:21.143 → 08:39:27.232 |
| New connection opens, then `no frame for 3000 ms` | 08:10:01.007 → 08:10:06.624 | 08:39:28.260 → 08:39:34.373 |
| `connect_failed` | Five records with `HTTP error: 502 Bad Gateway` at 08:10:08.645, 08:10:12.674, 08:10:20.701, 08:10:36.728 and 08:11:16.755. The last attempt started at 08:11:06.728. | One `500 Internal Server Error` at 08:39:36.399, then five `502 Bad Gateway` responses at 08:39:40.421, 08:39:48.450, 08:40:04.482, 08:40:34.500 and 08:41:04.523. |
| Next attempt after the last refusal | 08:11:46.756 (30.0 s later) | 08:41:34.523 (30.0 s later) |
| `connected` | 08:11:56.783 | 08:41:34.553 |
| Longest gap between L2 updates for the sampled perpetual | 115.8 s, 08:10:01.123 → 08:11:56.894 | 126.3 s, 08:39:28.378 → 08:41:34.678 |

After the refusals, the recorder waited 4, 8, 16, 30 and 30 s on November 28,
and 4, 8, 16, 30, 30 and 30 s on December 5. The two Binance futures sources
in the same recorder process recorded no connection lifecycle event in either hour.

## Limitations

In each sample the endpoint could have recovered at any point during the
final 30 s wait. The records give no more precise recovery time, so the
wait could have added up to 30 s to each gap. The HTTP responses and
comparison sources do not identify the cause of the outages. Both occurred
on a Saturday in the 08:00 UTC hour. Two observations at one site do not
establish a schedule.

## Register entry that cites this note

- [HL-151](../venues/hyperliquid.md#hl-151)
