//! Translate one callback at a time and validate its entire reply before routing it.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use hl_run::session::{BinarySha256, ModuleIdentity};
use hl_strategy::{
    Actions, BuiltStrategy, CallbackFailure, Context, RuleVersion, Strategy, TimerRequest,
};
use hl_types::{ClientOrderId, Event, InstrumentId, OrderAction};
use hl_wasm_wire::{RuleDelta, decode_actions, decode_build_reply, encode_build, encode_event};

use sha2::{Digest, Sha256};

use crate::allowance::CallbackAllowance;
use crate::runtime::{
    ABI, BUILD_FUEL, CompiledModule, EVENT_FUEL, Guest, MEMORY_BYTES, MODULE_BYTES, RuntimeError,
    TARGET,
};

const WASMTIME_VERSION: &str = "51.0.1";

/// A module could not be loaded or built for this run.
#[derive(Debug)]
pub enum ModuleError {
    /// File I/O or engine resource failure.
    Engine(String),
    /// The selected name or initial factory parameters were rejected.
    Argument(String),
    /// ABI, execution limit or canonical rebuild failure.
    Strategy(String),
}

impl ModuleError {
    /// RFC 0013 backtest process status.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Engine(_) => 1,
            Self::Argument(_) => 2,
            Self::Strategy(_) => 3,
        }
    }

    fn runtime(context: impl fmt::Display, error: RuntimeError) -> Self {
        match error {
            RuntimeError::Engine(cause) => Self::Engine(format!("{context}: {cause}")),
            RuntimeError::Strategy(cause) => Self::Strategy(format!("{context}: {cause}")),
        }
    }
}

impl fmt::Display for ModuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Engine(message) | Self::Argument(message) => f.write_str(message),
            Self::Strategy(message) => write!(f, "strategy failure {message}"),
        }
    }
}

impl std::error::Error for ModuleError {}

/// The bounded bytes selected by the operator, held until compilation.
pub struct ModuleArtifact {
    path: PathBuf,
    bytes: Vec<u8>,
    digest: [u8; 32],
    identity: ModuleIdentity,
}

impl fmt::Debug for ModuleArtifact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModuleArtifact")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl ModuleArtifact {
    /// Reads the module once. Checking its identity executes no guest code.
    pub fn read(path: &Path) -> Result<Self, ModuleError> {
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|file| file.take(MODULE_BYTES as u64 + 1).read_to_end(&mut bytes))
            .map_err(|error| ModuleError::Engine(format!("{path:?} admission: {error}")))?;
        if bytes.len() > MODULE_BYTES {
            return Err(ModuleError::Strategy(format!(
                "{path:?} admission: module exceeds 16 MiB"
            )));
        }
        let digest = Sha256::digest(&bytes);
        let identity = ModuleIdentity {
            module_sha256: BinarySha256::parse(&data_encoding::HEXLOWER.encode(&digest))
                .expect("lowercase SHA-256"),
            module_abi: ABI,
            wasm_profile: "core-v1",
            wasmtime_version: WASMTIME_VERSION,
            runtime_target: TARGET,
            build_fuel: BUILD_FUEL,
            event_fuel: EVENT_FUEL,
            memory_bytes: MEMORY_BYTES,
        };
        Ok(Self {
            path: path.into(),
            bytes,
            digest: digest.into(),
            identity,
        })
    }

    /// Identity that the engine will write or verify before replay.
    pub fn identity(&self) -> &ModuleIdentity {
        &self.identity
    }

    /// Compiles the bytes that were hashed and creates the canonical event instance.
    pub fn build(
        self,
        name: Option<&str>,
        tag: u8,
        instrument: InstrumentId,
        parameters: &[(String, String)],
    ) -> Result<BuiltStrategy<ModuleStrategy>, ModuleError> {
        let path = &self.path;
        let compiled = CompiledModule::compile(&self.bytes)
            .map_err(|e| ModuleError::runtime(format_args!("{path:?} admission"), e))?;
        let mut input = Vec::new();
        let mut output = Vec::new();
        let (factory, canonical) = {
            let mut probe = compiled
                .instantiate()
                .map_err(|e| ModuleError::runtime(format_args!("{path:?} initialization"), e))?;
            let factory = probe.name().to_owned();
            if let Some(selected) = name
                && selected != factory
            {
                return Err(ModuleError::Argument(format!(
                    "unknown strategy_name {selected:?}, module strategy is {factory:?}"
                )));
            }
            encode_build(&mut input, tag, instrument, parameters).map_err(|e| {
                ModuleError::Argument(format!("strategy {factory:?} build input: {e}"))
            })?;
            probe
                .build(&input, &mut output)
                .map_err(|e| ModuleError::runtime(format_args!("{factory:?} build"), e))?;
            let canonical = decode_build_reply(&output)
                .map_err(|e| ModuleError::Strategy(format!("{factory:?} build reply: {e}")))?
                .map_err(|cause| {
                    ModuleError::Argument(format!("strategy {factory:?} build: {cause:?}"))
                })?;
            let mut keys = BTreeSet::new();
            for (key, _) in &canonical {
                if key.is_empty() || !keys.insert(key) {
                    return Err(ModuleError::Strategy(format!(
                        "{factory:?} build reply: empty or duplicate parameter key {key:?}"
                    )));
                }
            }
            (factory, canonical)
        };
        let mut guest = compiled.instantiate().map_err(|e| {
            ModuleError::runtime(format_args!("{factory:?} rebuild initialization"), e)
        })?;
        if guest.name() != factory {
            return Err(ModuleError::Strategy(format!(
                "{factory:?} rebuild: factory name changed"
            )));
        }
        encode_build(&mut input, tag, instrument, &canonical)
            .map_err(|e| ModuleError::Strategy(format!("{factory:?} rebuild input: {e}")))?;
        guest
            .build(&input, &mut output)
            .map_err(|e| ModuleError::runtime(format_args!("{factory:?} rebuild"), e))?;
        let second = decode_build_reply(&output)
            .map_err(|e| ModuleError::Strategy(format!("{factory:?} rebuild reply: {e}")))?
            .map_err(|cause| {
                ModuleError::Strategy(format!("{factory:?} rebuild rejected: {cause:?}"))
            })?;
        if second != canonical {
            return Err(ModuleError::Strategy(format!(
                "{factory:?} rebuild: canonical parameters changed"
            )));
        }
        Ok(BuiltStrategy {
            strategy: ModuleStrategy {
                guest,
                sha256: self.digest,
                identity: self.identity,
                instrument,
                previous_rule: None,
                input,
                output,
                orders: Vec::new(),
                timers: Vec::new(),
                authority: OrderAuthority::default(),
                allowance: CallbackAllowance::full(),
                failure: None,
            },
            parameters: canonical,
        })
    }
}

/// An operator shutdown handle for this module's engine.
#[derive(Clone)]
pub struct ModuleInterrupt(wasmtime::Engine);

impl fmt::Debug for ModuleInterrupt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ModuleInterrupt")
    }
}

impl ModuleInterrupt {
    /// Interrupts the in-flight guest and subsequent entries into its store.
    pub fn interrupt(&self) {
        self.0.increment_epoch();
    }
}

/// A fresh module instance receiving only the engine's current callback.
pub struct ModuleStrategy {
    guest: Guest,
    sha256: [u8; 32],
    identity: ModuleIdentity,
    instrument: InstrumentId,
    previous_rule: Option<Option<RuleVersion>>,
    input: Vec<u8>,
    output: Vec<u8>,
    orders: Vec<OrderAction>,
    timers: Vec<TimerRequest>,
    authority: OrderAuthority,
    allowance: CallbackAllowance,
    failure: Option<CallbackFailure>,
}

impl fmt::Debug for ModuleStrategy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModuleStrategy")
            .field("name", &self.name())
            .field("instrument", &self.instrument)
            .field("failure", &self.failure)
            .finish_non_exhaustive()
    }
}

impl ModuleStrategy {
    /// Loads the file once, checks the selected factory name, probes canonical
    /// parameters and builds the instance that serves events from those pairs.
    pub fn load(
        path: &Path,
        name: Option<&str>,
        tag: u8,
        instrument: InstrumentId,
        parameters: &[(String, String)],
    ) -> Result<BuiltStrategy<Self>, ModuleError> {
        ModuleArtifact::read(path)?.build(name, tag, instrument, parameters)
    }

    /// Identity of the artifact and policy used to build this strategy.
    pub fn identity(&self) -> &ModuleIdentity {
        &self.identity
    }

    /// Lets a signal watcher interrupt guest execution on the paper thread.
    pub fn interrupt_handle(&self) -> ModuleInterrupt {
        ModuleInterrupt(self.guest.engine().clone())
    }

    /// SHA-256 of the exact artifact used to compile both instances.
    pub fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }

    /// Case-sensitive factory name reported by both instances.
    pub fn name(&self) -> &str {
        self.guest.name()
    }

    fn deliver(
        &mut self,
        ctx: &Context<'_>,
        event: &Event,
        actions: &mut Actions,
    ) -> Result<(), RuntimeError> {
        match event {
            Event::Order(_) | Event::Timer(_) => self.allowance.charge(ctx.now())?,
            Event::Market(_) => {}
        }
        let current = ctx.rules(self.instrument);
        let delta = if self.previous_rule == Some(current) {
            RuleDelta::Unchanged
        } else {
            current.map_or(RuleDelta::Clear, RuleDelta::Replace)
        };
        encode_event(&mut self.input, delta, event)
            .map_err(|e| RuntimeError::Strategy(e.to_string()))?;
        self.guest.event(&self.input, &mut self.output)?;
        decode_actions(&self.output, &mut self.orders, &mut self.timers)
            .map_err(|e| RuntimeError::Strategy(e.to_string()))?;
        self.authority
            .apply(self.instrument, &self.orders, &self.timers, actions)
            .map_err(|cause| RuntimeError::Strategy(cause.to_owned()))?;
        self.previous_rule = Some(current);
        Ok(())
    }
}

impl Strategy for ModuleStrategy {
    fn on_event(&mut self, ctx: &Context<'_>, event: &Event, actions: &mut Actions) {
        if self.failure.is_some() {
            return;
        }
        if let Err(error) = self.deliver(ctx, event, actions) {
            let kind = match event {
                Event::Market(_) => "market",
                Event::Order(_) => "order report",
                Event::Timer(_) => "timer",
            };
            let name = self.name();
            let now = ctx.now().as_nanos();
            self.failure = Some(match error {
                RuntimeError::Engine(cause) => CallbackFailure::Engine(format!(
                    "engine error {name:?} event ({kind} at {now} ns): {cause}"
                )),
                RuntimeError::Strategy(cause) => CallbackFailure::Strategy(format!(
                    "strategy failure {name:?} event ({kind} at {now} ns): {cause}"
                )),
            });
        }
    }

    fn failure(&self) -> Option<&CallbackFailure> {
        self.failure.as_ref()
    }
}

#[derive(Default)]
struct OrderAuthority {
    issued: BTreeSet<ClientOrderId>,
    scratch: Option<Actions>,
}

impl OrderAuthority {
    fn apply(
        &mut self,
        instrument: InstrumentId,
        orders: &[OrderAction],
        timers: &[TimerRequest],
        sink: &mut Actions,
    ) -> Result<(), &'static str> {
        if orders.is_empty() && timers.is_empty() {
            return Ok(());
        }
        let mut placed = BTreeSet::new();
        sink.try_batch(&mut self.scratch, |batch| {
            for &request in orders {
                let target = match request {
                    OrderAction::Place { order, .. } => Some(order.instrument),
                    OrderAction::Modify { instrument, .. }
                    | OrderAction::Cancel { instrument, .. } => Some(instrument),
                    OrderAction::CancelAll { instrument } => instrument,
                };
                if target.is_some_and(|id| id != instrument) {
                    return Err("order request targets a foreign instrument");
                }
                match request {
                    OrderAction::Place { cloid, order } => {
                        if batch.place(order) != cloid {
                            return Err("predicted placement ID differs from engine allocation");
                        }
                        if self.issued.contains(&cloid) || !placed.insert(cloid) {
                            return Err("placement ID has already been issued");
                        }
                    }
                    OrderAction::Modify { cloid, .. } | OrderAction::Cancel { cloid, .. }
                        if !self.issued.contains(&cloid) && !placed.contains(&cloid) =>
                    {
                        return Err("order request targets an ID the engine never issued");
                    }
                    OrderAction::Modify {
                        instrument,
                        cloid,
                        px,
                        qty,
                    } => batch.modify(instrument, cloid, px, qty),
                    OrderAction::Cancel { instrument, cloid } => batch.cancel(instrument, cloid),
                    OrderAction::CancelAll { instrument } => batch.cancel_all(instrument),
                }
            }
            for timer in timers {
                batch.set_timer(timer.at, timer.id);
            }
            Ok(())
        })?;
        self.issued.extend(placed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hl_strategy::StrategyHost;
    use hl_types::{
        CancelReason, OrderEvent, OrderEventKind, OrderSpec, Px, Qty, Side, TimeInForce,
        TimerEvent, TimerId, Timestamp,
    };

    #[test]
    fn session_runtime_version_matches_the_locked_engine() {
        let package = format!("name = \"wasmtime\"\nversion = \"{WASMTIME_VERSION}\"\n");
        assert!(include_str!("../../../Cargo.lock").contains(&package));
    }

    const INST: InstrumentId = InstrumentId::new(0x10001);
    const NOW: Timestamp = Timestamp::from_millis(7);

    #[derive(Default)]
    struct BatchProbe {
        authority: OrderAuthority,
        bad: Option<OrderAction>,
        result: Option<Result<(), &'static str>>,
    }

    fn place() -> OrderAction {
        OrderAction::Place {
            cloid: ClientOrderId::from_parts(3, INST, NOW, 0),
            order: OrderSpec {
                instrument: INST,
                side: Side::Buy,
                px: Px::from_e8(17),
                qty: Qty::from_e8(13),
                tif: TimeInForce::Alo,
                reduce_only: false,
            },
        }
    }

    impl Strategy for BatchProbe {
        fn on_event(&mut self, _: &Context<'_>, event: &Event, sink: &mut Actions) {
            let OrderAction::Place { cloid, .. } = place() else {
                unreachable!()
            };
            let cancel = OrderAction::Cancel {
                instrument: INST,
                cloid,
            };
            let orders = match event {
                Event::Timer(timer) if timer.id.0 == 0 => {
                    vec![place(), self.bad.expect("bad suffix")]
                }
                Event::Timer(_) => vec![
                    place(),
                    OrderAction::Modify {
                        instrument: INST,
                        cloid,
                        px: Px::ZERO,
                        qty: Qty::ZERO,
                    },
                    cancel,
                ],
                Event::Order(_) => vec![cancel],
                Event::Market(_) => unreachable!(),
            };
            let timers = [TimerRequest {
                at: Timestamp::EPOCH,
                id: TimerId(9),
            }; 2];
            self.result = Some(self.authority.apply(INST, &orders, &timers, sink));
        }
    }

    fn timer(id: u64) -> Event {
        Event::Timer(TimerEvent {
            id: TimerId(id),
            ts_local: NOW,
        })
    }

    #[test]
    fn invalid_suffix_spends_no_id_and_publishes_no_request() {
        let wrong_inst = InstrumentId::new(1); // Same low 16 bits as INST.
        let OrderAction::Place { cloid, order } = place() else {
            unreachable!()
        };
        let invented = ClientOrderId::from_parts(3, INST, NOW, 1);
        for bad in [
            OrderAction::Place { cloid, order },
            OrderAction::Place {
                cloid: invented,
                order: OrderSpec {
                    instrument: wrong_inst,
                    ..order
                },
            },
            OrderAction::Modify {
                instrument: wrong_inst,
                cloid,
                px: Px::ZERO,
                qty: Qty::ZERO,
            },
            OrderAction::Modify {
                instrument: INST,
                cloid: invented,
                px: Px::ZERO,
                qty: Qty::ZERO,
            },
            OrderAction::Cancel {
                instrument: INST,
                cloid: invented,
            },
            OrderAction::Cancel {
                instrument: wrong_inst,
                cloid,
            },
            OrderAction::CancelAll {
                instrument: Some(wrong_inst),
            },
        ] {
            let mut host = StrategyHost::new(
                BatchProbe {
                    bad: Some(bad),
                    ..BatchProbe::default()
                },
                3,
            );
            assert!(host.on_event(&timer(0)).is_empty());
            assert!(host.orders().is_empty());
            assert!(host.strategy().authority.issued.is_empty());
            assert!(host.strategy().result.as_ref().expect("attempt").is_err());

            let actions = host.on_event(&timer(1));
            assert_eq!(actions.order_actions().len(), 3);
            assert_eq!(actions.timer_requests().len(), 2);
            assert_eq!(actions.order_actions()[0], place());
            assert_eq!(host.strategy().result, Some(Ok(())));
            assert_eq!(host.orders().len(), 1);

            let late_cancel = host.on_event(&Event::Order(OrderEvent {
                instrument: INST,
                cloid,
                ts_exch: NOW,
                ts_local: NOW,
                kind: OrderEventKind::Canceled {
                    reason: CancelReason::Requested,
                },
            }));
            assert_eq!(
                late_cancel.order_actions(),
                [OrderAction::Cancel {
                    instrument: INST,
                    cloid
                }]
            );
            assert!(host.orders().is_empty());
        }
    }
}
