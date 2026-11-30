# 回测（backtest）会在哪些地方误导人

学完这一课，拿到一笔模拟成交（fill），你能指出哪条假设可能改变这笔成交，以及用什么实际记录来检验那条假设。

仓库自带的录制只有一个市场的一分钟行情，能检验回放（replay）流程，靠这几笔成交判断不了策略表现。一次模拟盘（paper trading）会话（session）和它的回放，即使每笔订单都对得上，也可能算错做市者（maker）的成交。两者用的是同一个模拟交易所（simulated venue）。RFC 检验交易所模型的办法是取一次小规模实盘中账户自己的订单，按客户端订单标识（client order ID，`cloid`）逐笔找到回放中的对应订单。再对照同一时段的公开行情录制，按顺序比较为每笔订单发出的指令（action）和收到的回报（report）。[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) · [RFC 0007 D11](../../docs/rfc/0007-fill-models.md#d11-calibrate-the-fill-settings-against-the-first-live-stage)

## 当前回测的局限

### 成交价恰好等于挂单价

一条公开成交记录（print）有成交价和成交量。模拟买单（bid）挂在簿上，要有卖出成交价严格低于挂单价才算成交。如果恰好按挂单价卖出，哪怕前方排队量（quantity ahead）可能已经用尽，模拟买单的成交量也是零。卖出成交价穿过买价时，买单可以部分成交（partial fill）。符合条件的订单共分这笔公开成交的数量。比较实盘与回放在同一价格上的部分成交时，也要计入只有一边发生的成交。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0007 D2](../../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price) · [HL-6](../../docs/venues/hyperliquid.md#hl-6) · [HL-90](../../docs/venues/hyperliquid.md#hl-90)

假设我们以 100 挂单买 3 个单位，前面排着 2 个单位。有人按 100 卖出 4 个单位。如果队列顺序不变，前 2 个单位先由前面的买单买走。我们买到 min(3, 4 − 2) = 2 个单位，买单还剩 3 − 2 = 1 个单位。按严格穿过挂单价（strict trade-through）的规则，成交量是 0。如果稍后的中间价（midpoint）为 98，不计手续费（fee），这两个单位相对买入成本的盈亏是 2 × (98 − 100) = −4。漏掉这笔成交，按中间价算的盈亏就高估了 0 − (−4) = 4。如果成交后价格上涨，偏差方向就会反过来。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0007 D2](../../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price)

### 撤单或改单与成交在同一区块

撤单（cancel）如果赶在交易之前生效，就可能避开这笔成交。改单（modify）如果赶在前面，交易就可能按新价格成交。当前模型要等到符合条件的事件（qualifying event）到达，且其交易所时间（exchange time）严格晚于待处理指令（pending action）的生效时刻（effect time），才能确认指令的结果。同一区块（block）内，这条规则可能把先后判反。在拟议的区块模型中，如果不知道各批次（batch）的处理顺序，就试两种极端情况，分别让历史吃单方（taker）先成交，或让我们的指令先生效。每逢这种先后之争（race），都用账户实际收到的结果和两种情形比，包括原订单只成交了一部分的情况。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0007 D3](../../docs/rfc/0007-fill-models.md#d3-share-trade-through-volume-in-price-time-order) · [RFC 0006 D3](../../docs/rfc/0006-event-and-time-model.md#d3-use-blocks-in-the-later-execution-model) · [HL-3](../../docs/venues/hyperliquid.md#hl-3)

### 订单改了，公开成交才到

迟到的公开成交可能穿过模拟器（simulator）已经撤掉或换掉的价格。模拟器把原本符合条件却漏过的成交笔数和数量记在 `late_print_misses`，账本（ledger）不变。如果当时是因为价格下跌才撤掉买单，漏记一次买入就可能掩盖一笔亏损。只看笔数，算不出金额。把账户在旧版订单上的实际成交、迟到的公开成交和随后的中间价放在一起比较。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)

### 每次发出指令到生效的延迟都相同

回放把每条指令的发送时间加上配置的订单延迟（order latency）。如果实盘撤单更慢，回放已经撤掉的买单在实盘中可能还会成交。如果实盘挂单更快，也可能接到回放漏掉的成交。用实盘订单测从发出指令到回报所记生效时刻的时长，再和配置的延迟比较。[RFC 0006 D4](../../docs/rfc/0006-event-and-time-model.md#d4-model-market-data-order-and-report-latency-separately) · [RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)

### 用公开行情确定私有回报的送达时间

配置的回报延迟（report latency）给出最早送达时间。确认结果的公开行情到得晚，回报也可能晚些送达。如果实盘账户先收到私有成交回报（private fill report），回放就可能按旧库存（inventory）多报一段时间的价。反过来，如果私有回报来得慢，实盘做市者就可能落在回放后面。对同一笔订单，比对生效时刻、私有回报的接收时间和公开行情的接收时间，并统计私有回报先到的频率。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)

### 策略作决策也要花时间

事件到达时，通过回调（callback）执行策略代码。策略的逻辑时钟把这段用时记为零。因此，如果实际决策很慢，模拟指令就可能比实盘发得早，让本来赶不上的撤单或换单来得及生效。把实测的回调耗时、等待回调的时长与实际发送时间对照。模拟盘会记录这两段时间。[RFC 0008 D3](../../docs/rfc/0008-paper-trading.md#d3-give-the-live-loop-a-deterministic-order-of-work) · [RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run)

### 行情中断时的订单

断线后策略会发出撤单请求。撤单还在等符合条件的行情时，模拟挂单可能仍在簿上，缓存的最优买卖价也可能还在用。行情缺口（feed gap）期间的实际成交可能看不到。实盘也可能在缺口期间就撤单成功，比回放更早撤掉报价。核对缺口前最后的订单、账户自己的成交和撤单回报，以及缺口后第一次确认的订单状态。[RFC 0008 D7](../../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries)

### 接单与拒单

回放按提供给模拟器的规则检查订单。缺少对手盘报价时，也可能通过只挂单（post-only）检查。没提供按日期生效的规则文件（dated rules），回放还会跳过对应的价格和数量检查。交易所会拒的订单，回放可能收下。反过来，市场价格已经移开，回放也可能按旧报价拒单。可以在测试网（testnet）上跑一遍出错时的处理流程。用正常实盘下单时的接单结果（admission）和拒单原因（rejection reason）对照回放，包括接近最低名义金额（minimum notional）的订单。登记册记有这个门槛附近哪些情况尚未确定。[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) · [RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0007 D10](../../docs/rfc/0007-fill-models.md#d10-validate-new-orders-at-arrival) · [RFC 0009 D7](../../docs/rfc/0009-instrument-identity.md#d7-supply-dated-rules-to-backtest-and-paper-runs) · [HL-15](../../docs/venues/hyperliquid.md#hl-15) · [HL-27](../../docs/venues/hyperliquid.md#hl-27)

### 只用一个挂单手续费率

每笔模拟成交都按配置的挂单手续费率（maker fee rate）计费。一笔成交的手续费比实际少算多少，模拟净利润（net profit）就会高出多少。多算则相反。用账户每笔成交上带正负号的手续费核对回放收取的费用，返佣（rebate）也要算进去。公开费率表没有写明每笔成交的手续费按什么规则舍入。[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) · [会话中的手续费](../../docs/session-file.md#report) · [HL-29](../../docs/venues/hyperliquid.md#hl-29) · [HL-30](../../docs/venues/hyperliquid.md#hl-30)

### 请求额度

模拟器没有设置请求额度（request budget）。实盘请求如果触及限额，回放就可能过早再次报价，或过于容易地撤掉旧价。统计请求密集时的发送次数、触及限额的响应数和未结订单数。把这些观测和账户额度、共用同一 IP 地址的请求放在一起比较。[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) · [HL-32](../../docs/venues/hyperliquid.md#hl-32) · [HL-33](../../docs/venues/hyperliquid.md#hl-33) · [HL-63](../../docs/venues/hyperliquid.md#hl-63)

### 报价本身会改变市场

回放插入一笔假设的报价后，仍然重放原来的公开成交。更高的买价可能吸引一个在录制中没有交易的卖方，也可能促使竞争对手抢在这笔买单前面。回放可能少算成交，也可能多算。对照实盘和回放中相同的发单指令，比较实际成交和回放成交，以及两边随后的价格。当时报了这个价，就看不到不报价时同一个卖方本会怎么做。[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) · [RFC 0007 D6](../../docs/rfc/0007-fill-models.md#d6-run-the-strategy-twice-for-fills-inside-the-spread)

## 拟议成交模型的局限

RFC 0007 提出两种用各价位挂单量（level 2，即 L2）来估算成交的办法。F0 对排队情况作保守假设。F1 估算撤掉的订单原先排在哪里。第三种设计 F2 跟踪单笔订单（level 4，即 L4），还要知道每笔订单插入队列的位置。这些是研究设计。快速入门用的仍是成交价必须严格穿过挂单价的规则。[RFC 0007 D1](../../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together) · [RFC 0008 D1](../../docs/rfc/0008-paper-trading.md#d1-use-the-same-evidence-in-both-drivers)

### 逐笔订单记录不完整

即使拿到每笔订单，也可能看不出它们的先后。如果把一笔新单错放到我们后面，就会把我们的成交算早。漏掉前面的一次撤单，则会算晚。要用 F2，应逐段核对是否有起始订单、各自的插入位置和后续变化，再用同时段观测到的订单和成交顺序核对重建的队列。[RFC 0007 D1](../../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together) · [插入位置，HL-119](../../docs/venues/hyperliquid.md#hl-119)

### 各用各的模拟账户

每个策略在每种预设下都有自己的模拟账户。给同一策略输入同样的行情，比对 F0 和 F1 下的成交，就能看出换一种预设会怎样改变结果。[RFC 0007 D1](../../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together)

### 加入盘口上看得见的队列

下单所在的区块结束时，拟议模型把盘口上同一价位的其他挂单量作为初始前方排队量。对于盘口上可见的价位，模型从下一个区块起才计入该价位的公开成交。从下单到区块末的这次观测，期间的成交可能漏算。如果把先前的公开成交再算一遍，又会把我们的排队位置算得太靠前。按发生顺序对照区块内的变动，核对订单的插入时间、前方排队量和账户自己的成交。[RFC 0007 D2](../../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price)

### 撤掉的单在前面还是后面

比较两次盘口深度（depth），只能看到净变化，中间加入的新单可能掩盖一笔撤单。如果把推算出的撤单都从队尾扣，前方排队量可能估得太多。如果撤掉的单实际都在后面，却把一部分从前方扣掉，就可能算早了成交。用逐笔订单的增减核对估算的前方排队量和下一笔实际成交。[RFC 0007 D2](../../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price) · [RFC 0007 D4](../../docs/rfc/0007-fill-models.md#d4-use-the-expected-queue-position-from-powerprob)

### 价位超出可见深度

某个价位看不见时，拟议模型暂时不更新它的队列估计。等它重新出现，再用当时显示的挂单量作为估计值的上限。如果前方有订单已经离开，后面又有新单加入，这个上限可能让做市者排得比实际更靠后。如果有订单插到了前面，又可能低估前方排队量。用这段时间覆盖更深价位的逐笔订单数据，找出哪些单离开、哪些单加入，以及下一笔交易和哪些单成交。[RFC 0007 D2](../../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price)

### 后来的订单插到前面

拟议模型付的优先费（priority fee）为零。一笔只挂单刚进队列时，模型会把随后不久加入的一部分订单排到它前面。这个比例设得太小，成交就会算早，设得太大就会算晚。按订单已挂多久和优先费多少，比较同一价位上新单实际插入的位置。即使有逐笔订单数据，也要有插入位置才能还原队列。[RFC 0007 D1](../../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together) · [RFC 0007 D5](../../docs/rfc/0007-fill-models.md#d5-allow-fee-paying-alo-orders-to-jump-the-queue) · [HL-8](../../docs/venues/hyperliquid.md#hl-8) · [HL-9](../../docs/venues/hyperliquid.md#hl-9) · [HL-119](../../docs/venues/hyperliquid.md#hl-119)

### 吃单方付费取得优先权

立即成交并撤销余量的订单（immediate-or-cancel，IOC）要求能马上成交的就成交，剩余部分撤掉。拟议模型不付优先费，也没有单独设置 IOC 付费优先权的参数。如果付费的吃单方在实盘中更早与挂单成交，回放却可能让我们的撤单赶在这笔交易之前生效。按订单类型和优先费比较发出的指令、手续费、区块内的处理顺序和成交。[RFC 0007 D5](../../docs/rfc/0007-fill-models.md#d5-allow-fee-paying-alo-orders-to-jump-the-queue) · [HL-10](../../docs/venues/hyperliquid.md#hl-10) · [HL-11](../../docs/venues/hyperliquid.md#hl-11) · [HL-16](../../docs/venues/hyperliquid.md#hl-16)

### 报在价差之内的订单怎样成交

对于报进价差（spread）、改善原有最优价的挂单，拟议模型跑两遍。第一遍，历史上符合条件的成交，只要成交价等于新报价或对吃单方更差，就分给这笔挂单。第二遍，只要这笔报价还优于历史最优价，就不让这些成交发生。如果交易者本会收手，第一遍就可能高估成交。第二遍则可能漏掉实盘会有的成交。用实际报在价差之内的订单结果分别核对两遍回放。每一遍都要自己作决策，因为成交不同，库存就不同。[RFC 0007 D1](../../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together) · [RFC 0007 D6](../../docs/rfc/0007-fill-models.md#d6-run-the-strategy-twice-for-fills-inside-the-spread)

### 改单后的排队优先级和订单标识

拟议队列模型在价格不变、只减少数量时保留排队优先级，改价或增加数量时则重新排队。该保留却重新排队，可能把成交算晚。该重新排队却保留位置，可能把成交算早。模型在改单失败后还保留原订单。如果实盘里的原订单已经不在，回放中仍挂着的数量就比实际多。对于改单后订单标识通常怎么变、失败后怎样处理，登记册还没有给出通则。对每一种改单，都比较费用相同的订单在改单前后的标识、未成交量和成交先后顺序。[RFC 0007 D7](../../docs/rfc/0007-fill-models.md#d7-reset-queue-priority-on-a-price-change-or-size-increase) · [HL-18](../../docs/venues/hyperliquid.md#hl-18) · [HL-19](../../docs/venues/hyperliquid.md#hl-19) · [HL-20](../../docs/venues/hyperliquid.md#hl-20) · [HL-21](../../docs/venues/hyperliquid.md#hl-21)

### 在可见价位上吃单

当前模型接受只挂单。[当前模拟器，RFC 0007](../../docs/rfc/0007-fill-models.md#rfc-0007-fill-models)

对于以后要支持的 IOC 和可立即成交的撤销前有效单（good-till-canceled，GTC），拟议模型让历史吃单方先成交，再逐档吃掉可见的剩余挂单量。区块结束后，它不再从盘口中扣除自己刚吃掉的量。实盘订单如果来得更早，或遇到更深的盘口，就可能成交更多或拿到更好的价格。下一块再次使用已被吃掉的流动性（liquidity），又可能高估后续成交。用账户自己的订单和随后的订单簿变化，核对逐档成交的顺序、数量和价格。[RFC 0007 D8](../../docs/rfc/0007-fill-models.md#d8-walk-visible-depth-for-our-ioc-and-marketable-gtc-orders) · [HL-17](../../docs/venues/hyperliquid.md#hl-17)

### 一跳价差（one-tick spread）的持续时间

价差只有一跳（tick）时，买价和卖价之间没有有效价位。做市者想挂在最优价，这时对排队的假设就会影响结果。如果行情更新集中在这些时段，按更新次数计算，就可能高估一跳价差占全天的时间比例。拟议的算法按每个有效价差持续的时间加权，遇到行情缺口就中断计时。用按日期生效的价格规则，比较价差为一跳的时长、买卖两边都能观察到报价的时长，以及缺数据的时长。[RFC 0007 D9](../../docs/rfc/0007-fill-models.md#d9-measure-the-time-an-instrument-spends-at-one-tick)

## 成交模型之外的费用和账户约束

### 资金费（funding）

回测报出的净利润是毛利润（gross profit）减去成交手续费。会话把资金费列在 `pnl.excluded` 里。与实盘账户比较净利润时，两边都要按不含资金费的金额来比。[RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) · [会话账本](../../docs/session-file.md#end)

### 保证金（margin）

成交模型不检查保证金。如果交易所因保证金不足而撤单，就在实盘撤单的那一刻查看回放里这笔订单还有多少量挂着。[RFC 0007 的范围](../../docs/rfc/0007-fill-models.md#implementation-work) · [HL-36](../../docs/venues/hyperliquid.md#hl-36)

### 强平（liquidation）

成交模型不模拟强平。即使账户自己没发撤单请求，交易所也可能因为强平撤掉订单。检查撤单之后有没有模拟成交。实盘订单已经不可能再接到这些成交。[RFC 0007 的范围](../../docs/rfc/0007-fill-models.md#implementation-work) · [HL-36](../../docs/venues/hyperliquid.md#hl-36)

## 自测

1. 在买价为 100 的例子里，如果队列顺序不变，我们能买到多少个单位？按严格穿过挂单价的规则又会成交多少？
2. 看哪些时间戳，能分清是订单生效慢还是回报送达慢？
3. 某个价位的挂单量变少了，却没有按这个价成交。要判断我们的排队位置有没有因此向前移，需要什么记录？
4. 为什么要关掉价差内的这些成交，让策略再跑一遍？

## 答案

1. 卖出的 4 个单位先满足前面的 2 个，轮到我们的是 min(3, 4 − 2) = 2 个单位。按严格穿过挂单价的规则，价格恰好相等时成交 0 个单位。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect)
2. 从发出指令算到回报所记的生效时刻，量出订单延迟。从这个生效时刻算到账户收到私有回报，量出回报延迟。再把私有回报和对应公开事件的接收时间配在一起，就能检验公开行情的接收时间是否给回报送达设了下限（public-evidence floor）。[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order)
3. 找出被移除的订单，看它们排在我们的前面还是后面。撤掉后面的单，前方排队量不变。[RFC 0007 D2](../../docs/rfc/0007-fill-models.md#d2-reconcile-displayed-quantity-with-trades-at-the-order-price)
4. 成交不同，库存就不同。第一遍后面的下单决策用的是那一遍的库存。第二遍要根据自己的成交重新作决策。[RFC 0007 D6](../../docs/rfc/0007-fill-models.md#d6-run-the-strategy-twice-for-fills-inside-the-spread)
