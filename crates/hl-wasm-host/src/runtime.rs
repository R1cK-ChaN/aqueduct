//! Import-free, synchronous Wasmtime execution under RFC 0013's core-v1 policy.

use hl_wasm_wire::MAX_FRAME;
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::ops::Range;
use std::path::Path;
use wasmparser::{Parser, Payload, RefType};
use wasmtime::{
    Config, Engine, Instance, Memory, Module, OptLevel, Store, StoreLimits, StoreLimitsBuilder,
    Strategy, TypedFunc, WasmBacktraceDetails, WasmFeatures,
};

const MODULE_BYTES: usize = 16 * 1024 * 1024;
const MEMORY_BYTES: usize = 256 * 1024 * 1024;
const TABLE_ELEMENTS: usize = 65_536;
const BUILD_FUEL: u64 = 1_000_000_000;
const EVENT_FUEL: u64 = 100_000_000;
const PANIC_TEXT: usize = 1024;

/// A local engine or file failure, or a rejected module.
#[derive(Debug)]
pub enum RuntimeError {
    /// A local I/O, configuration or allocation error.
    Engine(String),
    /// The module violated an ABI requirement or trapped.
    Strategy(String),
}

impl fmt::Display for RuntimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Engine(message) | Self::Strategy(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for RuntimeError {}

impl From<wasmparser::BinaryReaderError> for RuntimeError {
    fn from(error: wasmparser::BinaryReaderError) -> Self {
        Self::Strategy(error.to_string().escape_debug().to_string())
    }
}

impl RuntimeError {
    fn wasm(error: wasmtime::Error) -> Self {
        // Wasmtime uses rustix directly for mmap and mprotect on Unix.
        #[cfg(unix)]
        let os_error = error.is::<rustix::io::Errno>();
        #[cfg(not(unix))]
        let os_error = false;
        if os_error || error.is::<wasmtime::OutOfMemory>() || error.is::<io::Error>() {
            Self::Engine(error.root_cause().to_string())
        } else {
            Self::Strategy(error.root_cause().to_string().escape_debug().to_string())
        }
    }
}

/// One admitted artifact. Both stores are instantiated from this compiled module.
#[derive(Clone)]
pub struct CompiledModule {
    module: Module,
    digest: [u8; 32],
}

impl fmt::Debug for CompiledModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompiledModule")
            .field("sha256", &self.digest)
            .finish_non_exhaustive()
    }
}

impl CompiledModule {
    /// Read at most the profile limit plus one byte and compile exactly the bytes hashed.
    pub fn load(path: &Path) -> Result<Self, RuntimeError> {
        let read = || -> io::Result<Vec<u8>> {
            let mut bytes = Vec::new();
            File::open(path)?
                .take(MODULE_BYTES as u64 + 1)
                .read_to_end(&mut bytes)?;
            Ok(bytes)
        };
        let bytes = read().map_err(|error| RuntimeError::Engine(error.to_string()))?;
        Self::compile(&bytes)
    }

    /// SHA-256 of the complete binary passed to the compiler.
    pub fn sha256(&self) -> &[u8; 32] {
        &self.digest
    }

    pub(crate) fn compile(bytes: &[u8]) -> Result<Self, RuntimeError> {
        admit(bytes)?;
        let mut config = Config::new();
        config
            .target(env!("HL_WASM_TARGET"))
            .map_err(|e| RuntimeError::Engine(e.to_string()))?
            .wasm_features(WasmFeatures::all(), false)
            .wasm_features(
                WasmFeatures::WASM2 - (WasmFeatures::SIMD | WasmFeatures::GC_TYPES),
                true,
            )
            .strategy(Strategy::Cranelift)
            .cranelift_opt_level(OptLevel::Speed)
            .cranelift_nan_canonicalization(true)
            .consume_fuel(true)
            .memory_init_cow(false)
            .epoch_interruption(false)
            .max_wasm_stack(524_288)
            .wasm_backtrace_details(WasmBacktraceDetails::Disable)
            .wasm_backtrace_max_frames(None);
        let engine = Engine::new(&config).map_err(|e| RuntimeError::Engine(e.to_string()))?;
        let module = Module::from_binary(&engine, bytes).map_err(RuntimeError::wasm)?;
        Ok(Self {
            module,
            digest: Sha256::digest(bytes).into(),
        })
    }

    pub(crate) fn instantiate(&self) -> Result<Guest, RuntimeError> {
        Guest::new(&self.module)
    }
}

// Wasmtime validates instructions, types and section order. Inspect declarations even
// when unexported: a module may hide a second table or memory from its export list.
fn admit(bytes: &[u8]) -> Result<(), RuntimeError> {
    if bytes.len() > MODULE_BYTES {
        return Err(RuntimeError::Strategy("module exceeds 16 MiB".into()));
    }
    if !Parser::is_core_wasm(bytes) {
        return Err(RuntimeError::Strategy("expected a core Wasm binary".into()));
    }
    let mut has_memory = false;
    for payload in Parser::new(0).parse_all(bytes) {
        match payload? {
            Payload::ImportSection(imports) if imports.count() != 0 => {
                return Err(RuntimeError::Strategy(
                    "module imports are forbidden".into(),
                ));
            }
            Payload::StartSection { .. } => {
                return Err(RuntimeError::Strategy(
                    "module start section is forbidden".into(),
                ));
            }
            Payload::MemorySection(memories) => {
                if memories.count() != 1 {
                    return Err(RuntimeError::Strategy("expected one linear memory".into()));
                }
                for memory in memories {
                    let memory = memory?;
                    if memory.memory64
                        || memory.shared
                        || memory.page_size_log2() != 16
                        || memory.initial > (MEMORY_BYTES / 65_536) as u64
                    {
                        return Err(RuntimeError::Strategy(
                            "memory is outside the core-v1 limits".into(),
                        ));
                    }
                }
                has_memory = true;
            }
            Payload::TableSection(tables) => {
                if tables.count() > 1 {
                    return Err(RuntimeError::Strategy(
                        "at most one table is permitted".into(),
                    ));
                }
                for table in tables {
                    let table = table?.ty;
                    if table.table64
                        || table.shared
                        || table.element_type != RefType::FUNCREF
                        || table.initial > TABLE_ELEMENTS as u64
                    {
                        return Err(RuntimeError::Strategy(
                            "table is outside the core-v1 limits".into(),
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    if !has_memory {
        return Err(RuntimeError::Strategy("expected one linear memory".into()));
    }
    Ok(())
}

pub(crate) struct Guest {
    store: Store<StoreLimits>,
    memory: Memory,
    slot: Range<usize>,
    reserve: TypedFunc<u32, u32>,
    build: TypedFunc<u32, u64>,
    event: TypedFunc<u32, u64>,
    name: String,
}

impl fmt::Debug for Guest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Guest")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl Guest {
    fn new(module: &Module) -> Result<Self, RuntimeError> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MEMORY_BYTES)
            .table_elements(TABLE_ELEMENTS)
            .instances(1)
            .memories(1)
            .tables(1)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::try_new(module.engine(), limits).map_err(RuntimeError::wasm)?;
        store.limiter(|s| s);
        store.set_fuel(BUILD_FUEL).map_err(RuntimeError::wasm)?;
        let instance = Instance::new(&mut store, module, &[]).map_err(RuntimeError::wasm)?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| RuntimeError::Strategy("missing or mistyped memory export".into()))?;
        macro_rules! export {
            ($name:literal, $arg:ty, $ret:ty) => {
                instance
                    .get_typed_func::<$arg, $ret>(&mut store, $name)
                    .map_err(|error| match RuntimeError::wasm(error) {
                        RuntimeError::Strategy(_) => RuntimeError::Strategy(
                            concat!("missing or mistyped ", $name, " export").into(),
                        ),
                        engine => engine,
                    })?
            };
        }
        let version = export!("aq_abi_version", (), u32);
        let slot = export!("aq_panic_slot", (), u32);
        let name = export!("aq_name", (), u64);
        let reserve = export!("aq_reserve", u32, u32);
        let build = export!("aq_build", u32, u64);
        let event = export!("aq_event", u32, u64);
        if version.call(&mut store, ()).map_err(RuntimeError::wasm)? != 1 {
            return Err(RuntimeError::Strategy("expected ABI version 1".into()));
        }
        let offset = slot.call(&mut store, ()).map_err(RuntimeError::wasm)?;
        let slot = checked_range(offset, PANIC_TEXT + 4, memory.data_size(&store))?;
        let mut guest = Self {
            store,
            memory,
            slot,
            reserve,
            build,
            event,
            name: String::new(),
        };
        guest.clear_slot();
        let range = name.call(&mut guest.store, ()).map_err(|e| guest.trap(e))?;
        let raw = guest.result(range)?;
        let name = std::str::from_utf8(raw)
            .ok()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                RuntimeError::Strategy("expected a nonempty UTF-8 factory name".into())
            })?;
        let mut owned = String::new();
        owned
            .try_reserve_exact(name.len())
            .map_err(|e| RuntimeError::Engine(e.to_string()))?;
        owned.push_str(name);
        guest.name = owned;
        Ok(guest)
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn build(&mut self, input: &[u8], output: &mut Vec<u8>) -> Result<(), RuntimeError> {
        self.exchange(input, output, false)
    }

    pub(crate) fn event(&mut self, input: &[u8], output: &mut Vec<u8>) -> Result<(), RuntimeError> {
        self.store
            .set_fuel(EVENT_FUEL)
            .map_err(RuntimeError::wasm)?;
        self.exchange(input, output, true)
    }

    fn exchange(
        &mut self,
        input: &[u8],
        output: &mut Vec<u8>,
        event: bool,
    ) -> Result<(), RuntimeError> {
        if input.len() > MAX_FRAME {
            return Err(RuntimeError::Strategy("input frame exceeds 1 MiB".into()));
        }
        let len = input.len() as u32;
        self.clear_slot();
        let offset = self
            .reserve
            .call(&mut self.store, len)
            .map_err(|e| self.trap(e))?;
        let inbox = self.frame_range(offset, input.len())?;
        self.memory.data_mut(&mut self.store)[inbox].copy_from_slice(input);
        self.clear_slot();
        let function = if event { &self.event } else { &self.build };
        let packed = function
            .call(&mut self.store, len)
            .map_err(|e| self.trap(e))?;
        let result = self.result(packed)?;
        output.clear();
        output
            .try_reserve(result.len())
            .map_err(|e| RuntimeError::Engine(e.to_string()))?;
        output.extend_from_slice(result);
        Ok(())
    }

    fn clear_slot(&mut self) {
        self.memory.data_mut(&mut self.store)[self.slot.start..self.slot.start + 4].fill(0);
    }

    fn trap(&self, error: wasmtime::Error) -> RuntimeError {
        let mut reason = RuntimeError::wasm(error);
        if let RuntimeError::Strategy(cause) = &mut reason {
            let slot = &self.memory.data(&self.store)[self.slot.clone()];
            let (length, text) = slot.split_first_chunk::<4>().expect("checked slot size");
            let length = u32::from_le_bytes(*length) as usize;
            if let Some(message) = text.get(..length).and_then(|s| std::str::from_utf8(s).ok())
                && !message.is_empty()
            {
                cause.push_str(": ");
                cause.extend(message.escape_debug());
            }
        }
        reason
    }

    fn result(&self, packed: u64) -> Result<&[u8], RuntimeError> {
        let range = self.frame_range((packed >> 32) as u32, packed as u32 as usize)?;
        Ok(&self.memory.data(&self.store)[range])
    }

    fn frame_range(&self, offset: u32, length: usize) -> Result<Range<usize>, RuntimeError> {
        if length > MAX_FRAME {
            return Err(RuntimeError::Strategy("frame exceeds 1 MiB".into()));
        }
        let range = checked_range(offset, length, self.memory.data_size(&self.store))?;
        if !range.is_empty() && range.start < self.slot.end && self.slot.start < range.end {
            return Err(RuntimeError::Strategy("frame overlaps panic slot".into()));
        }
        Ok(range)
    }
}

fn checked_range(
    offset: u32,
    length: usize,
    memory_size: usize,
) -> Result<Range<usize>, RuntimeError> {
    let end = u64::from(offset)
        .checked_add(length as u64)
        .filter(|&end| end <= memory_size as u64)
        .ok_or_else(|| RuntimeError::Strategy("range outside linear memory".into()))?;
    Ok(offset as usize..end as usize)
}

#[cfg(test)]
mod tests;
