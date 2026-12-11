//! Give the runtime the build target used for Cranelift code generation.

fn main() {
    let target = std::env::var("TARGET").expect("Cargo sets TARGET in build scripts");
    println!("cargo:rustc-env=HL_WASM_TARGET={target}");
}
