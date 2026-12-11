//! Entry points called by the exported functions in `export_strategy!`.

use std::{cell::RefCell, sync::Once};

use hl_strategy::{Strategy, StrategyFactory, StrategyHost};
use hl_types::InstrumentId;
use hl_wasm_wire::{
    MAX_FRAME, RuleDelta, decode_build, decode_event, encode_actions, encode_build_reply,
};

use crate::diagnostic::{SLOT_BYTES, write_panic};

thread_local! {
    static PANIC: RefCell<[u8; SLOT_BYTES]> = const { RefCell::new([0; SLOT_BYTES]) };
    static INBOX: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static FACTORY: RefCell<Option<Box<dyn GuestFactory>>> = const { RefCell::new(None) };
    static STRATEGY: RefCell<Option<Box<dyn GuestStrategy>>> = const { RefCell::new(None) };
}

trait GuestFactory {
    fn name(&self) -> &'static str;
    fn build(
        &self,
        tag: u8,
        instrument: InstrumentId,
        pairs: &[(String, String)],
        out: &mut Vec<u8>,
    );
}

impl<F: StrategyFactory> GuestFactory for F
where
    F::Strategy: 'static,
{
    fn name(&self) -> &'static str {
        F::NAME
    }

    fn build(
        &self,
        tag: u8,
        instrument: InstrumentId,
        pairs: &[(String, String)],
        out: &mut Vec<u8>,
    ) {
        match StrategyFactory::build(self, instrument, pairs) {
            Ok(built) => {
                encode_build_reply(out, Ok(&built.parameters))
                    .expect("encode canonical parameters");
                STRATEGY.with_borrow_mut(|slot| {
                    *slot = Some(Box::new(GuestHost {
                        instrument,
                        host: StrategyHost::new(built.strategy, tag),
                    }))
                });
            }
            Err(message) => {
                encode_build_reply(out, Err(&message)).expect("encode factory rejection")
            }
        }
    }
}

trait GuestStrategy {
    fn event(&mut self, frame: &[u8], out: &mut Vec<u8>);
}

struct GuestHost<S> {
    instrument: InstrumentId,
    host: StrategyHost<S>,
}

impl<S: Strategy> GuestStrategy for GuestHost<S> {
    fn event(&mut self, frame: &[u8], out: &mut Vec<u8>) {
        let (delta, event) = decode_event(frame).expect("decode event");
        match delta {
            RuleDelta::Unchanged => (),
            RuleDelta::Clear => self.host.set_current_rule(self.instrument, None),
            RuleDelta::Replace(rule) => self.host.set_current_rule(self.instrument, Some(rule)),
        }
        let actions = self.host.on_event(&event);
        encode_actions(out, actions.order_actions(), actions.timer_requests())
            .expect("encode actions");
    }
}

fn range(bytes: &[u8]) -> u64 {
    (u64::from(bytes.as_ptr() as u32) << 32) | u64::from(bytes.len() as u32)
}

/// Installs the panic hook before the factory expression runs.
pub fn panic_slot() -> u32 {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            PANIC.with_borrow_mut(|slot| write_panic(slot, format_args!("{info}")));
        }))
    });
    PANIC.with(|slot| slot.as_ptr() as u32)
}

/// Evaluates the factory expression once for this instance and returns its name.
pub fn name<F: StrategyFactory + 'static>(factory: impl FnOnce() -> F) -> u64
where
    F::Strategy: 'static,
{
    FACTORY.with_borrow_mut(|slot| {
        let factory = slot.get_or_insert_with(|| Box::new(factory()));
        range(factory.name().as_bytes())
    })
}

/// Reserves writable guest memory for the next frame.
pub fn reserve(length: u32) -> u32 {
    assert!(length as usize <= MAX_FRAME, "oversized inbox");
    INBOX.with_borrow_mut(|input| {
        input.resize(length as usize, 0);
        input.as_mut_ptr() as u32
    })
}

fn exchange(length: u32, call: impl FnOnce(&[u8], &mut Vec<u8>)) -> u64 {
    INBOX.with_borrow(|input| {
        assert_eq!(input.len(), length as usize, "inbox length changed");
        OUTPUT.with_borrow_mut(|out| {
            call(input, out);
            range(out)
        })
    })
}

/// Builds this instance's strategy from the inbox and returns the build reply.
pub fn build(length: u32) -> u64 {
    exchange(length, |input, out| {
        let (tag, instrument, pairs) = decode_build(input).expect("decode build");
        let factory = FACTORY
            .with_borrow_mut(Option::take)
            .expect("build once after name");
        factory.build(tag, instrument, &pairs, out);
    })
}

/// Delivers one callback to the guest host and returns its decisions.
pub fn event(length: u32) -> u64 {
    exchange(length, |input, out| {
        STRATEGY
            .with_borrow_mut(|slot| slot.as_mut().expect("event before build").event(input, out));
    })
}
