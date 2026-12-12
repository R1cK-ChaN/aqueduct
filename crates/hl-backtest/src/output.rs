//! Manifest paths and publication of completed backtest files.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use hl_run::pnl::AccountInterval;
use hl_run::session::{ManifestEntry, Session};

use crate::recording::{Recording, sha256_file_checked};

pub(crate) fn manifest(recording: &Recording, output: &Path) -> io::Result<Vec<ManifestEntry>> {
    let output = std::path::absolute(output)?;
    let directory = output
        .parent()
        .ok_or_else(|| io::Error::other("expected session file name"))?;
    let prefix = path_to_working_directory(&directory.canonicalize()?)?;
    recording
        .files
        .iter()
        .enumerate()
        .map(|(index, (path, file_seq))| {
            // Keep absolute paths absolute. All relative inputs gain the same
            // prefix, preserving the original path ordering on tied headers.
            let mut name = PathBuf::new();
            if path.components().next() == Some(Component::CurDir) {
                name.push(".");
            }
            name.push(&prefix);
            name.push(path);
            Ok(ManifestEntry {
                path: name
                    .to_str()
                    .ok_or_else(|| io::Error::other("session manifest paths must be UTF-8"))?
                    .to_owned(),
                file_seq: *file_seq,
                sha256: sha256_file_checked(
                    path,
                    recording.file_stamps.get(index).ok_or_else(|| {
                        io::Error::other("recording is missing a verified raw file identity")
                    })?,
                )
                .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?,
            })
        })
        .collect()
}

fn path_to_working_directory(directory: &Path) -> io::Result<PathBuf> {
    let cwd = std::env::current_dir()?;
    let shared = directory
        .ancestors()
        .find(|ancestor| cwd.starts_with(ancestor))
        .ok_or_else(|| {
            io::Error::other("working and session directories have no common ancestor")
        })?;
    let mut prefix: PathBuf = directory
        .strip_prefix(shared)
        .expect("ancestor")
        .components()
        .map(|_| "..")
        .collect();
    prefix.push(cwd.strip_prefix(shared).expect("ancestor"));
    Ok(prefix)
}

pub(crate) fn require_unused(path: &Path) -> io::Result<()> {
    require_absent(path)?;
    require_absent(&part_path(path))
}

fn require_absent(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", path.display()),
        )),
    }
}

fn part_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(".part");
    PathBuf::from(name)
}

pub(crate) fn check_paths(session: &Path, account: &Path) -> Result<(), String> {
    let resolve = |path: &Path| -> Option<PathBuf> {
        let path = std::path::absolute(path).ok()?;
        Some(path.parent()?.canonicalize().ok()?.join(path.file_name()?))
    };
    let session = resolve(session).unwrap_or_else(|| session.to_owned());
    let account = resolve(account).unwrap_or_else(|| account.to_owned());
    if session == account || part_path(&session) == account || part_path(&account) == session {
        return Err(
            "--session-out and --account-out must use distinct output and .part paths".into(),
        );
    }
    Ok(())
}

pub(crate) struct AccountOutput {
    pub path: PathBuf,
    pub interval: AccountInterval,
}

pub(crate) fn create_part(path: &Path) -> io::Result<BufWriter<File>> {
    File::create_new(part_path(path)).map(BufWriter::new)
}

pub(crate) fn write_session(path: &Path, session: &Session) -> io::Result<()> {
    let mut output = create_part(path)?;
    for line in session.lines() {
        output.write_all(line.as_bytes())?;
    }
    output.flush()
}

pub(crate) fn publish(
    session: Option<&Path>,
    account: Option<&Path>,
    summary: impl std::fmt::Display,
) -> io::Result<()> {
    let mut published = Vec::new();
    let result = (|| {
        for path in [session, account].into_iter().flatten() {
            seal(path)?;
            published.push(path);
        }
        writeln!(io::stdout().lock(), "{summary}")
    })();
    rollback_on_error(&published, result)
}

fn rollback_on_error(published: &[&Path], result: io::Result<()>) -> io::Result<()> {
    if result.is_err() {
        for path in published {
            let _ = fs::remove_file(path);
        }
    }
    result
}

pub(crate) fn publish_directory<Report>(
    path: &Path,
    write: impl FnOnce(&Path) -> Result<Report, Box<dyn std::error::Error>>,
) -> Result<Report, Box<dyn std::error::Error>> {
    require_unused(path)?;
    let part = part_path(path);
    fs::create_dir(&part)?;
    let result = write(&part).and_then(|report| {
        seal(path)?;
        Ok(report)
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(part);
    }
    result
}

fn seal(path: &Path) -> io::Result<()> {
    // GNU mv uses a no-replace rename on Linux. A concurrent destination
    // wins even if it appeared after the initial existence check.
    let moved = Command::new("mv")
        .args(["-vnT", "--"])
        .arg(part_path(path))
        .arg(path)
        .output()?;
    if !moved.status.success() {
        return Err(io::Error::other(format!(
            "failed to seal {}: {}",
            path.display(),
            String::from_utf8_lossy(&moved.stderr)
        )));
    }
    // Older coreutils returns success when -n skips an existing destination.
    if moved.stdout.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", path.display()),
        ));
    }
    Ok(())
}

#[test]
fn directory_publication_preserves_a_concurrent_destination() {
    let path = std::env::temp_dir().join(format!("hl-backtest-publish-{}", std::process::id()));
    let result = publish_directory(&path, |part| {
        fs::write(part.join("data"), "staged")?;
        fs::create_dir(&path)?;
        fs::write(path.join("data"), "existing")?;
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(fs::read_to_string(path.join("data")).unwrap(), "existing");
    assert!(!part_path(&path).exists());
    fs::remove_dir_all(path).unwrap();
}

#[test]
fn rollback_keeps_the_original_error_and_removes_remaining_files() {
    let directory =
        std::env::temp_dir().join(format!("hl-backtest-rollback-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    let missing = directory.join("session.jsonl");
    let account = directory.join("account.csv");
    File::create_new(&account).unwrap();

    let failure = Err(io::ErrorKind::BrokenPipe.into());
    let error = rollback_on_error(&[&missing, &account], failure).unwrap_err();
    let remaining = account.exists();
    fs::remove_dir_all(directory).unwrap();
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    assert!(!remaining);
}
