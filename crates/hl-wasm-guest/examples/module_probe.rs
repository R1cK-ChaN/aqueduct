//! SDK fixture for fresh instances, canonical parameters and process isolation.
#![cfg(target_arch = "wasm32")]

use hl_strategy::{Actions, BuiltStrategy, Context, Strategy, StrategyFactory};
use hl_types::{Event, InstrumentId, TimerId};
use std::cell::Cell;
use std::net::{SocketAddr, TcpStream};

thread_local! { static BUILDS: Cell<u32> = const { Cell::new(0) }; }

struct ProbeFactory;
struct Probe {
    spelling: String,
    mode: String,
}

impl StrategyFactory for ProbeFactory {
    const NAME: &'static str = "probe";
    type Strategy = Probe;

    fn build(
        &self,
        _: InstrumentId,
        pairs: &[(String, String)],
    ) -> Result<BuiltStrategy<Probe>, String> {
        BUILDS.with(|count| assert_eq!(count.replace(count.get() + 1), 0, "store reused"));
        let get = |key| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        let spelling = get("value").unwrap_or("1");
        let canonical = spelling
            .parse::<u32>()
            .map_err(|_| "invalid value")?
            .to_string();
        let mode = get("mode").unwrap_or("canonical");
        match mode {
            "build_panic" => panic!("build diagnostic\nsecond line"),
            "rebuild_reject" if spelling == canonical => {
                return Err("rejected canonical input".into());
            }
            "io" => {
                let sentinel = get("sentinel").expect("sentinel path");
                assert!(std::fs::read(sentinel).is_err());
                assert!(std::fs::write(sentinel, b"changed").is_err());
                assert!(std::env::var_os("AQUEDUCT_TEST_SENTINEL").is_none());
                let address = get("address")
                    .expect("loopback address")
                    .parse::<SocketAddr>()
                    .expect("address");
                assert!(TcpStream::connect(address).is_err());
                println!("guest stdout marker");
            }
            _ => {}
        }
        let mut parameters = pairs.to_vec();
        if let Some((_, value)) = parameters.iter_mut().find(|(key, _)| key == "value") {
            *value = canonical;
        }
        match mode {
            "empty_key" => parameters.push((String::new(), "extra".into())),
            "duplicate_key" => parameters.push(("mode".into(), mode.into())),
            "rebuild_order" if spelling == "1" => parameters.reverse(),
            _ => {}
        }
        Ok(BuiltStrategy {
            strategy: Probe {
                spelling: spelling.into(),
                mode: mode.into(),
            },
            parameters,
        })
    }
}

impl Strategy for Probe {
    fn on_event(&mut self, ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        assert_eq!(self.spelling, "1", "first build's state leaked into replay");
        if self.mode == "timer_panic" {
            match event {
                Event::Market(_) => actions.set_timer(ctx.now(), TimerId(1)),
                Event::Timer(_) => panic!("timer diagnostic"),
                _ => {}
            }
        }
    }
}

hl_wasm_guest::export_strategy!(ProbeFactory);
