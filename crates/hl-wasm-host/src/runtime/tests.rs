//! Synthetic ABI modules with one declaration or function body varied per test.

use super::*;
use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, DataSection, EntityType, ExportKind, ExportSection,
    Function, FunctionSection, HeapType, ImportSection, Instruction as Op, MemArg, MemorySection,
    MemoryType, Module as Binary, RefType as Element, StartSection, TableSection, TableType,
    TypeSection, ValType,
};

const EVENT: u32 = 5;
const SLOT: i32 = 32;
const INBOX: i32 = 2048;

fn body(ops: &[Op<'_>]) -> Function {
    let mut function = Function::new([]);
    for op in ops {
        function.instruction(op);
    }
    function.instruction(&Op::End);
    function
}

fn packed(offset: i32, len: u32) -> i64 {
    ((offset as u32 as u64) << 32 | u64::from(len)) as i64
}

struct Fixture {
    functions: [Function; 6],
    memory: MemoryType,
    tables: Vec<TableType>,
    name_export: &'static str,
    version_export: u32,
}

impl Default for Fixture {
    fn default() -> Self {
        Self {
            functions: [
                body(&[Op::I32Const(1)]),
                body(&[Op::I32Const(SLOT)]),
                body(&[Op::I64Const(packed(0, 4))]),
                body(&[Op::I32Const(INBOX)]),
                body(&[Op::I64Const(packed(INBOX, 5))]),
                body(&[Op::I64Const(packed(INBOX, 8))]),
            ],
            memory: MemoryType {
                minimum: 1,
                maximum: None,
                memory64: false,
                shared: false,
                page_size_log2: None,
            },
            tables: Vec::new(),
            name_export: "aq_name",
            version_export: 0,
        }
    }
}

impl Fixture {
    fn encode(&self) -> Vec<u8> {
        let mut binary = Binary::new();
        let mut types = TypeSection::new();
        types.ty().function([], [ValType::I32]);
        types.ty().function([], [ValType::I64]);
        types.ty().function([ValType::I32], [ValType::I32]);
        types.ty().function([ValType::I32], [ValType::I64]);
        binary.section(&types);
        let mut functions = FunctionSection::new();
        for signature in [0, 0, 1, 2, 3, 3] {
            functions.function(signature);
        }
        binary.section(&functions);
        if !self.tables.is_empty() {
            let mut tables = TableSection::new();
            for table in &self.tables {
                tables.table(*table);
            }
            binary.section(&tables);
        }
        binary.section(MemorySection::new().memory(self.memory));
        let mut exports = ExportSection::new();
        exports.export("memory", ExportKind::Memory, 0);
        exports.export("aq_abi_version", ExportKind::Func, self.version_export);
        exports.export("aq_panic_slot", ExportKind::Func, 1);
        exports.export(self.name_export, ExportKind::Func, 2);
        exports.export("aq_reserve", ExportKind::Func, 3);
        exports.export("aq_build", ExportKind::Func, 4);
        exports.export("aq_event", ExportKind::Func, EVENT);
        exports.export("unused_export", ExportKind::Func, 0);
        binary.section(&exports);
        let mut code = CodeSection::new();
        for function in &self.functions {
            code.function(function);
        }
        binary.section(&code);
        let mut data = DataSection::new();
        data.active(0, &ConstExpr::i32_const(0), *b"test");
        data.active(0, &ConstExpr::i32_const(SLOT + 4), *b"oh\nno!");
        binary.section(&data);
        binary.finish()
    }

    fn start(&self) -> Result<Guest, RuntimeError> {
        CompiledModule::compile(&self.encode())?.instantiate()
    }
}

fn funcref_table() -> TableType {
    TableType {
        element_type: Element::FUNCREF,
        table64: false,
        minimum: 1,
        maximum: None,
        shared: false,
    }
}

fn rejected<T: fmt::Debug>(result: Result<T, RuntimeError>, expected: &str) {
    match result.expect_err("expected a strategy error") {
        RuntimeError::Strategy(message) => assert!(message.contains(expected), "{message}"),
        other => panic!("unexpected engine error: {other}"),
    }
}

#[test]
fn admits_and_hashes_one_binary_and_copies_reused_memory() {
    let bytes = Fixture::default().encode();
    let module = CompiledModule::compile(&bytes).expect("admit");
    assert_eq!(module.sha256()[..], Sha256::digest(bytes)[..]);
    let mut instance = module.instantiate().expect("instantiate");
    assert_eq!(instance.name(), "test");
    let mut out = Vec::new();
    instance.build(&[1, 2, 3, 4, 5], &mut out).expect("build");
    assert_eq!(out, [1, 2, 3, 4, 5]);
    instance.event(&[9; 8], &mut out).expect("event");
    assert_eq!(out, [9; 8]);
}

#[test]
fn admits_only_small_import_free_core_modules_without_start() {
    rejected(admit(&vec![0; MODULE_BYTES + 1]), "16 MiB");
    rejected(admit(b"(module)"), "core Wasm binary");
    rejected(admit(b"\0asm\x0d\0\x01\0"), "core Wasm binary");
    let mut binary = Binary::new();
    binary.section(ImportSection::new().import("env", "unused", EntityType::Function(0)));
    rejected(admit(&binary.finish()), "imports");
    let mut binary = Binary::new();
    binary.section(&StartSection { function_index: 0 });
    rejected(admit(&binary.finish()), "start section");
    rejected(admit(&Binary::new().finish()), "one linear memory");

    let mut f = Fixture::default();
    f.memory.minimum = (MEMORY_BYTES / 65_536 + 1) as u64;
    rejected(admit(&f.encode()), "memory");
    f.memory.minimum = 1;
    f.memory.page_size_log2 = Some(0);
    rejected(admit(&f.encode()), "memory");
    f.memory.page_size_log2 = None;
    f.memory.shared = true;
    f.memory.maximum = Some(2);
    rejected(admit(&f.encode()), "memory");
    f.memory.shared = false;
    f.memory.memory64 = true;
    rejected(admit(&f.encode()), "memory");
}

#[test]
fn admits_only_a_single_bounded_wasm32_funcref_table_even_when_unexported() {
    let mut f = Fixture {
        tables: vec![funcref_table()],
        ..Default::default()
    };
    f.start().expect("unexported table permitted");
    f.tables[0].minimum = TABLE_ELEMENTS as u64 + 1;
    rejected(admit(&f.encode()), "table");
    f.tables[0] = TableType {
        table64: true,
        ..funcref_table()
    };
    rejected(admit(&f.encode()), "table");
    f.tables[0] = TableType {
        element_type: Element::EXTERNREF,
        ..funcref_table()
    };
    rejected(admit(&f.encode()), "table");
    f.tables = vec![funcref_table(); 2];
    rejected(admit(&f.encode()), "table");
}

#[test]
fn requires_each_signature_version_and_valid_slot_and_name() {
    let mut f = Fixture {
        name_export: "unused",
        ..Default::default()
    };
    rejected(f.start(), "aq_name");
    f.name_export = "aq_name";
    f.version_export = 2;
    rejected(f.start(), "aq_abi_version");
    f.version_export = 0;
    f.functions[0] = body(&[Op::I32Const(2)]);
    rejected(f.start(), "ABI version");
    f.functions[0] = body(&[Op::I32Const(1)]);
    f.functions[1] = body(&[Op::I32Const(-4)]);
    rejected(f.start(), "outside");
    f.functions[1] = body(&[Op::I32Const(SLOT)]);
    f.functions[2] = body(&[Op::I64Const(0)]);
    rejected(f.start(), "factory name");
    f.functions[2] = body(&[Op::I64Const(packed(SLOT, 1))]);
    rejected(f.start(), "panic slot");
}

#[test]
fn rejects_disabled_simd_before_instantiation() {
    let mut f = Fixture::default();
    f.functions[5] = body(&[Op::V128Const(0), Op::Drop, Op::I64Const(0)]);
    rejected(f.start(), "SIMD");
}

#[test]
fn validates_inbox_and_reply_around_every_guest_entry() {
    let mut f = Fixture::default();
    for (offset, reason) in [(SLOT - 1, "overlaps"), (-1, "outside")] {
        f.functions[3] = body(&[Op::I32Const(offset)]);
        rejected(
            f.start()
                .expect("instantiate")
                .event(b"aa", &mut Vec::new()),
            reason,
        );
    }
    f.functions[3] = body(&[Op::I32Const(INBOX)]);
    for (range, reason) in [
        (packed(SLOT + 1027, 2), "overlaps"),
        (packed(-2, 4), "outside"),
        (packed(0, MAX_FRAME as u32 + 1), "exceeds"),
    ] {
        f.functions[5] = body(&[Op::I64Const(range)]);
        rejected(
            f.start().expect("instantiate").event(b"a", &mut Vec::new()),
            reason,
        );
    }
    rejected(
        f.start()
            .expect("instantiate")
            .build(&vec![0; MAX_FRAME + 1], &mut Vec::new()),
        "exceeds",
    );
}

#[test]
fn both_declared_and_profile_limits_trap_even_if_grow_result_is_ignored() {
    let mut f = Fixture::default();
    for (pages, maximum) in [(1, Some(1)), (4096, None)] {
        f.memory.maximum = maximum;
        f.functions[5] = body(&[
            Op::I32Const(pages),
            Op::MemoryGrow(0),
            Op::Drop,
            Op::I64Const(0),
        ]);
        rejected(
            f.start().expect("instantiate").event(b"", &mut Vec::new()),
            "memory",
        );
    }
    f.tables.push(funcref_table());
    f.functions[5] = body(&[
        Op::RefNull(HeapType::FUNC),
        Op::I32Const(65_536),
        Op::TableGrow(0),
        Op::Drop,
        Op::I64Const(0),
    ]);
    rejected(
        f.start().expect("instantiate").event(b"", &mut Vec::new()),
        "table",
    );
}

#[test]
fn event_fuel_and_stack_trap() {
    let mut f = Fixture::default();
    f.functions[5] = body(&[
        Op::Loop(BlockType::Empty),
        Op::Br(0),
        Op::End,
        Op::I64Const(0),
    ]);
    rejected(
        f.start().expect("instantiate").event(b"", &mut Vec::new()),
        "fuel",
    );
    f.functions[5] = body(&[Op::LocalGet(0), Op::Call(EVENT)]);
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            rejected(
                f.start().expect("instantiate").event(b"", &mut Vec::new()),
                "stack",
            );
        })
        .expect("spawn test")
        .join()
        .expect("join test");
}

fn write_length(length: i32) -> [Op<'static>; 3] {
    [
        Op::I32Const(SLOT),
        Op::I32Const(length),
        Op::I32Store(MemArg {
            offset: 0,
            align: 2,
            target: Default::default(),
            ordering: None,
        }),
    ]
}

#[test]
fn panic_text_is_bounded_utf8_escaped_and_cleared_before_each_call() {
    let mut f = Fixture::default();
    let mut ops = write_length(6).to_vec();
    ops.push(Op::Unreachable);
    f.functions[5] = body(&ops);
    let mut guest = f.start().expect("instantiate");
    let reason = guest
        .event(b"", &mut Vec::new())
        .expect_err("trap")
        .to_string();
    assert!(
        reason.contains("unreachable") && reason.ends_with(r"oh\nno!"),
        "{reason}"
    );
    assert_eq!(reason.lines().count(), 1);
    for length in [0, -1, 1025] {
        let mut ops = write_length(length).to_vec();
        ops.push(Op::Unreachable);
        f.functions[5] = body(&ops);
        let reason = f
            .start()
            .expect("instantiate")
            .event(b"", &mut Vec::new())
            .expect_err("trap")
            .to_string();
        assert!(
            reason.contains("unreachable") && !reason.contains("oh"),
            "{reason}"
        );
    }
    let mut ops = write_length(6).to_vec();
    ops.push(Op::I32Const(INBOX));
    f.functions[3] = body(&ops);
    f.functions[5] = body(&[Op::Unreachable]);
    let reason = f
        .start()
        .expect("instantiate")
        .event(b"", &mut Vec::new())
        .expect_err("trap")
        .to_string();
    assert!(!reason.contains("oh"));
}

#[test]
fn returned_allocation_errors_belong_to_the_engine() {
    assert!(matches!(
        RuntimeError::wasm(wasmtime::OutOfMemory::new(4096).into()),
        RuntimeError::Engine(_)
    ));
    #[cfg(unix)]
    assert!(matches!(
        RuntimeError::wasm(wasmtime::Error::from(rustix::io::Errno::NOMEM).context("mmap")),
        RuntimeError::Engine(_)
    ));
}

#[test]
fn build_helpers_share_initial_fuel_and_each_event_starts_fresh() {
    let mut guest = Fixture::default().start().expect("instantiate");
    let after_name = guest.store.get_fuel().expect("metering enabled");
    assert!(after_name < BUILD_FUEL);
    let mut out = Vec::new();
    guest.build(&[1; 8], &mut out).expect("build");
    let after_build = guest.store.get_fuel().expect("metering enabled");
    assert!(after_build < after_name);
    guest.event(&[2; 8], &mut out).expect("event");
    let after_event = guest.store.get_fuel().expect("metering enabled");
    assert!(after_event < EVENT_FUEL);
    guest.event(&[3; 8], &mut out).expect("second event");
    assert_eq!(
        guest.store.get_fuel().expect("metering enabled"),
        after_event
    );
}

#[test]
fn ranges_use_current_memory_after_a_guest_grow() {
    let mut f = Fixture::default();
    f.functions[3] = body(&[
        Op::I32Const(1),
        Op::MemoryGrow(0),
        Op::Drop,
        Op::I32Const(65_536),
    ]);
    f.functions[5] = body(&[Op::I64Const(packed(65_536, 3))]);
    let mut output = Vec::new();
    f.start()
        .expect("instantiate")
        .event(b"new", &mut output)
        .expect("new inbox");
    assert_eq!(output, b"new");
}

#[test]
fn invalid_utf8_in_the_slot_does_not_displace_the_trap_reason() {
    let mut f = Fixture::default();
    let mut ops = write_length(1).to_vec();
    ops.extend([
        Op::I32Const(SLOT + 4),
        Op::I32Const(255),
        Op::I32Store8(MemArg {
            offset: 0,
            align: 0,
            target: Default::default(),
            ordering: None,
        }),
        Op::Unreachable,
    ]);
    f.functions[5] = body(&ops);
    let reason = f
        .start()
        .expect("instantiate")
        .event(b"", &mut Vec::new())
        .expect_err("trap")
        .to_string();
    assert!(reason.contains("unreachable"));
    assert!(!reason.contains(char::REPLACEMENT_CHARACTER));
}
