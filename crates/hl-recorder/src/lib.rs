//! Records raw WebSocket frames to hourly compressed files.
//!
//! The recorder stores frame payloads exactly as received, with a wall-clock
//! and a monotonic receive timestamp, and never parses a payload. Venue
//! details (URL, subscription messages, ping text) come from the
//! configuration file. The optional [`public_v1`] send policy checks them
//! against the rules for that dataset version. The file format and design are
//! in `docs/rfc/0002-raw-recording-format.md`.
//!
//! Each source thread reads its socket and queues records for the thread
//! that called [`run`] to write. Only data records count against capacity.
//! After a loss, the writer places the count immediately before the source's
//! next accepted data record or its terminal record, with the same stamps.
//!
//! The public dataset configuration is specified in
//! `docs/rfc/0010-public-recording-dataset.md` D2 and D3.

mod clock;
mod config;
mod inspect;
mod log;
pub mod public_v1;
mod source;
mod writer;

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TrySendError, channel};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

pub use clock::{Clock, Stamp, UtcHour};
pub use config::{Config, ConfigError, SYMBOL_PLACEHOLDER, SourceConfig};
pub use hl_codec::rawlog::RecordKind;
pub use inspect::{InspectReport, inspect, open_recording};
pub use source::{SourceSink, run_source};
pub use writer::{FINISHED_SUFFIX, LogWriter, PARTIAL_SUFFIX, SourceInfo, TRUNCATED_SUFFIX};

/// How often open files are flushed.
const FLUSH_INTERVAL: Duration = Duration::from_secs(1);

const SHUTDOWN: &[u8] = br#"{"event":"shutdown"}"#;

/// One stamped record on its way to the writer.
#[derive(Debug)]
struct Item {
    source: usize,
    kind: RecordKind,
    stamp: Stamp,
    payload: Vec<u8>,
    dropped_before: u64,
}

impl Item {
    fn write(self, writer: &mut LogWriter) -> io::Result<()> {
        if self.dropped_before > 0 {
            let count = self.dropped_before;
            let marker = format!(r#"{{"count":{count},"event":"dropped"}}"#);
            writer.write(self.source, RecordKind::Meta, self.stamp, marker.as_bytes())?;
            log::warn("dropped", json!({ "source": self.source, "count": count }));
        }
        writer.write(self.source, self.kind, self.stamp, &self.payload)
    }
}

trait Enqueue {
    fn try_enqueue(&self, item: Item) -> Result<(), TrySendError<Item>>;
}

/// At most `queue_capacity` data records can wait across all sources. Lifecycle
/// `Meta` records are unbounded in count, with connection events rate-limited
/// by reconnect backoff. Each loss count travels with its following record.
#[derive(Clone)]
struct WriterQueue {
    records: Sender<Item>,
    free_data_slots: Arc<AtomicUsize>,
}

struct WriterInbox {
    records: Receiver<Item>,
    free_data_slots: Arc<AtomicUsize>,
}

fn writer_queue(capacity: usize) -> (WriterQueue, WriterInbox) {
    let (sender, receiver) = channel();
    let free_data_slots = Arc::new(AtomicUsize::new(capacity));
    (
        WriterQueue {
            records: sender,
            free_data_slots: Arc::clone(&free_data_slots),
        },
        WriterInbox {
            records: receiver,
            free_data_slots,
        },
    )
}

impl Enqueue for WriterQueue {
    fn try_enqueue(&self, item: Item) -> Result<(), TrySendError<Item>> {
        let is_data = item.kind != RecordKind::Meta;
        if is_data
            && self
                .free_data_slots
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |free| {
                    free.checked_sub(1)
                })
                .is_err()
        {
            return Err(TrySendError::Full(item));
        }
        self.records.send(item).map_err(|error| {
            if is_data {
                self.free_data_slots.fetch_add(1, Ordering::Relaxed);
            }
            TrySendError::Disconnected(error.0)
        })
    }
}

impl WriterInbox {
    fn recv_timeout(&self, wait: Duration) -> Result<Item, RecvTimeoutError> {
        let item = self.records.recv_timeout(wait)?;
        if item.kind != RecordKind::Meta {
            self.free_data_slots.fetch_add(1, Ordering::Relaxed);
        }
        Ok(item)
    }
}

struct RecorderSink<Queue = WriterQueue> {
    clock: Clock,
    queue: Queue,
    dropped: u64,
}

impl<Queue: Enqueue> RecorderSink<Queue> {
    fn enqueue(
        &mut self,
        source: usize,
        kind: RecordKind,
        stamp: Stamp,
        payload: Vec<u8>,
        terminal: bool,
    ) {
        let report = kind != RecordKind::Meta || terminal;
        let item = Item {
            source,
            kind,
            stamp,
            payload,
            dropped_before: if report { self.dropped } else { 0 },
        };
        match self.queue.try_enqueue(item) {
            Ok(()) if report => self.dropped = 0,
            Err(TrySendError::Full(_)) => self.dropped += 1,
            Ok(()) | Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

impl<Queue: Enqueue> SourceSink for RecorderSink<Queue> {
    fn begin(&mut self, source: usize, kind: RecordKind) -> impl FnOnce(Vec<u8>) + '_ {
        let stamp = self.clock.now();
        move |payload| {
            let terminal = kind == RecordKind::Meta && payload == SHUTDOWN;
            self.enqueue(source, kind, stamp, payload, terminal);
        }
    }

    fn terminal_meta(&mut self, source: usize, payload: Vec<u8>) {
        self.enqueue(source, RecordKind::Meta, self.clock.now(), payload, true);
    }
}

fn install_tls_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        // Another source may install the process-wide provider concurrently.
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

/// Records until `shutdown` becomes true, a send policy stops its source,
/// or a source panics.
///
/// A failed thread launch, rejected send or source panic returns an error after
/// the queue drains and files are finished. On a write error, open files keep
/// their `.part` suffix.
pub fn run(config: &Config, shutdown: &Arc<AtomicBool>) -> io::Result<()> {
    if config.sources.iter().any(|s| s.send_policy().is_some()) {
        // Library callers can construct or change a Config after parsing it.
        config
            .validate()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    }
    record_sources(config, shutdown, source::run_source_checked)
}

fn record_sources(
    config: &Config,
    shutdown: &Arc<AtomicBool>,
    read_source: fn(usize, &SourceConfig, &AtomicBool, &mut RecorderSink) -> io::Result<()>,
) -> io::Result<()> {
    record_with_launcher(config, shutdown, |index, mut sink| {
        let source = config.sources[index].clone();
        let shutdown = Arc::clone(shutdown);
        thread::Builder::new()
            .name(format!("source-{}", source.name))
            .spawn(move || {
                match catch_unwind(AssertUnwindSafe(|| {
                    read_source(index, &source, &shutdown, &mut sink)
                })) {
                    Ok(result) => result,
                    Err(panic) => {
                        shutdown.store(true, Ordering::Relaxed);
                        sink.terminal_meta(index, SHUTDOWN.to_vec());
                        resume_unwind(panic);
                    }
                }
            })
    })
}

fn record_with_launcher(
    config: &Config,
    shutdown: &Arc<AtomicBool>,
    launch: impl Fn(usize, RecorderSink) -> io::Result<thread::JoinHandle<io::Result<()>>>,
) -> io::Result<()> {
    install_tls_provider();

    let clock = Clock::start();
    let infos = config
        .sources
        .iter()
        .map(|source| SourceInfo {
            name: source.name.clone(),
            url: source.url.clone(),
        })
        .collect();
    let (mut writer, recovered) = LogWriter::new(
        &config.out_dir,
        config.zstd_level,
        clock.start_wall_ns(),
        infos,
    )?;
    for path in recovered {
        log::warn("recovered_partial_file", json!({ "path": path }));
    }

    let (queue, received) = writer_queue(config.queue_capacity);
    let mut threads = Vec::new();
    let launched = (0..config.sources.len()).try_for_each(|index| {
        let sink = RecorderSink {
            clock,
            queue: queue.clone(),
            dropped: 0,
        };
        threads.push(launch(index, sink)?);
        Ok(())
    });
    // Only the source threads hold senders now, so the queue disconnects
    // when the last of them exits.
    drop(queue);
    if launched.is_err() {
        shutdown.store(true, Ordering::Relaxed);
    } else {
        log::info(
            "started",
            json!({ "sources": config.sources.len(), "out_dir": config.out_dir }),
        );
    }

    let mut result = write_until_disconnected(&mut writer, &received, &clock);
    if let Err(error) = &result {
        log::error("write_failed", json!({ "error": error.to_string() }));
        shutdown.store(true, Ordering::Relaxed);
    }
    drop(received);
    for (source, thread) in config.sources.iter().zip(threads) {
        match thread.join() {
            Ok(source_result) => result = result.and(source_result),
            Err(_) => {
                let panic = format!("source {} panicked", source.name);
                result = Err(match result {
                    Ok(()) => io::Error::other(panic),
                    Err(error) => io::Error::other(format!("{panic}: {error}")),
                });
            }
        }
    }
    let result = launched.and(result);
    log::info("stopped", json!({ "clean": result.is_ok() }));
    result
}

fn log_sealed(writer: &mut LogWriter) {
    for path in writer.take_sealed() {
        log::info("file_sealed", json!({ "path": path }));
    }
}

fn write_until_disconnected(
    writer: &mut LogWriter,
    received: &WriterInbox,
    clock: &Clock,
) -> io::Result<()> {
    let mut last_flush = Instant::now();
    loop {
        let wait = FLUSH_INTERVAL.saturating_sub(last_flush.elapsed());
        match received.recv_timeout(wait) {
            Ok(item) => item.write(writer)?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if last_flush.elapsed() >= FLUSH_INTERVAL {
            last_flush = Instant::now();
            writer.tick(clock.now().wall_ns)?;
            log_sealed(writer);
        }
    }
    writer.finish()?;
    log_sealed(writer);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::SyncSender;

    impl Enqueue for SyncSender<Item> {
        fn try_enqueue(&self, item: Item) -> Result<(), TrySendError<Item>> {
            self.try_send(item)
        }
    }

    fn recording_dir(test: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "hl-recorder-{test}-{}-{}",
            std::process::id(),
            Clock::start().start_wall_ns()
        ))
    }

    fn assert_recording(dir: &Path, source: &str, expected: &[(RecordKind, &[u8])]) {
        let mut files: Vec<_> = fs::read_dir(dir.join(source))
            .unwrap()
            .flat_map(|day| fs::read_dir(day.unwrap().path()).unwrap())
            .map(|file| file.unwrap().path())
            .collect();
        files.sort();
        assert!(!files.is_empty());

        let mut actual = Vec::new();
        let mut previous = None;
        for file in files {
            assert!(file.to_str().unwrap().ends_with(FINISHED_SUFFIX));
            let records: Vec<_> = open_recording(&file).unwrap().map(Result::unwrap).collect();
            let header: serde_json::Value = serde_json::from_slice(&records[0].payload).unwrap();
            assert_eq!(header["event"], "file_open");
            assert_eq!(header["source"], source);
            for (index, record) in records.iter().enumerate() {
                let stamp = (record.recv_wall_ns, record.recv_mono_ns);
                if let Some((wall, mono)) = previous {
                    assert!(wall <= stamp.0 && mono <= stamp.1);
                }
                previous = Some(stamp);
                if record.kind == RecordKind::Meta && record.payload.starts_with(br#"{"count":"#) {
                    let next = &records[index + 1];
                    assert_eq!(stamp, (next.recv_wall_ns, next.recv_mono_ns));
                }
            }
            actual.extend(records.into_iter().skip(1));
        }
        let actual: Vec<_> = actual
            .iter()
            .map(|record| (record.kind, record.payload.as_slice()))
            .collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn run_revalidates_policy_sources_before_opening_the_output() {
        let mut config = Config::from_toml(
            r#"
            out_dir = "unused"
            [[source]]
            name = "hl-public"
            send_policy = "hl-public-v1"
            url = "wss://api.hyperliquid.xyz/ws"
            ping_text = '{"method":"ping"}'
            subscribe_once = ['{"method":"subscribe","subscription":{"type":"fastAssetCtxs"}}']
            "#,
        )
        .unwrap();
        config.out_dir =
            std::env::temp_dir().join(format!("hl-recorder-invalid-policy-{}", std::process::id()));
        let shutdown = Arc::new(AtomicBool::new(true));
        config.sources.push(config.sources[0].clone());
        let error = run(&config, &shutdown).unwrap_err();
        assert!(error.to_string().contains("exactly one [[source]]"));

        config.sources.truncate(1);
        config.sources[0].url = "ws://127.0.0.1:1/ws".into();
        let error = run(&config, &shutdown).unwrap_err();
        assert!(error.to_string().contains("url"));
        assert!(!config.out_dir.exists());
    }

    #[test]
    fn terminal_meta_survives_a_full_recorder_queue() {
        let (queue, received) = writer_queue(1);
        let mut sink = RecorderSink {
            clock: Clock::start(),
            queue,
            dropped: Default::default(),
        };
        sink.begin(0, RecordKind::RecvText)(b"earlier frame".to_vec());
        let (done, finished) = std::sync::mpsc::channel();
        let terminal = br#"{"event":"send_policy_rejected"}"#;
        let producer = thread::spawn(move || {
            sink.terminal_meta(0, terminal.to_vec());
            done.send(()).unwrap();
        });
        finished
            .recv_timeout(Duration::from_secs(5))
            .expect("terminal record is admitted before the writer drains");
        assert_eq!(
            received.recv_timeout(Duration::ZERO).unwrap().payload,
            b"earlier frame"
        );
        let item = received.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(item.kind, RecordKind::Meta);
        assert_eq!(item.payload, terminal);
        producer.join().unwrap();
    }

    fn two_source_config(test: &str) -> Config {
        let mut config = Config::from_toml(
            r#"
            out_dir = "unused"
            [[source]]
            name = "peer"
            url = "ws://127.0.0.1"
            subscribe_once = ["hello"]
            [[source]]
            name = "faulty"
            url = "ws://127.0.0.1"
            subscribe_once = ["hello"]
            "#,
        )
        .unwrap();
        config.out_dir = recording_dir(test);
        config
    }

    fn wait_for_shutdown(shutdown: &AtomicBool) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !shutdown.load(Ordering::Relaxed) {
            if Instant::now() >= deadline {
                return Err(io::Error::other("peer timed out waiting for shutdown"));
            }
            thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    #[test]
    fn failed_launch_stops_joins_and_seals_the_started_source() {
        let config = two_source_config("launch");
        let shutdown = Arc::new(AtomicBool::new(false));
        let (sent, ready) = channel();
        let error = record_with_launcher(&config, &shutdown, |index, mut sink| {
            if index == 1 {
                ready.recv_timeout(Duration::from_secs(5)).unwrap();
                return Err(io::Error::new(io::ErrorKind::WouldBlock, "launch failed"));
            }
            let sent = sent.clone();
            let shutdown = Arc::clone(&shutdown);
            thread::Builder::new().spawn(move || {
                sink.begin(index, RecordKind::RecvText)(b"accepted".to_vec());
                sent.send(()).unwrap();
                wait_for_shutdown(&shutdown)?;
                sink.terminal_meta(index, SHUTDOWN.to_vec());
                Ok(())
            })
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(error.to_string(), "launch failed");
        assert!(shutdown.load(Ordering::Relaxed));
        assert_eq!(Arc::strong_count(&shutdown), 1);
        assert_recording(
            &config.out_dir,
            "peer",
            &[
                (RecordKind::RecvText, b"accepted"),
                (RecordKind::Meta, SHUTDOWN),
            ],
        );
        fs::remove_dir_all(config.out_dir).unwrap();
    }

    #[test]
    fn panicked_source_stops_its_peer_and_seals_both_recordings() {
        let config = two_source_config("panic");
        let shutdown = Arc::new(AtomicBool::new(false));
        let error = record_sources(&config, &shutdown, |index, _, shutdown, sink| {
            sink.begin(index, RecordKind::Meta)(br#"{"event":"connected"}"#.to_vec());
            if index == 1 {
                panic!("synthetic source failure");
            }
            wait_for_shutdown(shutdown)?;
            sink.begin(index, RecordKind::Meta)(br#"{"event":"shutdown"}"#.to_vec());
            Ok(())
        })
        .unwrap_err();
        assert!(error.to_string().contains("faulty"), "{error}");
        assert!(shutdown.load(Ordering::Relaxed));
        for source in ["peer", "faulty"] {
            assert_recording(
                &config.out_dir,
                source,
                &[
                    (RecordKind::Meta, br#"{"event":"connected"}"#),
                    (RecordKind::Meta, br#"{"event":"shutdown"}"#),
                ],
            );
        }
        fs::remove_dir_all(config.out_dir).unwrap();
    }

    #[test]
    fn panicked_source_reports_pending_losses_before_shutdown() {
        use RecordKind::{Meta, RecvText};

        let config = two_source_config("panic-drops");
        let shutdown = Arc::new(AtomicBool::new(false));
        let error = record_sources(&config, &shutdown, |index, _, _, sink| {
            if index == 1 {
                // Reserve all data slots to force both losses regardless of writer scheduling.
                sink.queue.free_data_slots.store(0, Ordering::Relaxed);
                for frame in [b"one", b"two"] {
                    sink.begin(index, RecvText)(frame.to_vec());
                }
                panic!("synthetic source failure");
            }
            sink.begin(index, Meta)(SHUTDOWN.to_vec());
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "source faulty panicked");
        assert_recording(
            &config.out_dir,
            "faulty",
            &[
                (Meta, br#"{"count":2,"event":"dropped"}"#),
                (Meta, SHUTDOWN),
            ],
        );
        assert_recording(&config.out_dir, "peer", &[(Meta, SHUTDOWN)]);
        fs::remove_dir_all(config.out_dir).unwrap();
    }

    #[test]
    fn a_full_queue_drops_the_frame_and_counts_it() {
        let (queue, received) = writer_queue(2);
        let (finished, completion) = std::sync::mpsc::channel();
        let producer = thread::spawn(move || {
            let mut sink = RecorderSink {
                clock: Clock::start(),
                queue,
                dropped: Default::default(),
            };
            for payload in [b"a", b"b", b"c", b"d"] {
                sink.begin(3, RecordKind::RecvText)(payload.to_vec());
            }
            finished.send(sink).expect("test is waiting");
        });
        let mut context = completion
            .recv_timeout(Duration::from_secs(5))
            .expect("producer finishes while the queue is still full");
        producer.join().expect("producer thread");

        assert_eq!(context.dropped, 2);
        let kept: Vec<Item> =
            std::iter::from_fn(|| received.recv_timeout(Duration::ZERO).ok()).collect();
        assert_eq!(kept.len(), 2);
        assert_eq!(
            (kept[0].source, kept[0].payload.as_slice()),
            (3, b"a".as_slice())
        );
        assert_eq!(kept[1].payload, b"b");

        drop(received);
        context.begin(3, RecordKind::RecvText)(b"e".to_vec());
        assert_eq!(context.dropped, 2);
    }

    #[test]
    fn losses_precede_the_next_data_or_terminal_record_for_each_source() {
        use RecordKind::{Meta, RecvBinary, RecvText, SentText};

        let dir = recording_dir("drops");
        let infos = ["frames", "stopping", "rejected"]
            .map(|name| SourceInfo {
                name: name.to_owned(),
                url: "ws://127.0.0.1".to_owned(),
            })
            .to_vec();
        let clock = Clock::start();
        let (mut writer, _) = LogWriter::new(&dir, 3, clock.start_wall_ns(), infos).unwrap();
        let (queue, received) = writer_queue(1);
        let sink = || RecorderSink {
            clock,
            queue: queue.clone(),
            dropped: 0,
        };
        let (mut frames, mut stopping, mut rejected) = (sink(), sink(), sink());
        drop(queue);
        let connecting = br#"{"attempt":1,"event":"connecting"}"#;
        let connected = br#"{"event":"connected"}"#;
        let disconnected = br#"{"event":"disconnected","reason":"test"}"#;
        let failed = br#"{"event":"connect_failed"}"#;
        let rejection = br#"{"event":"send_policy_rejected"}"#;

        frames.begin(0, RecvText)(b"first".to_vec());
        frames.begin(0, RecvBinary)(vec![0]);
        stopping.begin(1, RecvText)(b"lost".to_vec());
        frames.begin(0, SentText)(b"lost".to_vec());
        for payload in [
            disconnected.as_slice(),
            connecting,
            failed,
            connecting,
            connected,
        ] {
            frames.begin(0, Meta)(payload.to_vec());
        }
        rejected.begin(2, SentText)(b"lost".to_vec());
        rejected.terminal_meta(2, rejection.to_vec());
        stopping.begin(1, Meta)(SHUTDOWN.to_vec());

        received
            .recv_timeout(Duration::ZERO)
            .unwrap()
            .write(&mut writer)
            .unwrap();
        frames.begin(0, RecvBinary)(vec![42]);
        frames.begin(0, Meta)(SHUTDOWN.to_vec());
        drop((frames, stopping, rejected));
        write_until_disconnected(&mut writer, &received, &clock).unwrap();

        assert_recording(
            &dir,
            "frames",
            &[
                (RecvText, b"first"),
                (Meta, disconnected),
                (Meta, connecting),
                (Meta, failed),
                (Meta, connecting),
                (Meta, connected),
                (Meta, br#"{"count":2,"event":"dropped"}"#),
                (RecvBinary, &[42]),
                (Meta, SHUTDOWN),
            ],
        );
        let one_loss = (Meta, br#"{"count":1,"event":"dropped"}"#.as_slice());
        assert_recording(&dir, "stopping", &[one_loss, (Meta, SHUTDOWN)]);
        assert_recording(&dir, "rejected", &[one_loss, (Meta, rejection)]);
        fs::remove_dir_all(dir).unwrap();
    }
}
