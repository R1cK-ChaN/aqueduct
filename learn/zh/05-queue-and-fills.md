# 排队位置（queue position）和成交（fill）

学完这一课，你能算出一笔新来的订单有多少量能轮到某笔挂单（resting order），也能按模拟器（simulator）的成交规则判断录制里的一笔交易会让挂单成交多少。

## 两个卖方挂在同一价位

按**价格优先、时间优先**（price-time priority）撮合时，买方先和最低的卖价（ask）成交，卖方先和最高的买价（bid）成交。同一价位（price level）上，先挂的订单通常先有机会成交。看一笔订单的**排队位置**，就知道它前面还有谁。Hyperliquid 登记册写明了撮合顺序，也列出了**只挂单**（post-only）这类订单在优先级上的例外。这类订单原本是要留在簿上等成交的。[HL-6](../../docs/venues/hyperliquid.md#hl-6)、[HL-8](../../docs/venues/hyperliquid.md#hl-8)、[HL-9](../../docs/venues/hyperliquid.md#hl-9)

假设最优卖价是 101。另一个卖方已经在 101 挂了 2 个单位，我们也按这个价挂出 3 个单位。假设队列顺序不变。有个买方要买 4 个单位，先挂的卖方卖出 2 个，轮到我们时还要买 `4 − 2 = 2` 个。我们以 101 卖出 `min(3, 2) = 2` 个单位。这叫**部分成交**（partial fill）。我们的**未成交量**（open quantity）是 `3 − 2 = 1`，这一单位继续挂着。如果买方只买走排在前面的 2 个单位，能轮到我们的量就是 `2 − 2 = 0`。

## 在录制回测中应用成交规则

一条**公开成交记录**（print）记下的是市场上已经发生的一笔交易。当前模拟器要求对手方向的成交价**严格穿过挂单价**（strict trade-through）。买入成交价高于我们的卖价，或卖出成交价低于我们的买价，才符合条件。成交价恰好等于挂单价，我们的成交量就是零。模拟器把这笔公开成交的数量分给符合条件的挂单，每一份量只用一次，先按价格优先，再按时间优先。我们的每笔成交都按自己的挂单价计算。RFC 0007 中估算前方排队量、允许在挂单价上成交的模型，是为以后设计的。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)、[RFC 0007 D3](../../docs/rfc/0007-fill-models.md#d3-share-trade-through-volume-in-price-time-order)、[RFC 0007 D2](../../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price)、[HL-6](../../docs/venues/hyperliquid.md#hl-6)

现在回放两条虚构的公开成交记录。我们只有一笔卖单，在 101 挂着 3 个单位。两笔交易的交易所时间（exchange time）都晚于这笔卖单的生效时刻（effect time）。有人按 101 买入 4 个单位，我们的 3 个单位全都还挂着。后来有人按 102 买入 2 个单位，这个价穿过了我们的卖价，模型让我们以 101 卖出 `min(3, 2) = 2` 个单位，还剩 `3 − 2 = 1` 个单位。对于那笔按 101 买入的交易，要判断实际能不能轮到我们，得知道我们排在哪里。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)

## 自测

1. 买方愿意付 101，簿上有一笔先挂的卖单报 101，还有一笔后挂的卖单报 100。按价格优先、时间优先，哪笔先成交？
2. 在前面的队列例子里，如果买方刚好买走我们前面那 2 个单位，我们能卖出多少？
3. 回放里为什么买量较小的那笔交易反而让我们成交了？成交价是多少？

## 答案

1. 报 100 的卖单先成交。先比价格，同价才比挂单时间。
2. 零。排在前面的卖方满足了这笔买单的全部需求。
3. 按 102 买入，成交价严格穿过了 101。我们的 2 个单位按自己的挂单价 101 卖出。[RFC 0007 D3](../../docs/rfc/0007-fill-models.md#d3-share-trade-through-volume-in-price-time-order)
