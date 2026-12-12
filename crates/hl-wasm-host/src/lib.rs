//! Engine-side admission and execution of RFC 0013 strategy modules.
//!
//! Load and drive a module on a thread with at least 8 MiB of native stack.

mod adapter;
mod allowance;
mod runtime;

pub use adapter::{ModuleArtifact, ModuleError, ModuleInterrupt, ModuleStrategy};
