# Session analysis reference

```bash
hl-backtest analyze --session session.jsonl --out analysis \
  --horizons-ms -100,0,100,1000
```

The command writes to `<directory>.part` and renames it to `<directory>`.
It refuses either path if it already exists. The optional comma-separated list gives
distinct signed whole milliseconds in column order. It defaults to
`-500,-100,100,500,1000,5000,60000`. To move the recordings, pass their
new paths in [manifest order](session-file.md#end) after the options.
Otherwise relative recording paths resolve beside the session.

The command verifies the recording digests and uses the recorded actions
and reports. It needs neither the strategy module nor the original build.
`identity.replay_checked` is `false`. Use
[`run --check-session`](session-file.md#writing-and-checking) to reproduce
decisions. A sealed session includes work through `end.stop_ns`. An open
paper session includes only work and market inputs strictly before the
latest complete [checkpoint](session-file.md#checkpoint), even if its files
contain later data. With no complete boundary the command fails.

## Prices and time

Use exchange nanoseconds for prices, fills and order effects. A usable quote
has both a bid and an ask with `bid < ask`. Its midpoint is `(bid + ask) / 2`.
Look up quotes in exchange-time order. At equal times the last usable quote
in recording order wins. Skip unusable quotes. There is no price before the
first usable quote. The account processes every usable quote before any
tied fills and processes tied fills in session order.

Amounts use exact [session decimals](session-file.md#encoding-and-ordering).
Quantities are in base units, prices in USD per base unit and money in USD.
Times and durations are integer strings in nanoseconds. Ratios and basis
points are decimal strings rounded to six places, nearest with ties away
from zero. Counts and horizon lengths are JSON integers. Missing values,
including ratios with a zero denominator, are empty in CSV and `null` in JSON.

## `fills.csv`

One row per delivered fill in session order, UTF-8 with LF line endings.
The first 17 columns match [the table exporter](../research/session_tables.py).
Let `q` be the fill quantity, `p` its price, `s` +1 for a buy and −1 for
a sell, and `t` its exchange time.

| Columns in order | Value |
| --- | --- |
| `kind`, `seq`, `ts_local_ns`, `ts_exch_ns`, `instrument`, `cloid`, `variant`, `tid`, `oid`, `side`, `px`, `qty`, `liquidity`, `fee` | The [filled report](session-file.md#report) verbatim. |
| `position`, `cash`, `fees` | Running sums of `s × q`, `−s × p × q` and `fee` through this report in delivery order. |
| `notional` | `p × q`. |
| `order_ts_local_ns`, `order_ts_exch_ns` | Original place request time and acceptance effect time for this `cloid`. A modification retains both. |
| `mid_before` | Last usable midpoint **strictly before** `t`. This keeps a quote change at the fill out of the spread. |
| `spread` | `s × q × (mid_before − p)`, empty without `mid_before`. |
| `mid_<n>ms` | Last usable midpoint at or before `t + n × 1,000,000`. Empty beyond the recording boundary. A zero horizon includes tied quotes. |
| `net` | Account cash plus position times the current midpoint minus fees immediately after this fill in **exchange order**. Empty while inventory has no mark. Late fills can put this in a different order from the three running sums. |

## `metrics.json`

`identity` copies `driver`, `coin`, `strategy_name`, `strategy` and
`module_sha256` (null without a module) from `start`. `first_ns` is the
first decoded input's local time, null with no inputs. `last_ns` is the
inclusive stop or the exclusive checkpoint cutoff. `checkpoint_cutoff_ns`
gives that cutoff for an open session and is null for a sealed session.

`profit`, `activity` and `markouts` cover all fills. `buy` and `sell` each
report `profit.spread`, `profit.fees`, `activity.fills`, `activity.qty`,
`activity.turnover` and `markouts` for that side. Price movement, net profit
and net basis points depend on the account's combined inventory and appear
only at the account level.

| Group and field | Calculation |
| --- | --- |
| `profit.spread` | Sum of defined fill spreads. |
| `profit.price_move` | Sum of signed account position times each change in midpoint. For this attribution, add fills **before** the change at their timestamp. A fill without a prior quote contributes no spread. Its movement starts at its own price and runs to the first mark. With no mark at all, a flat account retains its trading cash. With open inventory, `price_move` and `net` are null until a mark exists. |
| `profit.fees` | Sum of fill fees. Rebates are negative. |
| `profit.net` | `spread + price_move − fees`. Excludes funding. |
| `activity.fills`, `activity.bought_qty`, `activity.sold_qty` | Number of fills and sums of `q` on the respective sides. Each side group gives its own sum as `qty`. |
| `activity.turnover`, `activity.net_bps` | Sum of notionals and `10,000 × net / turnover`. |
| `activity.max_drawdown` | Largest drop from a prior peak of defined account net, starting at zero, after every mark and fill. Account only. |
| `activity.max_abs_position` | Largest absolute account position after a fill, starting at zero. Account only. |
| `markouts` | Array in horizon order. Each entry gives `horizon_ms`, the count `fills` with a midpoint at that horizon, and `return_bps` = `10,000 × Σ(s × q × (mid_<n>ms − p)) / Σ(p × q)` over just those fills, before fees. |

Order life and delay distributions have `count`, `p50`, `p90` and `p99`.
For percentile `k`, take the observation at one-based rank
`ceil(k × count / 100)` in ascending order. Empty samples have null percentiles.

| Group and field | Calculation |
| --- | --- |
| `orders.placed`, `orders.accepted`, `orders.rejected` | Count `place` actions, count `accepted` reports and group `rejected` reports by reason. Absent reasons have count zero. |
| `orders.late_cancels` | Count `cancel_rejected` reports with reason `unknown_order`. |
| `orders.at_best_share` | Fraction of accepted orders priced at the same-side best or better. Use the last usable quote at or before effect and exclude acceptances without one. Count buys with `price ≥ bid` and sells with `price ≤ ask`, including orders inside the spread. |
| `orders.life_ns` | From acceptance to cancellation or exhaustion of the remaining quantity. A confirmed modification replaces the remaining quantity. Partial fills reduce it. Open orders have no completed lifetime. |
| `quoting.buy_share`, `quoting.sell_share`, `quoting.both_share` | Time with at least one live buy, sell or both divided by `last_ns − first_ns`. Count the union on each side from acceptance up to completion, or to `last_ns` for open orders. Use the intersection for both. |
| `delay.request_to_effect_ns` | Acceptance or rejection exchange time minus place request time, per answered placement. |
| `delay.effect_to_report_ns` | Delivery time minus exchange time, per report including fills. |
