//! One paper strategy, simulator and recorder source.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use hl_codec::hyperliquid::{Network, SelectedRules, instrument_id};
use hl_recorder::{Config as RecorderConfig, SourceConfig};
use hl_run::{LinkedStrategy, QuotePriceRange, select_rules};
use hl_sim::SimConfig;
use hl_strategy::StrategyFactory;
use hl_types::{InstrumentId, MarketEvent};
use serde::Deserialize;

/// Validated run settings. Each session records all component parameters.
#[derive(Debug)]
pub struct PaperConfig {
    pub(crate) out_dir: PathBuf,
    pub(crate) network: Network,
    pub(crate) coin: String,
    rules_file: Option<PathBuf>,
    pub(crate) queue_capacity: usize,
    pub(crate) zstd_level: i32,
    pub(crate) source: SourceConfig,
    pub(crate) instrument: InstrumentId,
    pub(crate) strategy_name: String,
    pub(crate) strategy_module: Option<PathBuf>,
    pub(crate) strategy_parameters: Vec<(String, String)>,
    price_range: Option<QuotePriceRange>,
    pub(crate) sim: SimConfig,
}

#[derive(Deserialize)]
struct Settings {
    network: String,
    coin: String,
    rules_file: Option<PathBuf>,
    strategy_name: String,
    strategy_module: Option<String>,
    strategy: BTreeMap<String, String>,
    sim: BTreeMap<String, String>,
    #[serde(flatten)]
    capture: toml::Table,
}

impl PaperConfig {
    /// Reads settings for the linked built-in strategy, resolving paths beside the TOML file.
    pub fn from_file(path: &Path) -> io::Result<Self> {
        let mut config = Self::read(path)?;
        config
            .build_linked(&LinkedStrategy::fixed_spread())
            .map_err(io::Error::other)?;
        Ok(config)
    }

    pub(crate) fn read(path: &Path) -> io::Result<Self> {
        let mut config = Self::parse(&fs::read_to_string(path)?).map_err(io::Error::other)?;
        if let Some(directory) = path.parent() {
            for entry in [&mut config.rules_file, &mut config.strategy_module]
                .into_iter()
                .flatten()
            {
                *entry = directory.join(&*entry);
            }
        }
        Ok(config)
    }

    /// Loads the configured rules for this run's exact network and coin.
    pub fn load_rules(&self) -> Result<Option<SelectedRules>, String> {
        self.rules_file
            .as_deref()
            .map(|path| {
                let text = fs::read_to_string(path);
                select_rules(path, text, self.network, &self.coin)
            })
            .transpose()
    }

    /// Checks the simulator's report deadline and the linked strategy's price range.
    pub(crate) fn validate_event(&self, event: &MarketEvent) -> Result<(), &'static str> {
        let latency = (self.sim.order_latency + self.sim.report_latency).as_nanos();
        if i128::from(event.ts_local.as_nanos()) + latency as i128 > i128::from(i64::MAX) {
            return Err("report time with these latencies exceeds the timestamp range");
        }
        self.price_range
            .map_or(Ok(()), |range| range.validate(event))
    }

    /// Parses settings for the linked built-in strategy.
    pub fn from_toml(text: &str) -> Result<Self, String> {
        let mut config = Self::parse(text)?;
        config.build_linked(&LinkedStrategy::fixed_spread())?;
        Ok(config)
    }

    pub(crate) fn build_linked<F: StrategyFactory>(
        &mut self,
        program: &LinkedStrategy<F>,
    ) -> Result<F::Strategy, String> {
        if self.strategy_module.is_some() {
            return Err("strategy_module requires the shipped hl-live module runtime".into());
        }
        let parameters = &self.strategy_parameters;
        let built =
            program.build_checked(&self.strategy_name, self.instrument, parameters, |error| {
                parameter_error(parameters, error)
            })?;
        self.price_range = Some(program.price_range(&built.strategy));
        self.strategy_parameters = built.parameters;
        Ok(built.strategy)
    }

    #[cfg(feature = "strategy-module")]
    pub(crate) fn build_module(&mut self) -> io::Result<hl_wasm_host::ModuleStrategy> {
        let path = self.strategy_module.as_deref().expect("selected module");
        let built = hl_wasm_host::ModuleStrategy::load(
            path,
            Some(&self.strategy_name),
            1,
            self.instrument,
            &self.strategy_parameters,
        )
        .map_err(io::Error::other)?;
        self.strategy_parameters = built.parameters;
        Ok(built.strategy)
    }

    fn parse(text: &str) -> Result<Self, String> {
        let Settings {
            network,
            coin,
            rules_file,
            strategy_name,
            strategy_module,
            strategy,
            sim,
            mut capture,
        } = toml::from_str(text).map_err(|error| error.to_string())?;
        let network = Network::from_short_name(&network)
            .ok_or_else(|| format!("unknown network {network:?}"))?;
        if coin.trim().is_empty() {
            return Err("coin must not be empty".into());
        }
        let instrument = instrument_id(network, &coin);
        let parameters: Vec<_> = strategy.into_iter().collect();
        if strategy_module.as_deref() == Some("") {
            return Err("strategy_module must be a nonempty path".into());
        }
        let sim: Vec<_> = sim.into_iter().collect();
        let sim = SimConfig::from_parameters(&sim).map_err(|error| parameter_error(&sim, error))?;

        // Use the recorder's source schema, defaults and validation, including
        // the path-safe source name. Paper accepts exactly one [source] table.
        let source = capture
            .remove("source")
            .filter(toml::Value::is_table)
            .ok_or("expected one [source] table")?;
        capture.insert("source".into(), toml::Value::Array(vec![source]));
        let capture = toml::to_string(&capture).map_err(|error| error.to_string())?;
        let mut capture = RecorderConfig::from_toml(&capture).map_err(|error| error.to_string())?;
        Ok(Self {
            out_dir: capture.out_dir,
            network,
            coin,
            rules_file,
            queue_capacity: capture.queue_capacity,
            zstd_level: capture.zstd_level,
            source: capture.sources.remove(0),
            instrument,
            strategy_name,
            strategy_module: strategy_module.map(PathBuf::from),
            price_range: None,
            strategy_parameters: parameters,
            sim,
        })
    }
}

fn parameter_error(pairs: &[(String, String)], error: String) -> String {
    let names: Vec<_> = pairs.iter().map(|(key, _)| key.as_str()).collect();
    format!("parameters {}: {error}", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hl_types::{Bbo, Level, MarketEventKind, Px, Qty, Timestamp};

    #[test]
    fn configured_network_selects_the_instrument() {
        let example = include_str!("../example.toml");
        let testnet = PaperConfig::from_toml(&example.replace("mainnet", "testnet")).unwrap();
        assert_eq!(testnet.network, Network::Testnet);
        assert_eq!(testnet.instrument, instrument_id(Network::Testnet, "BTC"));
        assert_eq!(
            PaperConfig::from_toml(&example.replace("mainnet", "unknown")).unwrap_err(),
            "unknown network \"unknown\""
        );
    }

    #[test]
    fn unrepresentable_deadline_fails_even_before_first_quote() {
        let text = include_str!("../example.toml")
            .replace("400000000", "0")
            .replace("250000000", &i64::MAX.to_string());
        let config = PaperConfig::from_toml(&text).expect("representable durations");
        let gap = MarketEvent {
            instrument: config.instrument,
            ts_exch: hl_types::Timestamp::EPOCH,
            ts_local: hl_types::Timestamp::from_nanos(1),
            kind: MarketEventKind::FeedGap,
        };
        assert!(config.validate_event(&gap).is_err());
    }

    #[test]
    fn only_the_shipped_program_checks_quote_prices_and_both_check_deadlines() {
        let example = include_str!("../example.toml");
        let config = PaperConfig::from_toml(example).unwrap();
        let mut external = PaperConfig::parse(example).unwrap();
        external
            .build_linked(&LinkedStrategy::external(hl_strategy::FixedSpreadFactory))
            .unwrap();
        let level = Some(Level {
            px: Px::from_e8(i64::MAX),
            qty: Qty::from_e8(1),
            orders: 1,
        });
        let mut event = MarketEvent {
            instrument: config.instrument,
            ts_exch: Timestamp::EPOCH,
            ts_local: Timestamp::EPOCH,
            kind: MarketEventKind::Bbo(Bbo {
                bid: level,
                ask: level,
            }),
        };
        assert_eq!(
            config.validate_event(&event),
            Err("quote price with this half spread exceeds the price range")
        );
        assert_eq!(external.validate_event(&event), Ok(()));

        event.ts_local = Timestamp::from_nanos(i64::MAX);
        for config in [&config, &external] {
            assert_eq!(
                config.validate_event(&event),
                Err("report time with these latencies exceeds the timestamp range")
            );
        }
    }

    #[test]
    fn configuration_names_rejected_keys_components_and_parameters() {
        let example = include_str!("../example.toml");
        PaperConfig::from_toml(example).expect("valid example");
        let unknown = example
            .replace("fixed_spread", "future_strategy")
            .replace("qty_base", "wrong_qty");
        let error = PaperConfig::from_toml(&unknown).unwrap_err();
        assert!(error.starts_with("unknown strategy_name"), "{error}");
        assert!(
            error.contains("future_strategy") && error.contains("fixed_spread"),
            "{error}"
        );
        for (from, to, error) in [
            ("out_dir =", "unknown = 3\nout_dir =", "unknown"),
            ("url =", "subscrib_once = []\nurl =", "subscrib_once"),
            ("qty_base", "wrong_qty", "wrong_qty"),
            ("6.0", "bad", "half_spread_quote_per_base"),
            ("400000000", "-1", "order_latency_ns"),
        ] {
            let message = PaperConfig::from_toml(&example.replace(from, to))
                .expect_err("invalid settings")
                .to_string();
            assert!(message.contains(error), "{message}");
        }
    }
}
