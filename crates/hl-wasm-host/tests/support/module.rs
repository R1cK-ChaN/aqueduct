//! Construct small core ABI modules for host and command-line conformance tests.
use wasm_encoder::{
    CodeSection, ConstExpr, DataSection, ExportKind, ExportSection, Function, FunctionSection,
    GlobalType, ImportSection, Instruction as Op, MemorySection, MemoryType, Module as Binary,
    TableSection, TableType, TypeSection, ValType,
};

pub(super) const REPLY: i32 = 1536;
pub(super) const EVENT: u32 = 5;
pub(super) const SLOT: i32 = 32;
pub(super) const INBOX: i32 = 2048;

pub(super) fn body(ops: &[Op<'_>]) -> Function {
    let mut function = Function::new([]);
    for op in ops {
        function.instruction(op);
    }
    function.instruction(&Op::End);
    function
}

pub(super) fn packed(offset: i32, len: u32) -> i64 {
    ((offset as u32 as u64) << 32 | u64::from(len)) as i64
}

pub(super) struct Fixture {
    pub(super) functions: [Function; 6],
    pub(super) memory: MemoryType,
    pub(super) tables: Vec<TableType>,
    pub(super) name_export: &'static str,
    pub(super) version_export: u32,
    pub(super) import_global: bool,
    pub(super) data: Vec<u8>,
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
            import_global: false,
            data: Vec::new(),
        }
    }
}

impl Fixture {
    pub(super) fn encode(&self) -> Vec<u8> {
        let mut binary = Binary::new();
        let mut types = TypeSection::new();
        types.ty().function([], [ValType::I32]);
        types.ty().function([], [ValType::I64]);
        types.ty().function([ValType::I32], [ValType::I32]);
        types.ty().function([ValType::I32], [ValType::I64]);
        binary.section(&types);
        if self.import_global {
            binary.section(ImportSection::new().import(
                "env",
                "unused",
                GlobalType {
                    val_type: ValType::I32,
                    mutable: false,
                    shared: false,
                },
            ));
        }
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
        data.active(0, &ConstExpr::i32_const(REPLY), self.data.iter().copied());
        binary.section(&data);
        binary.finish()
    }
}
