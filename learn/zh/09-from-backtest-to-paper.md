# 从回测（backtest）到模拟盘（paper trading）

学完这一课，你能用一次模拟盘会话（session）核对程序的决策，也能分清哪些问题要有真实订单才能回答。

## 接上实时行情后有什么变化

回测时，程序读取保存好的录制。跑**模拟盘**时，运行策略的进程实时接收公开行情。每条消息是一**帧**（frame）。接纳一帧（admission of a frame），就是把它纳入按顺序处理的输入。进程把这些帧存下来，也用这同一串帧驱动模拟器（simulator）。订单发给模拟器，市场输入来自公开行情，会话文件里记的是策略发出的指令（action）和模拟器的回报（report）。[RFC 0008 D5](../../docs/rfc/0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live)、[RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run)、[HL-41](../../docs/venues/hyperliquid.md#hl-41)

这样能看出策略回调（callback）是不是太慢，也能发现这个进程自己的连接有没有丢数据或断线。**回调**是宿主程序（host）把事件交给策略时调用的那段策略代码。收到行情缺口（feed gap）通知时，示例报价策略会请求撤单（cancel）。如果一直没有新行情，撤单就可能一直等着。等行情恢复时，原先的报价可能还挂在模拟器里。[RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run)、[RFC 0008 D7](../../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries)

## 测量一次回调

假设用同一个单调时钟（monotonic clock）计时。到 80 ms 时，进程收到一条行情更新，对应的回调在 87 ms 时开始，90 ms 时结束。**回调等待时间**（lag）是 `87 − 80 = 7` ms，**回调耗时**（duration）是 `90 − 87 = 3` ms。如果这一分钟里只有这一次行情回调，该分钟的诊断行（diagnostic）就会记下最大等待时间 `7 × 1,000,000 = 7,000,000` ns 和最大耗时 `3 × 1,000,000 = 3,000,000` ns。在策略的时间线上，指令的时间戳仍取事件的逻辑送达时间。[会话诊断](../../docs/session-file.md#diagnostic)、[RFC 0008 D3](../../docs/rfc/0008-paper-trading.md#d3-give-the-live-loop-a-deterministic-order-of-work)、[RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run)

会话封存（sealed session）后，离线核对程序先验证构建标识（build identity）和各份录制文件的哈希值（hash），再用这些文件和保存的参数，按原顺序重新生成每条指令、回报、行情缺口和定时器（timer）记录。它还会核对期末账户，以及到回放截止时刻仍待处理的事项。计时诊断反映的是采集这些数据的进程当时的运行情况，核对时不比较这些数值。即使两边的期末现金相同，从第一条不一致的决策也可能看出会话为什么没对上。[会话核对](../../docs/session-file.md#writing-and-checking)、[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)

## 真实订单能提供什么证据

模拟盘的成交（fill）反映的是它和回测共用的模拟器算出的结果。测试网（testnet）会话可以检验签名和发送订单的流程。在称为 **L0** 的首个小规模实盘阶段，从一笔真实订单可以看到它是被接受还是被拒、账户何时收到每条私有回报（private report），有成交时还可以看到成交情况和手续费（fee）。按客户端订单标识（client order ID）把实盘订单和回放订单配起来，就能比较成交量、各步用时，以及撤单有没有赶在交易之前生效。当时如果换一个报价，那名交易者会怎么做，仍然无从得知。[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)、[RFC 0007 D11](../../docs/rfc/0007-fill-models.md#d11-calibrate-the-fill-settings-against-the-first-live-stage)

## 自测

1. 根据前面三个回调时间戳，输入等了多久才得到处理？策略处理它又花了多久？
2. 回放时，这次回调耗时 2 ms。封存的会话还能核对一致吗？
3. 模拟盘的撤单还在等结果，行情连接就断了。这时缺少什么证据？
4. 要看实盘撤单有没有赶在一笔交易之前生效，能用什么记录？

## 答案

1. 输入等了 `87 − 80 = 7` ms，策略执行了 `90 − 87 = 3` ms。
2. 能。2 ms 是这一次执行花的时间。核对程序直接比较重新生成的决策、回报和账户结果，不受这个测量值的影响。[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)
3. 模拟器要收到一条符合条件的行情事件，它的交易所时间（exchange time）还要晚于撤单的生效时刻（effect time）。单凭断线确认不了撤单结果。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)
4. 用账户自己的订单和成交回报，按客户端订单标识找到对应的撤单请求，再与市场行情录制比对。[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)
