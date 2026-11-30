# 用录制行情学做市
[English](../README.md)

做市者（maker）按自己的买价成交时，付出现金，手里就有了持仓（position）。这笔持仓赚了多少，要看接下来的价格和下一次交易。这组课程按这个顺序，从两笔成交（fill）的例子讲到 Aqueduct 生成的订单回报（order report），写给能读懂代码、刚接触做市的读者。

## 阅读顺序

1. [做市者做什么](01-what-a-maker-does.md)讲一笔报价（quote）的买卖两边。
2. [一笔往返交易](02-one-round-trip.md)分别算出两种平仓情形下的现金、持仓和手续费。
3. [逆向选择](03-adverse-selection.md)把做市者挂出的全部买单与其中成交的买单作比较。
4. [价格和数量](04-prices-and-sizes.md)跟踪一笔没有报在有效价位上的买单。
5. [排队位置和成交](05-queue-and-fills.md)算一笔交易有多少量能轮到正在排队的订单。
6. [事件的时间戳](06-time.md)把一条报价、一次决策和两条回报放在同一条时间线上。
7. [第一次回放录制行情](07-first-run.md)回放自带的样本，把一笔订单追到最后一条回报。
8. [回测会在哪些地方误导人](08-how-a-backtest-misleads.md)逐条说明用什么证据可以检验模型的假设。
9. [从回测到模拟盘](09-from-backtest-to-paper.md)跟踪策略收到实时行情时作出的一次决策。

[术语表](glossary.md)把每个词连到介绍它的课程。每课末尾都有自测题，答案就在题目下面。

## 运行示例

各课算例的价格、时间和数量都是虚构的。第 7 课用的是快速入门里单一市场的 60 秒录制。回放中第一条输入和最后一条输入相隔 57.564 秒。这次运行演示怎样核对会话（session）。这段录制太短，无法据此判断策略表现。[快速入门](../../README.md#try-it) · [运行摘要](07-first-run.md#read-the-summary)

在 Linux 上从仓库根目录开始，需要仓库指定版本的 Rust 工具链、已缓存的 Cargo 依赖、`zstd`、GNU Coreutils 和 Python 3。按顺序运行第 7 课的 shell 命令，从构建发布版程序开始。所有命令都在同一目录下运行，这样录制、摘要和会话文件的路径才能对应。重跑时，只有会话文件需要换用还没用过的输出文件名。[首次运行的命令](07-first-run.md#run-and-check-the-session) · [会话工具](../../docs/usage.md#run-a-recording-backtest)
