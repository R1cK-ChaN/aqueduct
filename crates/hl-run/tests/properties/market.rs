use std::time::Duration;

use hl_codec::hyperliquid::Network;
use hl_run::recording::{EventOrigin, GapCause, RawPosition};
use hl_run::session::{Session, SessionStart};
use hl_sim::SimConfig;
use hl_strategy::{
    Actions, Context, FixedSpreadConfig, FixedSpreadQuoter, Strategy, StrategyHost, TimerRequest,
};
use hl_types::{
    Bbo, Event, FeeRate, InstrumentId, Level, MarketEvent, MarketEventKind, OrderAction,
    OrderEventKind, Px, Qty, SCALE, Side, TimerId, Timestamp, Trade, TradeId, Usd,
};

use crate::corpus::Rng;

pub const SYNTH: InstrumentId = InstrumentId::new(17);
const MIDNIGHT: i64 = 86_400_000_000_000;

pub fn at(offset: i64) -> Timestamp {
    Timestamp::from_nanos(MIDNIGHT + offset)
}

#[derive(Clone, Copy, Debug)]
pub enum Input {
    Bbo(Option<i64>, Option<i64>),
    Trade(Side, i64, i64),
    Gap(GapCause),
}

// Nanoseconds relative to midnight. Prices and sizes are in quarter units.
#[derive(Clone, Copy, Debug)]
pub struct Tick(pub i64, i64, Input);

impl Tick {
    pub fn decode(self, index: usize) -> (MarketEvent, EventOrigin) {
        let Tick(local, exchange, input) = self;
        let level = |price| Level {
            px: Px::from_e8(price * (SCALE / 4)),
            qty: Qty::from_e8(4 * SCALE),
            orders: 1,
        };
        let (kind, gap_cause) = match input {
            Input::Bbo(bid, ask) => (
                MarketEventKind::Bbo(Bbo {
                    bid: bid.map(level),
                    ask: ask.map(level),
                }),
                None,
            ),
            Input::Trade(aggressor, price, size) => (
                MarketEventKind::Trade(Trade {
                    aggressor,
                    tid: TradeId(index as u64 + 1),
                    px: level(price).px,
                    qty: Qty::from_e8(size * (SCALE / 4)),
                }),
                None,
            ),
            Input::Gap(cause) => (MarketEventKind::FeedGap, Some(cause)),
        };
        (
            MarketEvent {
                instrument: SYNTH,
                ts_local: at(local),
                ts_exch: at(exchange),
                kind,
            },
            EventOrigin {
                position: RawPosition {
                    file_index: 0,
                    record_index: index as u64 + 1,
                },
                gap_cause,
            },
        )
    }
}

pub fn generate(seed: u64, length: usize) -> Vec<Tick> {
    let mut rng = Rng::new(seed);
    let center = 80 + rng.below(320) as i64;
    let quote = |mid| Input::Bbo(Some(mid - 4), Some(mid + 4));
    let sell = |size| Input::Trade(Side::Sell, center - 30, size);
    let buy = |size| Input::Trade(Side::Buy, center + 30, size);
    let shift = match seed % 6 {
        0 => 32 + i64::from(seed % 5 == 4),
        1..=3 => 0,
        _ => rng.below(32) as i64 - 16,
    };
    let mut ticks = [
        Tick(-32, -32, quote(center)),
        Tick(-24, -24, sell(3)),
        Tick(-24, -24, quote(center - 8)),
        Tick(-15, -15, quote(center + 4)),
        Tick(-8, -8, buy(5)),
        Tick(-5, -5, Input::Gap(GapCause::Dropped)),
        Tick(-2, -2, quote(center)),
        Tick(0, -7, sell(6)),
        Tick(0, 0, quote(center - 3)),
    ]
    .map(|Tick(local, exchange, input)| Tick(local + shift, exchange + shift, input))
    .to_vec();
    let mut local = shift;
    for _ in 0..length {
        local += rng.below(8) as i64;
        let exchange = local - rng.below(12) as i64;
        let mid = center + rng.below(25) as i64 - 12;
        let size = 1 + rng.below(12) as i64;
        let input = match rng.below(16) {
            0 => Input::Gap(GapCause::Disconnected),
            1 => Input::Bbo(None, Some(mid)),
            2 => Input::Bbo(Some(mid), None),
            3 => Input::Bbo(Some(mid), Some(mid - rng.below(3) as i64)),
            4..=7 => sell(size),
            8..=10 => buy(size),
            _ => quote(mid),
        };
        ticks.push(Tick(local, exchange, input));
    }
    ticks
}

pub fn stop(seed: u64, ticks: &[Tick]) -> Timestamp {
    let last = ticks.last().map_or(0, |tick| tick.0);
    at(match seed % 4 {
        0 => 0,
        1 => last.max(0),
        2 => (last / 2).max(0),
        _ => last.max(0) + 8,
    })
}

pub fn config(seed: u64) -> SimConfig {
    SimConfig {
        order_latency: Duration::from_nanos(seed % 3),
        report_latency: Duration::from_nanos(seed % 11),
        maker_fee: FeeRate::from_e8([0, 15_000, -7_500][seed as usize % 3])
            .expect("synthetic rate"),
        min_order_notional: Usd::ZERO,
    }
}

pub fn session(config: SimConfig) -> Session {
    Session::new(&SessionStart {
        commit: "1".repeat(40),
        dirty: false,
        driver: "paper".into(),
        network: Network::Testnet,
        source: Some("synthetic".into()),
        coin: "SYNTH".into(),
        instrument: SYNTH,
        process_start_wall_ns: Some(at(-64).as_nanos()),
        strategy_name: "expiry_quoter".into(),
        strategy_tag: 1,
        strategy: quote_config().parameters(),
        sim_model: hl_sim::MODEL_NAME.into(),
        sim: config.parameters(),
        rules: Vec::new(),
    })
}

fn quote_config() -> FixedSpreadConfig {
    FixedSpreadConfig {
        instrument: SYNTH,
        half_spread: Px::from_e8(SCALE / 2),
        qty: Qty::from_e8(2 * SCALE),
    }
}

#[derive(Clone, Debug)]
pub struct Callback {
    pub event: Event,
    pub actions: Vec<OrderAction>,
    pub timers: Vec<TimerRequest>,
}

pub struct ExpiryQuoter {
    quoter: FixedSpreadQuoter,
    quotes: u64,
    pub callbacks: Vec<Callback>,
}

pub fn host() -> StrategyHost<ExpiryQuoter> {
    StrategyHost::new(
        ExpiryQuoter {
            quoter: FixedSpreadQuoter::new(quote_config()),
            quotes: 0,
            callbacks: Vec::new(),
        },
        1,
    )
}

impl Strategy for ExpiryQuoter {
    fn on_event(&mut self, ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        self.quoter.on_event(ctx, event, actions);
        match event {
            Event::Market(market) if matches!(market.kind, MarketEventKind::Bbo(_)) => {
                if self.quotes.is_multiple_of(4) {
                    let expiry = ctx.now() + Duration::from_nanos(8);
                    actions.set_timer(expiry, TimerId(2));
                    actions.set_timer(expiry, TimerId(1));
                    actions.set_timer(Timestamp::from_nanos(ctx.now().as_nanos() - 1), TimerId(0));
                }
                self.quotes += 1;
            }
            Event::Order(report) => {
                if let OrderEventKind::Filled(fill) = report.kind {
                    actions.modify(SYNTH, report.cloid, fill.px, Qty::from_e8(SCALE));
                }
            }
            Event::Timer(timer) if timer.id == TimerId(1) => {
                if let Some(order) = ctx
                    .orders()
                    .for_instrument(SYNTH)
                    .find(|order| order.side == Side::Buy)
                {
                    actions.cancel(SYNTH, order.cloid);
                }
            }
            _ => {}
        }
        self.callbacks.push(Callback {
            event: event.clone(),
            actions: actions.order_actions().to_vec(),
            timers: actions.timer_requests().to_vec(),
        });
    }
}
