//! Export a Rust strategy factory for the Aqueduct module ABI (RFC 0013 D2).

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
#[doc(hidden)]
pub mod abi;

#[cfg(any(all(target_arch = "wasm32", target_os = "unknown"), test))]
mod diagnostic;

/// Exports a factory expression on `wasm32-unknown-unknown`. Native builds
/// retain the author's ordinary strategy and tests.
#[macro_export]
macro_rules! export_strategy {
    ($factory:expr $(,)?) => {
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        const _: () = {
            #[unsafe(no_mangle)]
            extern "C" fn aq_abi_version() -> u32 {
                1
            }

            #[unsafe(no_mangle)]
            extern "C" fn aq_panic_slot() -> u32 {
                $crate::abi::panic_slot()
            }

            #[unsafe(no_mangle)]
            extern "C" fn aq_name() -> u64 {
                $crate::abi::name(|| $factory)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aq_reserve(length: u32) -> u32 {
                $crate::abi::reserve(length)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aq_build(length: u32) -> u64 {
                $crate::abi::build(length)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aq_event(length: u32) -> u64 {
                $crate::abi::event(length)
            }
        };
    };
}
