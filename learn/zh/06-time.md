# 事件的时间戳

学完这一课，你能分清策略什么时候看到报价（quote）、订单什么时候能生效，以及策略最早什么时候能知道结果。

## 事件发生和到达的时间

**事件**（event）是交给策略处理的一条输入，比如最优买卖价（best bid and offer，BBO）变了，或者策略收到了自己订单的回报（report）。

交易所（venue）按批次（batch）处理订单簿指令（action）。一个**区块**（block）包含多个批次。这里的公开成交和最优买卖价更新都用所在区块的时间作为**交易所时间**（exchange time，`ts_exch`）。[区块，HL-1](../../docs/venues/hyperliquid.md#hl-1) · [公开行情的时间戳，HL-95](../../docs/venues/hyperliquid.md#hl-95)

行情更新的**逻辑接收时间**（logical receipt time）记在 `ts_local` 里，表示这条输入在策略时间线上所处的时刻。回测（backtest）按接收顺序（receipt order）把行情更新交给策略。后到的更新可能说的是更早的行情。策略要等这条更新到了，才能据此行动。[RFC 0006 D1](../../docs/rfc/0006-event-and-time-model.md#d1-admit-market-events-on-receipt-and-keep-both-timestamps)、[RFC 0008 D1](../../docs/rfc/0008-paper-trading.md#d1-use-the-same-evidence-in-both-drivers)

测**行情延迟**（market-data latency），用录制器的系统时钟（wall clock）记下的原始接收时间减去交易所时间。安排事件时，录制文件读取器（reader）还用单调时钟（monotonic clock）测量进程启动后经过的时长，再把这段时长加到启动时的系统时间上。对每条行情事件，读取器从这个结果、原始接收时间、交易所时间和上一条输入的逻辑接收时间（如果有）中取最晚的一个。这样，即使系统时钟回拨，事件仍按录制顺序处理。这些时钟字段的单位是纳秒（nanosecond，ns），一毫秒（millisecond，ms）等于一百万纳秒。[RFC 0006 D4](../../docs/rfc/0006-event-and-time-model.md#d4-model-market-data-order-and-report-latency-separately)、[RFC 0008 D4](../../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines)

**订单延迟**（order latency）是配置的时长，从策略作出决策算到订单在模型中生效。模型要确认结果，得先收到所选币种的一条 BBO 更新或一笔符合条件的实时成交，而且它的交易所时间要严格晚于指令的生效时刻（effect time）。**回报延迟**（report latency）另算，从生效算到该发回报。真正送达还要等确认结果的行情到达，也要等同一订单上更早的回报送达。因此，策略最早能在什么时候知道结果，受到行情接收时间的限制。[RFC 0006 D4](../../docs/rfc/0006-event-and-time-model.md#d4-model-market-data-order-and-report-latency-separately)、[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)

## 一笔买单要等哪条行情

下面都从同一个起点算，以毫秒计。假设这里系统时钟的原始接收时间和逻辑接收时间相同。订单延迟为 10 ms，回报延迟为 5 ms。策略只提交一笔订单。

| 交易所时间 | 本地接收时间 | 收到的输入和处理结果 |
| ---: | ---: | --- |
| 100 | 120 | BBO 买价 99、卖价 101。策略按 99 提交买单（bid），买 2 个单位。此时报价已经是 `120 − 100 = 20` ms 前的了。 |
| 130 | 140 | 最优买价变为 100，卖价仍是 101。买单在模型里的生效时刻是 `120 + 10 = 130`。交易所时间恰好等于生效时刻，所以买单还要等。 |
| 135 | 150 | 收到一笔按 98 卖出 1 个单位的成交。它的交易所时间晚于 130，我们报的买价 99 又低于卖价 101。买单通过只挂单（post-only）检查，获准挂单，生效时刻为 130。这笔卖出成交穿过 99，使我们的买单按 99 成交 `min(2, 1) = 1` 个单位，成交的生效时刻为 135。 |

买单在模型中生效时，所依据的行情已经是 `130 − 100 = 30` ms 前的了。接单确认（acknowledgement）的应送达时间是 `max(130 + 5, 150) = 150`。成交回报（fill report）的应送达时间是 `max(135 + 5, 150, 150) = 150`，其中也算上了前一条回报的时间。在 150 这一刻，策略先处理市场成交，再处理接单确认，最后处理成交回报。到这时它才知道买单还剩 `2 − 1 = 1` 个单位没有成交。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)、[RFC 0008 D3](../../docs/rfc/0008-paper-trading.md#d3-give-the-live-loop-a-deterministic-order-of-work)、[HL-6](../../docs/venues/hyperliquid.md#hl-6)

## 自测

1. 策略提交买单时，第一条 BBO 已经是多久前的行情？
2. 第二条 BBO 在 140 到达，为什么买单还要等？
3. 会话（session）里的成交回报会记下哪两个时间？
4. 如果输入相同，把回报延迟设为 20 ms，成交回报应该什么时候送达？

## 答案

1. `120 − 100 = 20` ms。策略在接收时才看到这条 BBO。
2. 它的交易所时间是 130，和买单的生效时刻相等。要确认结果，交易所时间得严格晚于生效时刻。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)
3. 交易所侧的成交生效时刻是 135，本地送达时刻是 150。这里都用毫秒，会话里存的是换算后的纳秒数。[会话中的回报](../../docs/session-file.md#report)、[RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run)
4. 接单确认应在 `max(130 + 20, 150) = 150` 送达，成交回报应在 `max(135 + 20, 150, 150) = 155` ms 送达。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)
