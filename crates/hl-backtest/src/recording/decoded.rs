//! Lookup and atomic publication of disposable, per-recording decoded files.

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use hl_codec::hyperliquid::Network;
use hl_codec::rawlog::write_record;
use hl_run::recording::{DecodeCounts, DecodedFrame, FileClock};

use super::{
    Header, RawFileStamp, RecordingError, VerifiedRawFile, format, open_reader, raw_records,
    read_header, sha256_file_checked, truncated, validate_headers,
};

impl RawFileStamp {
    fn key(self) -> String {
        format!(
            "{:016x}{:016x}{:016x}{:016x}{:016x}",
            self.device, self.inode, self.length, self.changed_seconds, self.changed_nanoseconds
        )
    }
}

pub(crate) struct Directory<'a> {
    path: PathBuf,
    coin: &'a str,
    decoder: &'a str,
}

#[derive(PartialEq, Eq)]
pub(super) enum Match {
    Missing,
    StaleStamp,
    Current,
}

impl<'a> Directory<'a> {
    pub(super) fn new(
        root: &Path,
        network: Network,
        coin: &'a str,
    ) -> Result<Self, RecordingError> {
        let decoder = option_env!("HL_DECODER").ok_or_else(|| {
            let reason = option_env!("HL_DECODER_ERROR").unwrap_or("unknown build error");
            RecordingError::new(root, format!("decoder identity unavailable: {reason}"))
        })?;
        let name: String = coin.bytes().map(|byte| format!("{byte:02x}")).collect();
        Ok(Self {
            path: root.join(decoder).join(network.short_name()).join(name),
            coin,
            decoder,
        })
    }

    fn identity(&self, header: &Header, digest: &str) -> io::Result<Vec<u8>> {
        let mut bytes =
            serde_json::to_vec(&(self.decoder, header.network.short_name(), self.coin, digest))?;
        let open = &header.open;
        write_record(
            &mut bytes,
            open.kind,
            open.recv_wall_ns,
            open.recv_mono_ns,
            &open.payload,
        )?;
        Ok(bytes)
    }

    fn body<'data>(
        &self,
        header: &Header,
        digest: &str,
        bytes: &'data [u8],
    ) -> io::Result<&'data [u8]> {
        let identity = self.identity(header, digest)?;
        format::checked(bytes)?
            .get(header.stamp.key().len()..)
            .and_then(|content| content.strip_prefix(identity.as_slice()))
            .ok_or_else(|| io::Error::other("decoded identity or file_open mismatch"))
    }

    fn hint(&self, stamp: RawFileStamp) -> PathBuf {
        self.path.join(format!(".stamp-{}", stamp.key()))
    }

    fn hinted_digest(&self, stamp: RawFileStamp) -> Option<String> {
        let target = fs::read_link(self.hint(stamp)).ok()?;
        let digest = target.to_str()?;
        (digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| digest.to_owned())
    }

    pub(super) fn read(
        &self,
        header: &Header,
        known_digest: Option<String>,
        consume: impl FnOnce(&[u8]) -> io::Result<()>,
    ) -> Result<(String, Match), RecordingError> {
        let stamp = header.stamp.key();
        if known_digest.is_none()
            && let Some(digest) = self.hinted_digest(header.stamp)
            && let Ok(bytes) = fs::read(self.path.join(&digest))
            && bytes.starts_with(stamp.as_bytes())
            && let Ok(body) = self.body(header, &digest, &bytes)
        {
            consume(body).map_err(|error| RecordingError::new(&self.path.join(&digest), error))?;
            return Ok((digest, Match::Current));
        }
        let digest = match known_digest {
            Some(digest) => digest,
            None => sha256_file_checked(&header.path, &header.stamp)
                .map_err(|error| RecordingError::new(&header.path, error))?,
        };
        let path = self.path.join(&digest);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((digest, Match::Missing));
            }
            Err(error) => return Err(RecordingError::new(&path, error)),
        };
        self.body(header, &digest, &bytes)
            .and_then(consume)
            .map_err(|error| RecordingError::new(&path, error))?;
        let state = if bytes.starts_with(stamp.as_bytes()) {
            Match::Current
        } else {
            Match::StaleStamp
        };
        Ok((digest, state))
    }
}

fn publish(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let (part, mut output) = loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let part = path.with_extension(format!("{}.{sequence}.part", std::process::id()));
        match File::create_new(&part) {
            Ok(file) => break (part, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = output
        .write_all(bytes)
        .and_then(|()| fs::rename(&part, path));
    if result.is_err() {
        let _ = fs::remove_file(part);
    }
    result
}

fn decode_file(
    path: &Path,
    network: Network,
    directories: &[Directory<'_>],
) -> Result<(), RecordingError> {
    let fail = |error| RecordingError::new(path, error);
    let raw = VerifiedRawFile::open(path, None).map_err(fail)?;
    let mut input = open_reader(path, &raw.file)?;
    let skip = || {
        eprintln!(
            "hl-backtest: {}: skipping truncated recording",
            path.display()
        );
        Ok(())
    };
    let first = input.read_record();
    if first.as_ref().is_err_and(truncated) {
        raw.verify().map_err(fail)?;
        return skip();
    }
    let header = read_header(path, first, raw.stamp, None)?;
    validate_headers(std::slice::from_ref(&header), network)?;
    let mut digest = None;
    let mut outputs = Vec::new();
    for directory in directories {
        let (verified, state) = directory.read(&header, digest, |_| Ok(()))?;
        digest = Some(verified);
        if state != Match::Current {
            outputs.push((directory, Vec::new()));
        }
    }
    if outputs.is_empty() {
        return raw.verify().map_err(fail);
    }
    let digest = digest.expect("each requested coin checked the raw digest");

    let mut clock = FileClock::new(
        header.open.recv_wall_ns,
        header.open.recv_mono_ns,
        header.position.process_start_wall_ns,
    )
    .map_err(|error| RecordingError::new(path, error))?;
    let mut last = None;
    let mut index = 0;
    let mut counts = DecodeCounts::default();
    let truncated = raw_records(path, input, |record| {
        index += 1;
        clock.observe(record.recv_wall_ns, record.recv_mono_ns)?;
        let frame = DecodedFrame::decode(&record, &mut counts)?;
        for (directory, rows) in &mut outputs {
            for input in frame.inputs(directory.coin) {
                format::append(rows, index, &record, input);
            }
        }
        last = Some(record);
        Ok(())
    })?;
    raw.verify().map_err(fail)?;
    if truncated {
        return skip();
    }
    let last = last.as_ref().unwrap_or(&header.open);
    for (directory, rows) in outputs {
        let target = directory.path.join(&digest);
        let mut prefix = raw.stamp.key().into_bytes();
        prefix.extend(directory.identity(&header, &digest).map_err(fail)?);
        let bytes = format::finish(prefix, rows, index, last, counts).map_err(fail)?;
        fs::create_dir_all(&directory.path)
            .and_then(|()| publish(&target, &bytes))
            .map_err(|error| RecordingError::new(&target, error))?;
        let _ = symlink(&digest, directory.hint(raw.stamp));
    }
    Ok(())
}

pub(crate) fn decode(
    files: &[PathBuf],
    network: Network,
    coins: &[&str],
    out: &Path,
    jobs: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let directories = coins
        .iter()
        .map(|coin| Directory::new(out, network, coin))
        .collect::<Result<Vec<_>, _>>()?;
    let next = AtomicUsize::new(0);
    let worker = || -> Result<(), RecordingError> {
        while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
            if let Err(error) = decode_file(path, network, &directories) {
                next.store(files.len(), Ordering::Relaxed);
                return Err(error);
            }
        }
        Ok(())
    };
    thread::scope(|scope| {
        let mut threads = Vec::new();
        for _ in 1..jobs.min(files.len()) {
            threads.push(thread::Builder::new().spawn_scoped(scope, worker)?);
        }
        worker()?;
        for handle in threads {
            handle.join().expect("decoder worker panicked")?;
        }
        Ok(())
    })
}
