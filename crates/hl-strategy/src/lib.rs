//! The strategy interface and its IO-free runtime.
//!
//! A [`Strategy`] receives [`hl_types::Event`]s one at a time, reads state
//! through a [`Context`] and requests actions through [`Actions`]. It has no
//! other way to observe or affect the world, which is what lets one
//! implementation run unchanged in backtest, paper trading and live trading.
//!
//! [`StrategyHost`] maintains live orders and lets a strategy look up the
//! instrument rules in force at [`Context::now`]. Drivers feed it events and
//! route the actions it returns.
//!
//! Its dependencies, `hl-types` and `hl-rules`, both perform no IO.
//! RFC 0001 D6 and RFC 0009 D8 describe the strategy interface.

mod actions;
mod factory;
mod fixed_spread;
mod host;
mod orders;

pub use actions::{Actions, TimerRequest};
pub use factory::{BuiltStrategy, StrategyFactory};
pub use fixed_spread::{FixedSpreadConfig, FixedSpreadFactory, FixedSpreadQuoter};
pub use hl_rules::{RuleError, RuleVersion};
pub use host::{CallbackFailure, Context, Strategy, StrategyHost};
pub use orders::OpenOrders;
