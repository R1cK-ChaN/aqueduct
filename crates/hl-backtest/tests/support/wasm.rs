//! Build the real SDK fixtures once per test process, using the pinned toolchain.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub fn example(name: &str) -> PathBuf {
    static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
    DIRECTORY
        .get_or_init(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .nth(2)
                .expect("workspace above crates/hl-backtest");
            let target = std::env::var_os("CARGO_TARGET_DIR")
                .map_or_else(|| root.join("target"), |path| root.join(path));
            let status = Command::new(env!("CARGO"))
                .current_dir(root)
                .args([
                    "build",
                    "--locked",
                    "--release",
                    "--examples",
                    "-p",
                    "hl-wasm-guest",
                    "--target",
                    "wasm32-unknown-unknown",
                    "--target-dir",
                ])
                .arg(&target)
                .status()
                .expect("build Wasm examples");
            assert!(
                status.success(),
                "install the wasm32-unknown-unknown target"
            );
            target.join("wasm32-unknown-unknown/release/examples")
        })
        .join(format!("{name}.wasm"))
}
