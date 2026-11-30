# 术语表

查这张表可以读懂一笔成交，弄清它在什么时候发生、账户又怎样随之变化。点术语就能回到对应的课程。

## A–F

| 术语 | 含义 |
| --- | --- |
| [接单确认（Acceptance (acknowledgement)）](06-time.md) | 确认订单已被接受的回报。一笔订单可以先被接受，稍后才有成交。[会话中的回报](../../docs/session-file.md#report) |
| [指令（Action）](04-prices-and-sizes.md) | 策略发出的下单、改单或撤单请求。[会话中的指令](../../docs/session-file.md#action) |
| [接纳行情帧（Admission of a frame）](09-from-backtest-to-paper.md) | 模拟盘进程把收到的一帧纳入按顺序录制和处理的行情流。[RFC 0008 D4](../../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |
| [接单（Admission of an order）](08-how-a-backtest-misleads.md) | 订单通过了接单所需的检查，比如做市报价通过只挂单检查。[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) |
| [逆向选择（Adverse selection）](03-adverse-selection.md) | 做市者的买单往往在价格下跌前成交，或卖单往往在价格上涨前成交。 |
| [卖单（Ask (offer)）](01-what-a-maker-does.md) | 报出卖价和卖出数量的订单。 |
| [回测、录制回放（Backtest (recording replay)）](07-first-run.md) | 把录下来的行情交给策略，重建策略在指定模型下会做什么。[RFC 0008 D5](../../docs/rfc/0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live) |
| [基点（Basis point (bp, bps)）](07-first-run.md) | 一个基点是万分之一。取某个金额的一个基点，就是把这个金额乘以 0.0001。 |
| [最优买卖价（Best bid and offer (BBO)）](01-what-a-maker-does.md) | 最优买价是买方报出的最高价，最优卖价是卖方报出的最低价。[HL-78](../../docs/venues/hyperliquid.md#hl-78) |
| [买单（Bid）](01-what-a-maker-does.md) | 报出买价和买入数量的订单。 |
| [区块和批次（Block and batch）](06-time.md) | 一起处理的一组订单簿指令称为一个批次。一个区块包含链上同一时点处理的各个批次。[HL-1](../../docs/venues/hyperliquid.md#hl-1) |
| [订单簿（Book (order book)）](01-what-a-maker-does.md) | 当前所有挂着等待成交的买单和卖单，按买卖方向和价格排列。 |
| [构建标识（Build identity）](07-first-run.md) | 包括构建这个程序所用的 Git 提交，以及构建时受版本控制的文件是否有改动的标记。核对会话时，程序把自己的构建标识与会话文件里的标识作比较。[会话核对](../../docs/session-file.md#writing-and-checking) · [RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) |
| [校准（Calibration）](08-how-a-backtest-misleads.md) | 用实际观测核对模型的估计，比如用账户的实际成交量检验模型算出的成交量。[RFC 0007 D11](../../docs/rfc/0007-fill-models.md#d11-calibrate-the-fill-settings-against-the-first-live-stage) |
| [回调（Callback）](08-how-a-backtest-misleads.md) | 宿主程序向策略交付事件时调用的那段策略代码。订单回报就是这类事件。 |
| [回调等待时间和回调耗时（Callback lag and duration）](09-from-backtest-to-paper.md) | 从进程接纳一条输入到回调开始，是等待时间。从回调开始到结束，是回调耗时。[会话诊断](../../docs/session-file.md#diagnostic) · [RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [撤单和全部撤单（Cancel and cancel-all）](07-first-run.md) | 撤单请求撤掉一笔订单。全部撤单请求撤掉指定范围内的所有订单。[会话中的指令](../../docs/session-file.md#action) |
| [交易现金（Cash (trading cash)）](02-one-round-trip.md) | 卖出收入减去买入支出，手续费另算。[会话中的账户](../../docs/session-file.md#end) |
| [客户端订单标识（Client order ID (cloid)）](07-first-run.md) | 策略给订单分配的标识。靠它可以把同一笔订单的下单、后续改单和回报串起来。[会话中的指令](../../docs/session-file.md#action) · [会话中的回报](../../docs/session-file.md#report) |
| [时间下限（Clock floor）](06-time.md) | 时间戳最早可以取到的值。以启动时刻为基准的单调时钟，为行情事件的本地送达时间设了一个下限。[RFC 0008 D4](../../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |
| [假设挂单的成交（Counterfactual fill）](08-how-a-backtest-misleads.md) | 拟议模型把这类成交算给一笔假设的挂单，前提是它的报价当时优于同侧的历史最优价。另一次回放排除这些成交，用来观察后续决策会怎样变化。[RFC 0007 D6](../../docs/rfc/0007-fill-models.md#d6-run-the-strategy-twice-for-fills-inside-the-spread) |
| [到达时即可吃单（Cross (would_cross)）](07-first-run.md) | 买单一到就能和已有卖单成交，或者卖单一到就能和已有买单成交，都属于这种情形。[HL-15](../../docs/venues/hyperliquid.md#hl-15) · [RFC 0007 D8](../../docs/rfc/0007-fill-models.md#d8-walk-visible-depth-for-our-ioc-and-marketable-gtc-orders) |
| [按日期生效的规则（Dated rules）](04-prices-and-sizes.md) | 每一版订单规则都写明从什么时候起适用。有了这些历史版本，回放就能用订单生效时的规则检查价格和数量。[RFC 0009 D7](../../docs/rfc/0009-instrument-identity.md#check-a-placement-or-modification-at-its-effect-time) |
| [小数位数和有效数字（Decimal places and significant figures）](04-prices-and-sizes.md) | 小数位数只数小数点右边的数字，整数价格可以不写小数位。有效数字从第一个非零数字数到精度所保留的最后一位。 |
| [盘口深度（Depth）](08-how-a-backtest-misleads.md) | 某个价格或一段价格范围内可以成交的数量。可见深度只包括观测时看得到的价位。 |
| [诊断数据（Diagnostic）](09-from-backtest-to-paper.md) | 进程运行时的测量结果，比如一分钟内最长的回调耗时。核对回放是否一致时，计时诊断不参与比较。[会话诊断](../../docs/session-file.md#diagnostic) · [RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) |
| [生效时刻（Effect time）](04-prices-and-sizes.md) | 模型在交易所时间线上给指令或成交定下的时刻。策略可能稍后才知道结果。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [符合条件的事件（Eligible event (qualifying event)）](06-time.md) | 这套单币种回放中，已经纳入的最优买卖价更新或实时成交，如果其交易所时间晚于先前某条指令的生效时刻，就可用来确认那条指令的结果。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [事件（Event）](06-time.md) | 交给策略处理的一条输入，比如价格变化或一条成交回报。 |
| [交易所时间（Exchange time (ts_exch)）](06-time.md) | 事件在交易所时间线上的时间戳。它可能早于策略在本地看到事件的时间。[HL-95](../../docs/venues/hyperliquid.md#hl-95) · [RFC 0006 D1](../../docs/rfc/0006-event-and-time-model.md#d1-admit-market-events-on-receipt-and-keep-both-timestamps) |
| [风险敞口（Exposure）](08-how-a-backtest-misleads.md) | 价格变化时要承担风险的数量，也包括挂单一旦成交会增加的库存。 |
| [三种成交模型（F0, F1 and F2）](08-how-a-backtest-misleads.md) | F0 和 F1 都是拟议的预设，都用盘口显示的挂单量和公开成交，区别是对队列变化和事件先后的假设不同。按设计，F2 会跟踪每笔订单的排队位置。[RFC 0007 D1](../../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together) |
| [手续费和返佣（Fee and rebate）](02-one-round-trip.md) | 手续费在成交时从账户扣除，返佣则记入账户。会话中扣费记为正数，返佣记为负数。[会话中的回报](../../docs/session-file.md#report) · [HL-29](../../docs/venues/hyperliquid.md#hl-29) |
| [行情缺口（Feed gap）](07-first-run.md) | 输入记录中断，比如连接断开或数据丢失。遇到缺口，先前的订单簿可能已经不能反映市场。[RFC 0008 D7](../../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries) |
| [成交（Fill）](01-what-a-maker-does.md) | 一笔订单的部分或全部数量完成了买卖。成交价和成交量说明双方按什么价买卖了多少。 |
| [成交标识和订单标识（Fill ID (tid) and order ID (oid)）](07-first-run.md) | 在会话回报里，oid 标识模拟订单，tid 标识一次成交。一笔订单可以分几次成交。[会话中的回报](../../docs/session-file.md#report) · [RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [成交回报（Fill report）](02-one-round-trip.md) | 记录成交的消息，说明买卖方向、成交价、成交量和手续费。[会话中的回报](../../docs/session-file.md#report) |
| [固定半价差报价策略（FixedSpreadQuoter）](07-first-run.md) | 示例策略尽量同时挂一笔买单和一笔卖单，各自按配置的数量报价，与中间价相隔配置的距离。[报价策略](../../crates/hl-strategy/src/fixed_spread.rs) · [RFC 0008 D1](../../docs/rfc/0008-paper-trading.md#d1-use-the-same-evidence-in-both-drivers) |
| [无持仓（Flat）](02-one-round-trip.md) | 净持仓量为零。 |
| [行情帧（Frame）](09-from-backtest-to-paper.md) | 从行情连接收到的一条消息。一帧公开成交消息可以含有多笔成交。[HL-82](../../docs/venues/hyperliquid.md#hl-82) |
| [资金费（Funding）](07-first-run.md) | 回测净利润不含资金费。摘要把它列在 `pnl.excluded` 里。[账户字段](../../docs/usage.md#run-a-recording-backtest) |

## G–O

| 术语 | 含义 |
| --- | --- |
| [可立即成交的撤销前有效单（Good-till-canceled (GTC), marketable）](08-how-a-backtest-misleads.md) | 这种 GTC 限价单一到达就能成交，剩余未成交的部分可以继续挂着。[HL-17](../../docs/venues/hyperliquid.md#hl-17) |
| [毛利润和净利润（Gross and net profit (PnL)）](02-one-round-trip.md) | 盈亏衡量账户价值的变化。课程里的毛利润是交易现金加上持仓的估值，再扣掉手续费就是净利润。[会话中的账户](../../docs/session-file.md#end) |
| [半价差（Half-spread）](01-what-a-maker-does.md) | 买价和卖价之间距离的一半。对称报价时，就是中间价到任意一边报价的距离。 |
| [哈希值（Hash）](07-first-run.md) | 根据文件的字节内容算出的摘要。会话核对程序重新计算各文件的哈希值，与记录的值比较。[会话核对](../../docs/session-file.md#writing-and-checking) · [RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) |
| [观察间隔（Horizon）](03-adverse-selection.md) | 从成交时刻算起，到测量成交后价格变动时经过的时长。 |
| [宿主程序（Host）](09-from-backtest-to-paper.md) | 程序中负责把事件交给策略、维护订单状态供策略读取的部分。[RFC 0008 D5](../../docs/rfc/0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live) |
| [立即成交并撤销余量（Immediate-or-cancel (IOC)）](08-how-a-backtest-misleads.md) | 指令要求在限价内能立即成交多少就成交多少，剩余部分撤掉。[HL-16](../../docs/venues/hyperliquid.md#hl-16) |
| [回放截止时刻（Inclusive stop）](07-first-run.md) | 一次完整回放涵盖的最后一个本地时刻。恰在这一刻到期的事项也要处理，更晚才到期的则保留为待处理状态。[RFC 0008 D7](../../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries) |
| [价差内报价（Inside-spread quote）](08-how-a-backtest-misleads.md) | 报在历史最优买价和卖价之间的挂单，改善了自己这一侧的报价。[RFC 0007 D6](../../docs/rfc/0007-fill-models.md#d6-run-the-strategy-twice-for-fills-inside-the-spread) |
| [交易品种和币种（Instrument and coin）](07-first-run.md) | 交易品种是所交易的资产或合约。回放录制时，用币种名称和网络选定交易品种。[RFC 0009 D1](../../docs/rfc/0009-instrument-identity.md#d1-derive-an-id-from-the-venue-and-the-exact-symbol) |
| [库存、持仓（Inventory (position)）](01-what-a-maker-does.md) | 持有的数量，用正负号区分方向。如果起初无持仓，它就等于买入量减去卖出量。 |
| [逐行 JSON（JSON Lines (JSONL)）](07-first-run.md) | 每行一个 JSON 对象的文本格式，读会话时可以逐行跟踪。 |
| [首个小规模实盘阶段（L0）](09-from-backtest-to-paper.md) | 在这个阶段，可以用真实订单核实私有回报的时间、成交和拒单情况。[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) · [RFC 0007 D11](../../docs/rfc/0007-fill-models.md#d11-calibrate-the-fill-settings-against-the-first-live-stage) |
| [迟到成交造成的漏算（Late print miss）](07-first-run.md) | 收到一条公开成交时，它穿过的挂单价已经失效。按模型，这笔交易原本可能与旧版订单成交。计数器把这笔交易和涉及的数量单独统计，和已记账的成交分开。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [账本（Ledger）](07-first-run.md) | 账户中记录现金、持仓和手续费的部分，可以据此计算盈亏。[会话中的账户](../../docs/session-file.md#end) |
| [价位（Level (price level)）](05-queue-and-fills.md) | 订单簿一侧的某一个价格。同一价位可以挂着多笔订单。 |
| [按价位汇总的行情和逐笔订单行情（Level 2 (L2) and level 4 (L4)）](08-how-a-backtest-misleads.md) | L2 按价格汇总盘口上显示的挂单量。拟议的 L4 模型跟踪单笔订单，需要各自插入队列的位置。[RFC 0007 D1](../../docs/rfc/0007-fill-models.md#d1-report-f0-and-f1-together) |
| [限价单（Limit order）](01-what-a-maker-does.md) | 规定买方最多肯付多少钱或卖方最少肯收多少钱的订单。 |
| [强平（Liquidation）](08-how-a-backtest-misleads.md) | 成交模型不模拟强平。登记册把强平列为交易所可能撤单的原因之一。[RFC 0007 的范围](../../docs/rfc/0007-fill-models.md#implementation-work) · [HL-36](../../docs/venues/hyperliquid.md#hl-36) |
| [流动性（Liquidity）](01-what-a-maker-does.md) | 别人可以立刻按某一价格成交的数量。做市者把单挂在簿上，就提供了流动性。 |
| [逻辑接收时间（Logical receipt time (ts_local)）](06-time.md) | 输入在策略时间线上的时刻。为保持录制顺序、满足时钟下限，这个时间可能比系统时钟记下的原始接收时间更晚。[RFC 0008 D4](../../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |
| [数量步长（Lot）](04-prices-and-sizes.md) | 订单数量可以增减的最小单位。 |
| [做市者（Maker）](01-what-a-maker-does.md) | 另一名交易者与簿上的挂单成交时，挂出这笔订单的一方就是做市者。做市者的成交手续费称为挂单手续费（maker fee）。[HL-110](../../docs/venues/hyperliquid.md#hl-110) |
| [保证金（Margin）](08-how-a-backtest-misleads.md) | 成交模型不检查保证金。登记册写有因保证金不足而撤单的情况。[RFC 0007 的范围](../../docs/rfc/0007-fill-models.md#implementation-work) · [HL-36](../../docs/venues/hyperliquid.md#hl-36) |
| [估值价（Mark (mark price)）](02-one-round-trip.md) | 给手里还持有的库存估值时用的价格。记账例子用的是中间价。[会话中的账户](../../docs/session-file.md#end) |
| [行情和公开行情流（Market data and public feed）](06-time.md) | 公开可见的交易信息，包括报价和成交。行情流把这些信息送到接收进程。 |
| [市场冲击（Market impact）](08-how-a-backtest-misleads.md) | 自己的订单引起的其他订单、价格或成交的变化。 |
| [行情延迟（Market-data latency）](06-time.md) | 行情事件从发生到被接收的时长。用录制来测时，从系统时钟记下的原始接收时间减去交易所时间。[RFC 0006 D4](../../docs/rfc/0006-event-and-time-model.md#d4-model-market-data-order-and-report-latency-separately) |
| [成交后价格变动（Markout）](03-adverse-selection.md) | 从成交时刻起，经过指定的观察间隔，用那时的中间价衡量这笔成交。买入用稍后的中间价减去成交价，卖出用成交价减去稍后的中间价。 |
| [最大绝对持仓（Maximum absolute position）](07-first-run.md) | 持仓不论正负，取绝对值后最大的一次。[会话中的账户](../../docs/session-file.md#end) · [RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [中间价（Midpoint (mid)）](01-what-a-maker-does.md) | 最优买价和最优卖价的平均值。 |
| [毫秒（Millisecond (ms)）](04-prices-and-sizes.md) | 千分之一秒。 |
| [最低净利润（Minimum net profit）](07-first-run.md) | 回测中有估值可算的各个时刻里，净利润的最低值，起初的零也算在内。若最低值为负，时间戳记的是第一次达到它的时刻。[会话中的账户](../../docs/session-file.md#end) · [RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [最低名义金额（Minimum notional）](07-first-run.md) | 提交的订单在金额上要达到的门槛，按价格乘以数量计算。[HL-27](../../docs/venues/hyperliquid.md#hl-27) · [RFC 0007 D10](../../docs/rfc/0007-fill-models.md#d10-validate-new-orders-at-arrival) |
| [改单（Modify）](07-first-run.md) | 请求更改已有订单的价格或剩余未成交量。[会话中的指令](../../docs/session-file.md#action) |
| [单调时钟（Monotonic clock）](06-time.md) | 用来测量经过的时长，不会回拨。把这段时长加到进程启动时的系统时间上，就得到对应的绝对时间。[RFC 0008 D4](../../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |
| [纳秒（Nanosecond (ns)）](06-time.md) | 十亿分之一秒。一毫秒等于一百万纳秒。 |
| [网络与主网（Network (mainnet)）](07-first-run.md) | 会话记录 `mainnet` 或 `testnet`。网络和币种的确切名称共同确定交易品种的标识。[会话起始行](../../docs/session-file.md#start) · [RFC 0009 D1](../../docs/rfc/0009-instrument-identity.md#d1-derive-an-id-from-the-venue-and-the-exact-symbol) |
| [名义金额（Notional）](02-one-round-trip.md) | 价格乘以数量。计算成交名义金额时，买卖两边的成交额相加。[会话中的账户](../../docs/session-file.md#end) |
| [一跳价差（One-tick spread）](08-how-a-backtest-misleads.md) | 最优买价和最优卖价之间没有任何有效价位时的价差。 |
| [未结订单和未成交量（Open order and open quantity）](05-queue-and-fills.md) | 一笔挂单先前成交过的部分扣除后，剩下仍可成交的就是未成交量。这笔订单最多还能成交这么多。 |
| [订单延迟（Order latency）](06-time.md) | 模型中从指令发出到它生效的时长。[RFC 0006 D4](../../docs/rfc/0006-event-and-time-model.md#d4-model-market-data-order-and-report-latency-separately) |
| [订单优先级（Order priority）](05-queue-and-fills.md) | 对手盘来单时，各笔挂单分到成交量的先后顺序。[HL-6](../../docs/venues/hyperliquid.md#hl-6) |
| [拒单原因（Order rejection reason）](07-first-run.md) | 说明指令为什么失败的标记，比如只挂单到达时会立即成交，或改单指向一个找不到的订单。[会话中的回报](../../docs/session-file.md#report) · [RFC 0007 D8](../../docs/rfc/0007-fill-models.md#d8-walk-visible-depth-for-our-ioc-and-marketable-gtc-orders) · [HL-15](../../docs/venues/hyperliquid.md#hl-15) |
| [订单版本（Order version）](07-first-run.md) | 下单或改单成功后生效的价格和未成交量。新版本取代原来的条件。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [交易所时间乱序（Out-of-order exchange time）](06-time.md) | 后到的更新带有比先到的更新更早的交易所时间戳。策略按接收顺序看到这些更新。[RFC 0008 D1](../../docs/rfc/0008-paper-trading.md#d1-use-the-same-evidence-in-both-drivers) · [RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |

## P–Z

| 术语 | 含义 |
| --- | --- |
| [模拟盘（Paper trading）](09-from-backtest-to-paper.md) | 策略接收实时公开行情，订单请求发给模拟器。[RFC 0008 D5](../../docs/rfc/0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live) |
| [部分成交（Partial fill）](05-queue-and-fills.md) | 一次成交后，订单还有一部分数量挂着。 |
| [待处理指令（Pending action）](06-time.md) | 策略已提交指令，模拟器还在等符合条件的事件到达，以便确认结果。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [百分位数（Percentile (p50, p90, p99)）](07-first-run.md) | 把观测值从小到大排列，序号从一算起。用观测值的个数乘以指定百分比，再向上取整。所得序号对应的值就是该百分位数。回报额外等待时间的摘要列出第 50、第 90 和第 99 百分位数。[摘要字段](../../docs/usage.md#run-a-recording-backtest) |
| [永续合约（Perpetual contract）](04-prices-and-sizes.md) | 登记册中关于报价有效数字和小数位数的条目适用于这种合约。[HL-23](../../docs/venues/hyperliquid.md#hl-23) · [HL-24](../../docs/venues/hyperliquid.md#hl-24) |
| [下单（Place (placement)）](07-first-run.md) | 请求以指定的价格和数量创建新订单。[会话中的指令](../../docs/session-file.md#action) |
| [只挂单（Post-only (ALO)）](05-queue-and-fills.md) | 这类订单原本要留在簿上提供流动性，接单时要检查它是否会立即成交。[HL-15](../../docs/venues/hyperliquid.md#hl-15) · [RFC 0007 D8](../../docs/rfc/0007-fill-models.md#d8-walk-visible-depth-for-our-ioc-and-marketable-gtc-orders) |
| [价格网格（Price grid）](04-prices-and-sizes.md) | 一笔订单可以报出的所有有效价位。 |
| [价格优先、时间优先（Price-time priority）](05-queue-and-fills.md) | 先撮合价格更优的订单。同一价位上，先挂的订单通常优先，具体取决于适用的优先级规则。[HL-6](../../docs/venues/hyperliquid.md#hl-6) · [HL-8](../../docs/venues/hyperliquid.md#hl-8) |
| [公开成交记录（Print (public trade)）](05-queue-and-fills.md) | 记录买卖双方以什么价格成交了多少数量。 |
| [优先费和插队（Priority fee and queue jump）](08-how-a-backtest-misleads.md) | 支付优先费可让订单获得优先处理。插队是指同一价位上，后来的订单排到了原来挂着的订单前面。[HL-8](../../docs/venues/hyperliquid.md#hl-8) · [RFC 0007 D5](../../docs/rfc/0007-fill-models.md#d5-allow-fee-paying-alo-orders-to-jump-the-queue) |
| [账户自己的订单记录（Private order history）](08-how-a-backtest-misleads.md) | 账户发过的指令和收到的结果，包括成交和撤单。 |
| [私有回报（Private report）](08-how-a-backtest-misleads.md) | 发给账户、涉及它自己的订单或成交的消息。根据收到的消息和接收时间，可以判断账户何时知道了什么。 |
| [由公开行情决定的回报送达下限（Public-evidence floor）](06-time.md) | 模型需要公开事件来确认结果。相应回报最早也要等到收到这条事件时才能送达策略。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [数量（Quantity (size)）](01-what-a-maker-does.md) | 订单打算买卖多少个单位，或成交记录记下已成交多少个单位。 |
| [排队位置和前方排队量（Queue position and quantity ahead）](05-queue-and-fills.md) | 排队位置表示订单在同价位的订单里排在哪里。前方排队量要先成交或撤走，才轮得到这笔订单。 |
| [报价（Quote）](01-what-a-maker-does.md) | 参与者给出的买入或卖出价格和数量。双边报价同时报买和卖。 |
| [先后之争（Race）](08-how-a-backtest-misleads.md) | 两个事件谁先发生会改变结果，比如一笔撤单和一笔原本会与被撤订单成交的交易。[RFC 0007 D3](../../docs/rfc/0007-fill-models.md#d3-share-trade-through-volume-in-price-time-order) |
| [接收顺序（Receipt order）](06-time.md) | 输入到达进程的先后。回放按这个顺序进行，策略决策时用的是当时已经知道的信息。[RFC 0006 D1](../../docs/rfc/0006-event-and-time-model.md#d1-admit-market-events-on-receipt-and-keep-both-timestamps) |
| [录制（Recording）](07-first-run.md) | 存下来的行情消息，以及提供这些消息的连接记录。[RFC 0008 D5](../../docs/rfc/0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live) |
| [拒单（Rejection）](04-prices-and-sizes.md) | 拒绝一条订单指令。新单被拒时，这次请求没有留下订单。 |
| [回报（Report）](04-prices-and-sizes.md) | 告知订单指令处理结果或报告一笔成交的消息。[会话中的回报](../../docs/session-file.md#report) |
| [回报延迟（Report latency）](06-time.md) | 模型从结果生效时算起，按设定的延迟安排回报送达。如果还要等确认结果的行情到达，或等同一订单先前的回报送达，这条回报可能更晚才到。[RFC 0006 D4](../../docs/rfc/0006-event-and-time-model.md#d4-model-market-data-order-and-report-latency-separately) · [RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [回报额外等待时间（Report wait）](07-first-run.md) | 回报送达前比配置的延迟多等的时长。摘要以纳秒表示。[摘要字段](../../docs/usage.md#run-a-recording-backtest) · [RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [请求额度（Request budget (allowance)）](08-how-a-backtest-misleads.md) | 对请求数量或请求权重总和设的上限。[HL-32](../../docs/venues/hyperliquid.md#hl-32) · [HL-33](../../docs/venues/hyperliquid.md#hl-33) |
| [挂单（Resting order）](01-what-a-maker-does.md) | 挂在订单簿上等其他人来成交的订单。 |
| [往返交易（Round trip）](02-one-round-trip.md) | 从建仓到再次平仓的一组成交。 |
| [已封存的会话（Sealed session）](09-from-backtest-to-paper.md) | 会话已经结束，最后一行已经写入，原始文件可供核对。[RFC 0008 D7](../../docs/rfc/0008-paper-trading.md#d7-start-reconnect-and-stop-at-reproducible-boundaries) · [会话核对](../../docs/session-file.md#writing-and-checking) |
| [序号（Sequence number (seq)）](07-first-run.md) | 会话文件按事件顺序记录指令、回报、行情缺口和定时器。序号表示这条记录在整个会话中排第几。[RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [会话和会话文件（Session and session file）](07-first-run.md) | 一次策略运行是一次会话。文件记录运行参数、指令和回报的先后顺序，以及运行结束时的账户。[RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [带正负号的手续费（Signed fee）](02-one-round-trip.md) | 正负号表示费用的支付方向。扣除负手续费，相当于把返佣加进净利润。[会话中的回报](../../docs/session-file.md#report) · [HL-29](../../docs/venues/hyperliquid.md#hl-29) |
| [模拟器（Simulator）](05-queue-and-fills.md) | 模拟订单会怎样被处理，并生成相应结果的程序。[RFC 0008 D5](../../docs/rfc/0008-paper-trading.md#d5-run-the-paper-connection-inside-hl-live) |
| [数量精度（Size precision）](04-prices-and-sizes.md) | 在这个市场下单时，一个交易单位还能细分到多小。 |
| [价差（Spread）](01-what-a-maker-does.md) | 最优卖价减去最优买价，和价格用同一单位。 |
| [标准输出和标准错误（Standard output and standard error）](07-first-run.md) | 命令的常规结果写到标准输出（stdout）。计时诊断等其他消息单独写到标准错误（stderr）。 |
| [策略（Strategy）](07-first-run.md) | 根据已有信息决定发出哪些订单指令的代码。 |
| [严格穿过挂单价（Strict trade-through）](05-queue-and-fills.md) | 当前成交规则要求对手方向的成交价越过挂单价。恰好按挂单价交易时，这条规则给出的成交量为零。[RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) · [RFC 0007 D3](../../docs/rfc/0007-fill-models.md#d3-share-trade-through-volume-in-price-time-order) |
| [订阅历史（Subscription history）](07-first-run.md) | 开始订阅时重新发送的历史成交。录制文件读取器用连接的时间分界点区分建立连接前的历史成交和实时成交。[HL-81](../../docs/venues/hyperliquid.md#hl-81) · [RFC 0008 D2](../../docs/rfc/0008-paper-trading.md#d2-an-action-needs-a-received-event-to-establish-its-effect) |
| [吃单方（Taker）](01-what-a-maker-does.md) | 和别人的挂单成交的一方。[HL-110](../../docs/venues/hyperliquid.md#hl-110) |
| [测试网（Testnet）](08-how-a-backtest-misleads.md) | 供测试下单流程用的独立网络，可以检验签名和响应。[RFC 0008 D8](../../docs/rfc/0008-paper-trading.md#d8-replay-the-recording-and-compare-decisions-in-order) |
| [一跳（Tick）](04-prices-and-sizes.md) | 在当前价格附近，相邻两个有效价位之间的价格之差。 |
| [定时器（Timer）](07-first-run.md) | 请求在指定时刻向策略发起回调。[RFC 0008 D3](../../docs/rfc/0008-paper-trading.md#d3-give-the-live-loop-a-deterministic-order-of-work) · [RFC 0008 D6](../../docs/rfc/0008-paper-trading.md#d6-record-one-session-per-process-run) |
| [订单检查（Validation）](04-prices-and-sizes.md) | 接单前对照适用的限制条件检查订单。 |
| [交易所（Venue）](04-prices-and-sizes.md) | 接受订单、撮合成交并发出回报的市场。 |
| [系统时钟（Wall clock）](06-time.md) | 显示日期和时间的时钟。校时时，时钟可能跳到更晚的时刻，也可能回拨。[RFC 0008 D4](../../docs/rfc/0008-paper-trading.md#d4-close-a-timestamp-before-firing-its-deadlines) |

## 读懂一笔成交

做市者起初无持仓，以每单位 99 美元挂单买 2 个单位。卖方卖给它 1 个单位。做市者的新持仓是 `0 + 1 = 1` 个单位，买单还挂着 `2 − 1 = 1` 个单位。成交一秒后，中间价是 97。按一秒的观察间隔算，这笔买入的成交后价格变动为每单位 `97 − 99 = −2` 美元，还没扣手续费。[部分成交](05-queue-and-fills.md) · [成交后价格变动](03-adverse-selection.md)

## 自测

1. 哪一方提供了流动性？
2. 如果做市者在下一笔交易前撤掉剩余买单，哪部分数量会从订单簿上消失？
3. 算成交后价格变动用的是哪两个价格？在这个例子里，做市者有没有按其中任何一个价格卖出？

## 答案

1. 做市者把买单挂在簿上，提供了流动性。
2. 尚未成交的那一个单位会从簿上撤掉。已经买到的那一个单位仍由做市者持有。
3. 成交价是 99，稍后的中间价是 97。这笔买入的成交后价格变动是每单位 `97 − 99 = −2` 美元。做市者还没有卖出。
