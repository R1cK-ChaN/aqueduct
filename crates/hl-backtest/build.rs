//! Bind private decoded files to the sources that produce and read them.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

fn hash_source(path: &Path, input: &mut impl Write) -> io::Result<()> {
    if path.is_dir() {
        let mut entries = fs::read_dir(path)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()?;
        entries.sort();
        for entry in entries {
            hash_source(&entry, input)?;
        }
    } else {
        let bytes = fs::read(path)?;
        writeln!(input, "{} {}", path.display(), bytes.len())?;
        input.write_all(&bytes)?;
    }
    Ok(())
}

fn identity() -> io::Result<String> {
    let mut child = Command::new("sha256sum")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let input = child.stdin.as_mut().expect("piped stdin");
    for path in [
        "../../Cargo.lock",
        "../../Cargo.toml",
        "../hl-types/Cargo.toml",
        "../hl-types/src",
        "../hl-codec/Cargo.toml",
        "../hl-codec/src",
        "../hl-run/Cargo.toml",
        "../hl-run/src/recording.rs",
        "Cargo.toml",
        "build.rs",
        "src/recording.rs",
        "src/recording",
    ] {
        println!("cargo::rerun-if-changed={path}");
        hash_source(Path::new(path), input)
            .map_err(|error| io::Error::other(format!("{path}: {error}")))?;
    }
    let result = child.wait_with_output()?;
    let text = String::from_utf8_lossy(&result.stdout);
    let digest = text.split_ascii_whitespace().next().unwrap_or_default();
    if !result.status.success()
        || digest.len() != 64
        || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(io::Error::other("invalid digest from sha256sum"));
    }
    Ok(digest.to_owned())
}

fn main() {
    match identity() {
        Ok(digest) => println!("cargo::rustc-env=HL_DECODER={digest}"),
        Err(error) => {
            println!("cargo::rerun-if-env-changed=PATH");
            println!("cargo::rustc-env=HL_DECODER_ERROR=sha256sum: {error}");
        }
    }
}
