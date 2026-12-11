# 第一次回放录制行情

学完这一课，你能回放一份录制（recording）、读懂运行摘要，还能跟踪一笔订单，从策略（strategy）决定下单一直看到它的最后一条回报（report）。

<a id="run-and-check-the-session"></a>

## 运行并核对会话

从仓库根目录开始，用仓库指定版本的工具链和已缓存的依赖构建发布版程序。构建会创建 `target/` 目录。

```bash
cargo build --release --offline -p hl-backtest
```

压缩仓库自带的录制。下面的命令会覆盖已有的压缩副本。

```bash
zstd -q -f -o target/learn-sample.hlrec.zst crates/hl-codec/tests/fixtures/hl_ws_pons_20261124.hlrec
```

**回测**（backtest）把录制好的行情事件交给策略处理。这里的 `FixedSpreadQuoter` 尽量同时挂一笔买单和一笔卖单，让两边报价与观察到的中间价（midpoint）各相隔一个固定的距离。半价差（half-spread）和价格用同一单位，数量以该币种为单位，两项延迟以毫秒计。挂单手续费（maker fee）的费率用**基点**（basis points，bps）表示。一个基点是万分之一。按一个基点计费，手续费占成交名义金额（notional）的 `0.01 / 100 = 0.0001`。用这些输入可以复现快速入门的例子。[快速入门](../../README.md#try-it) · [示例报价策略](../../crates/hl-strategy/src/fixed_spread.rs) · [运行参数](../../docs/usage.md#run-a-recording-backtest)

把单行 JSON 摘要存到一个文件里，把**会话**（session）存到另一个文件里。会话记录运行参数、策略决策和结束时的账户。会话文件要用还没用过的文件名。要重跑，先移走原来的会话文件。想保留上次的摘要，就把摘要也移走。回测开始前，shell 就会打开 `target/learn-base.json` 准备写入。如果会话文件已存在，回测会拒绝运行，标准输出（standard output）为空，摘要文件也就空了。压缩好的录制要留着核对会话。[写入和核对会话](../../docs/session-file.md#writing-and-checking) · [回测输出](../../crates/hl-backtest/src/main.rs)

```bash
target/release/hl-backtest run \
  --coin PONS --half-spread 0.00002 --qty 500 \
  --order-latency-ms 400 --report-latency-ms 250 --maker-fee-bps 1.5 \
  --session-out target/learn-session.jsonl target/learn-sample.hlrec.zst \
  > target/learn-base.json
```

用同一个程序核对会话。它先核对构建标识（build identity）和录制文件的哈希值（hash），再重新生成决策，按顺序逐行比较。[回放比对，RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)

```bash
target/release/hl-backtest run --check-session target/learn-session.jsonl
```

```text
session matches (202 rows)
```

<a id="read-the-summary"></a>

## 读运行摘要

把顶层字段逐行打印出来。回测还会向标准错误（standard error）写诊断信息。下面的值取自保存下来的标准输出。

```bash
python3 -I - <<'PY'
import json

with open("target/learn-base.json") as summary:
    for name, value in json.load(summary).items():
        print(name, json.dumps(value))
PY
```

```text
coin "PONS"
network "mainnet"
files 1
half_spread "0.00002"
qty "500"
order_latency_ms 400
report_latency_ms 250
maker_fee_bps "1.5"
min_notional "10"
fill_model "strict_trade_through"
first_ts_local_ms 1795489762954
last_ts_local_ms 1795489820613
events {"bbo": 259, "l2_snapshots": 1, "l2_diffs": 107, "trades_live": 12, "feed_gaps": 1}
skipped {"trades_replayed": 30, "decode_errors": 0, "rounded_values": 0, "truncated_files": 0}
gaps {"disconnected": 0, "shutdown": 1, "dropped": 0, "process_change": 0, "truncated": 0, "l2_decode_error": 0}
time {"negative_latency": 0, "local_time_raised": 0, "exchange_time_out_of_order": 3, "process_clock_raised": 380, "process_clock_max_raise_ns": 180}
actions {"cancel": 0, "cancel_all": 1, "modify": 94, "place": 4}
reports {"accepted": 4, "cancel_rejected": 0, "canceled": 0, "filled": 4, "modified": 89, "modify_rejected": 3, "rejected": 0, "rejections_by_reason": {"below_min_notional": 0, "duplicate_client_order_id": 0, "invalid_order": 0, "unknown_order": 1, "unsupported": 0, "would_cross": 2}}
fills {"count": 4, "bought_qty": "810", "sold_qty": "812"}
open_orders_at_end 2
late_print_misses {"trades": 0, "qty": "0"}
book {"snapshots": 1, "snapshots_rejected": 0, "diffs_applied": 107, "diffs_stale": 0, "diffs_unsynced": 0, "diffs_rejected": 0, "gap_desyncs": 1}
pending_at_end {"actions": 3, "reports": 0, "timers": 0}
report_wait_ns {"action": {"count": 96, "delayed": 96, "p50": 232372934, "p90": 562327616, "p99": 964873904, "max": 964873904}, "fill": {"count": 4, "delayed": 4, "p50": 128011639, "p90": 169561578, "p99": 169561578, "max": 169561578}}
pnl {"excluded": ["funding"], "position": "-2", "mark_px": "0.090264", "mark_ts_exch_ms": 1795489820035, "notional": "146.26412", "fees": "0.0219396", "gross": "0.031552", "net": "0.0096124", "max_abs_position": "500", "min_net": "-0.00350441", "min_net_ts_exch_ms": 1795489777576}
```

| 字段或字段组 | 怎么读 |
| --- | --- |
| `coin` 到 `fill_model` | 依次给出输入的市场、网络、文件数和运行参数。`min_notional` 是新单的最低名义金额（minimum notional）。`fill_model` 说明模拟器按什么规则成交：默认只有成交价严格穿过挂单价才算成交。这次没有提供按日期生效的规则文件，所以没有检查价格和数量是否落在各自允许的档位上。[运行参数](../../docs/usage.md#run-a-recording-backtest) · [按日期生效的规则，RFC 0009 D7](../../docs/rfc/0009-instrument-identity.md#d7-supply-dated-rules-to-backtest-and-paper-runs) |
| `first_ts_local_ms`、`last_ts_local_ms` | 第一条和最后一条输入的送达时间相差 `1795489820613 − 1795489762954 = 57659` 毫秒（57.659 秒）。[摘要字段](../../crates/hl-backtest/src/summary.rs) · [本地时间，RFC 0008 D4](../../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |
| `events`、`skipped`、`gaps` | 看纳入回测的最优买卖价更新（BBO）、L2 快照和增量、实时成交和行情缺口（feed gap）各有多少，也看哪些输入被排除。这里有 30 笔成交属于订阅开始时发来的历史成交（subscription history）。`skipped.rounded_values` 统计解码时有多少个价格或数量被舍入到最近的格点。唯一的缺口标记的是停机。其余缺口分别统计断线、丢数据、进程更换和录制被截断。`gaps.l2_decode_error` 统计因解码失败而导致盘口清空的 L2 帧数。[哪些事件计入回测，RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [缺口边界，RFC 0008 D7](../../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries) · [录到的订阅历史，HL-81](../../docs/venues/hyperliquid.md#hl-81) · [舍入计数](../../docs/usage.md#run-a-recording-backtest) · [解码失败造成的缺口](../../docs/session-file.md#gap) |
| `time` | 延迟为负，说明录制时系统时钟记下的接收时间早于交易所时间（exchange time）。同一币种的事件到达时，如果它的交易所时间早于此前见过的最晚交易所时间，就计入 `exchange_time_out_of_order`。先看按进程时钟上调本地时间戳的次数和最大幅度，再看为保持本地接收顺序又上调了多少次。[录制文件读取器](../../crates/hl-run/src/recording.rs) · [接收顺序，RFC 0008 D1](../../docs/rfc/0008-paper-trading.md#d1-use-the-same-evidence-in-both-drivers) · [时间下限，RFC 0008 D4](../../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |
| `actions`、`reports`、`fills` | 指令（action）是策略发出的请求，回报是策略收到的结果。下单（placement）和改单（modify）都可能被拒。`rejections_by_reason` 按原因细分这些拒单。`fills` 给出成交回报（fill report）条数和买卖各自的成交量。[会话中的指令](../../docs/session-file.md#action) · [会话中的回报](../../docs/session-file.md#report) · [订单回报和成交回报，RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| `open_orders_at_end`、`pending_at_end` | 回放截止时刻（inclusive stop）到期的事项也计入本次回放。对照这两个字段，前一项统计此时策略本地表里的订单，后一项统计仍待处理的事项。本例中，三条指令还在等行情确认结果。结果已定但尚未送达的回报和稍后才到期的定时器（timer）分别计数。[会话结束行](../../docs/session-file.md#end) · [停止规则，RFC 0008 D7](../../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries) |
| `late_print_misses` | 统计迟到的公开成交中，有多少笔本来可能与旧版订单成交，涉及多少数量。这些漏算的成交不记入账本（ledger）。[迟到的公开成交，RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| `book` | 模拟器用这个快照和 107 个增量重建可见盘口（visible book）。每个增量都应用成功，停机缺口让盘口失去同步。如果出现过期、未同步或被拒绝的输入，说明深度数据有缺口或损坏。盘口暂时还不影响订单校验和成交。[盘口计数](../../docs/usage.md#run-a-recording-backtest) · [排队位置，RFC 0007 D2](../../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price) |
| `report_wait_ns` | 指令回报和成交回报分开统计。各看回报总数、有多少条比配置的延迟等得更久，以及多等了多少纳秒。计算百分位数（percentile）时，额外等待时间为零的回报也算在内。p50 字段是按最近秩法取的中位数。一组里没有回报时，百分位数和最大值都是 null。[等待时间字段](../../docs/usage.md#run-a-recording-backtest) · [百分位数算法](../../crates/hl-backtest/src/summary.rs) · [接收时间下限，RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| `pnl` | 账户给出期末持仓（position）、最后一个可用的中间价及其交易所时间、成交名义金额、手续费（fee）、毛利润（gross profit）和净利润（net profit）。还给出持仓绝对值的最大值和净利润的最低值。如果最低值小于零，同时记录首次达到它的时间。这里的净利润不含资金费（funding）。[账户字段](../../docs/usage.md#run-a-recording-backtest) · [估值，RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |

比如，纳入回测的输入共有 `259 + 1 + 107 + 12 + 1 = 380` 条。用买入量减去卖出量，算出的期末持仓是 `810 − 812 = −2`，和账户里记的一致。

## 每次只改一个参数

把同一份文件再回放四遍。前两行只改半价差，后两行各把一项延迟设为零。shell 会把每一行的 JSON 摘要存到单独的文件里。

```bash
while read -r name half_spread order_ms report_ms
do
  target/release/hl-backtest run \
    --coin PONS --half-spread "$half_spread" --qty 500 \
    --order-latency-ms "$order_ms" --report-latency-ms "$report_ms" \
    --maker-fee-bps 1.5 target/learn-sample.hlrec.zst > "target/learn-$name.json"
done <<'RUNS'
narrow 0.00001 400 250
wide   0.00004 400 250
order  0.00002   0 250
report 0.00002 400   0
RUNS
```

把几项统计并排看。拒单原因 `would_cross` 表示在模型里，这笔只挂单（post-only）一到达就会与对手盘成交。[是否会立即成交的检查，RFC 0007 D8](../../docs/rfc/0007-fill-models.md#d8-walk-visible-depth-for-our-ioc-and-marketable-gtc-orders) · [交易所的只挂单规则，HL-15](../../docs/venues/hyperliquid.md#hl-15)

```bash
python3 -I - <<'PY'
import json

print("run half_spread order_ms report_ms modifies would_cross action_p50_ns")
for name in ("base", "narrow", "wide", "order", "report"):
    with open(f"target/learn-{name}.json") as summary:
        run = json.load(summary)
    print(name, run["half_spread"], run["order_latency_ms"], run["report_latency_ms"],
          run["actions"]["modify"], run["reports"]["rejections_by_reason"]["would_cross"],
          run["report_wait_ns"]["action"]["p50"])
PY
```

```text
run half_spread order_ms report_ms modifies would_cross action_p50_ns
base 0.00002 400 250 94 2 232372934
narrow 0.00001 400 250 94 4 232372934
wide 0.00004 400 250 94 0 221062602
order 0.00002 0 250 148 2 240237978
report 0.00002 400 0 94 2 482372934
```

把每行都和 `base` 比。`order` 行改变了请求能生效的时间。`report` 行里，计算额外等待时用的应送达时间提早了。哪怕配置的延迟是零，回报仍可能要等到有行情能确认结果才送达。[时间规则，RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)

快速入门用单一市场的 60 秒录制核对回放。这段录制太短，无法据此判断策略表现。[快速入门](../../README.md#try-it)

## 跟踪一笔订单

会话文件用**逐行 JSON**（JSON Lines），每行一个对象。`start` 行记录运行参数，`end` 行记录结束时的账户。取第一笔下单的客户端订单标识（client order ID，`cloid`），就能用它找出这笔订单的全部指令和回报。`seq` 字段给整个会话里的事件编号，所以同一笔订单的行不一定连在一起。[会话行的顺序](../../docs/session-file.md#encoding-and-ordering) · [会话内容，RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run)

```bash
python3 -I - <<'PY'
import json

with open("target/learn-session.jsonl") as session:
    rows = [json.loads(line) for line in session]
order = next(row["cloid"] for row in rows if row.get("variant") == "place")
print("cloid", order)
print("seq kind variant price size reason")
for row in rows:
    if row.get("cloid") == order:
        print(row["seq"], row["kind"], row["variant"], row.get("px", "-"),
              row.get("qty", "-"), row.get("reason", "-"))
PY
```

```text
cloid 0x0101341401a20b878ee9000000000000
seq kind variant price size reason
0 action place 0.090023 500 -
2 report accepted - - -
4 action modify 0.090053 500 -
6 report modified 0.090053 500 -
8 action modify 0.0900535 500 -
10 report modified 0.0900535 500 -
12 action modify 0.0900655 500 -
14 report modified 0.0900655 500 -
16 action modify 0.0901485 500 -
18 report modified 0.0901485 500 -
20 action modify 0.090156 500 -
22 report filled 0.0901485 500 -
24 report modify_rejected - - unknown_order
```

第 0 行发出买单，第 2 行确认已接单。每条 `modify` 提出一个新价格，`modified` 确认改价成功。第 18 行确认买价为 0.0901485。第 20 行又请求改价，第 22 行的回报却显示，全部 500 个单位都按上次确认的价格成交。这个标识的最后一条回报在第 24 行。等模拟器处理这次改价请求时，已经没有可改的挂单了。在完整回报里，`oid` 标识模拟订单，`tid` 标识它的一笔成交。[回报字段](../../docs/session-file.md#report) · [接收行情和确认结果，RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)

## 自测

1. 看哪两项计数，能知道为什么那 30 笔历史成交没计入回测的输入？
2. 第 22 行之后，第 0 行的买单还剩多少？跟踪到哪条回报就结束了？
3. 参数对照表里哪两行只有回报延迟（report latency）不同？为什么回报延迟为零，还可能要多等？
4. 会话核对验证了用这份录制能复现什么？

## 答案

1. `skipped.trades_replayed` 单独统计那 30 笔历史成交。`events.trades_live` 统计纳入回测的 12 笔实时成交。[哪些事件计入回测，RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)
2. 买单还剩 `500 − 500 = 0` 个单位。第 24 行以 `unknown_order` 拒绝了那笔还在等结果的改单。
3. 比较 `base` 和 `report`。回报要送达，还得等到能确认结果的事件抵达。[回报送达，RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)
4. 这次核对用同一构建版本、同样的参数和录制，复现了直到会话结束时的各项决策和账户结果。[回放比对，RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)
