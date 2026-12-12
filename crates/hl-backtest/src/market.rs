//! Export one recording in exchange-time chunks, preserving delivery order within each.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use hl_book::{DiffOutcome, L2Book};
use hl_codec::hyperliquid::Network;
use hl_run::recording::EventOrigin;
use hl_types::{Level, MarketEvent, MarketEventKind, Side};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use self::Kind::{Depth, Gap, Quote, Trade};
use crate::recording::{Recording, read_recordings, sha256_file_checked, sha256_file_stamped};
use crate::{build_identity, output};

pub(super) struct Options<'a> {
    pub coin: &'a str,
    pub network: Network,
    pub files: Vec<PathBuf>,
    pub out: PathBuf,
    pub chunk_ms: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Depth,
    Quote,
    Trade,
    Gap,
}

#[derive(Serialize, Deserialize)]
struct Row {
    kind: Kind,
    ts_exch_ns: String,
    ts_local_ns: String,
    #[serde(flatten)]
    fields: Value,
}

fn levels(side: &[Level]) -> Vec<(String, String, Option<u32>)> {
    side.iter()
        .map(|level| {
            (
                level.px.to_string(),
                level.qty.to_string(),
                (level.orders != 0).then_some(level.orders),
            )
        })
        .collect()
}

fn fields(book: &mut L2Book, event: &MarketEvent, origin: &EventOrigin) -> Option<(Kind, Value)> {
    let synced = book.is_synced();
    let result = book.apply(event);
    Some(match &event.kind {
        MarketEventKind::L2Snapshot(_) | MarketEventKind::L2Diff(_) => match result {
            Ok(Some(DiffOutcome::SkippedStale)) => return None,
            Ok(_) => (
                Depth,
                json!({"bids": levels(book.bids()), "asks": levels(book.asks())}),
            ),
            Err(_) if synced => (Gap, json!({"cause": "book_error"})),
            Err(_) => return None,
        },
        MarketEventKind::Bbo(quote) => {
            let side = |level: Level| [level.px.to_string(), level.qty.to_string()];
            (
                Quote,
                json!({"bid": quote.bid.map(side), "ask": quote.ask.map(side)}),
            )
        }
        MarketEventKind::Trade(trade) => {
            let aggressor = match trade.aggressor {
                Side::Buy => "buy",
                Side::Sell => "sell",
            };
            (
                Trade,
                json!({
                    "px": trade.px.to_string(), "qty": trade.qty.to_string(),
                    "aggressor": aggressor, "tid": trade.tid.0.to_string()
                }),
            )
        }
        MarketEventKind::FeedGap => {
            let cause = origin.gap_cause.expect("recorded gap has a cause");
            (Gap, json!({"cause": cause.as_str()}))
        }
    })
}

#[derive(Clone, Copy)]
struct StagedRow {
    kind: Kind,
    exchange_ns: i64,
    offset: u64,
    len: usize,
}

impl StagedRow {
    fn read(self, file: &File, bytes: &mut Vec<u8>) -> io::Result<()> {
        bytes.resize(self.len, 0);
        file.read_exact_at(bytes, self.offset)
    }
}

// A late event can belong to any earlier chunk. Keep offsets in memory and
// the expanded books on disk until the state at every boundary is known.
fn stage(
    recording: &Recording,
    chunk_ms: i64,
    file: &File,
) -> io::Result<BTreeMap<i64, Vec<StagedRow>>> {
    let mut chunks = BTreeMap::<i64, Vec<StagedRow>>::new();
    let mut book = L2Book::new();
    let mut writer = BufWriter::new(file);
    let mut offset = 0;
    for (event, origin) in recording.events.iter().zip(&recording.origins) {
        let Some((kind, fields)) = fields(&mut book, event, origin) else {
            continue;
        };
        let exchange_ns = event.ts_exch.as_nanos();
        let bytes = serde_json::to_vec(&Row {
            kind,
            ts_exch_ns: exchange_ns.to_string(),
            ts_local_ns: event.ts_local.as_nanos().to_string(),
            fields,
        })?;
        writer.write_all(&bytes)?;
        let start = event.ts_exch.as_millis().div_euclid(chunk_ms) * chunk_ms;
        chunks.entry(start).or_default().push(StagedRow {
            kind,
            exchange_ns,
            offset,
            len: bytes.len(),
        });
        offset += bytes.len() as u64;
    }
    writer.flush()?;
    Ok(chunks)
}

#[derive(Default)]
struct State {
    depth: Option<StagedRow>,
    quote: Option<StagedRow>,
    depth_start_ns: Option<i64>,
    spans: Vec<Value>,
}

impl State {
    fn observe(&mut self, row: StagedRow) {
        match row.kind {
            Depth => {
                self.depth_start_ns.get_or_insert(row.exchange_ns);
                self.depth = Some(row);
            }
            Quote => self.quote = Some(row),
            Gap => {
                self.close(row.exchange_ns.into());
                self.depth = None;
                self.quote = None;
            }
            Trade => {}
        }
    }

    fn close(&mut self, end: i128) {
        if let Some(start) = self.depth_start_ns.take()
            && i128::from(start) < end
        {
            self.spans
                .push(json!({"start_ns": start.to_string(), "end_ns": end.to_string()}));
        }
    }
}

fn write_chunk(path: &Path, staged: &File, state: &State, rows: &[StagedRow]) -> io::Result<Value> {
    let mut writer = BufWriter::new(File::create_new(path)?);
    let mut bytes = Vec::new();
    for row in [state.depth, state.quote].into_iter().flatten() {
        row.read(staged, &mut bytes)?;
        let mut carried: Row = serde_json::from_slice(&bytes)?;
        carried.fields["carried"] = json!(true);
        serde_json::to_writer(&mut writer, &carried)?;
        writer.write_all(b"\n")?;
    }
    let mut counts = BTreeMap::from([Depth, Quote, Trade, Gap].map(|kind| (kind, 0_usize)));
    for row in rows {
        *counts.entry(row.kind).or_default() += 1;
        row.read(staged, &mut bytes)?;
        writer.write_all(&bytes)?;
        writer.write_all(b"\n")?;
    }
    writer.flush()?;
    Ok(json!(counts))
}

pub(super) fn export(options: Options<'_>) -> Result<(), Box<dyn std::error::Error>> {
    output::publish_directory(&options.out, |directory| write_market(directory, &options))
}

fn write_market(directory: &Path, options: &Options<'_>) -> Result<(), Box<dyn std::error::Error>> {
    let recording = read_recordings(&options.files, options.network, options.coin)?;
    let mut recordings = Vec::new();
    for ((path, _), stamp) in recording.files.iter().zip(&recording.file_stamps) {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("recording names must be UTF-8")?;
        let sha256 = sha256_file_checked(path, stamp)?;
        recordings.push(json!({"name": name, "sha256": sha256}));
    }

    let scratch = directory.join("rows");
    let staged = File::create_new(&scratch)?;
    fs::remove_file(scratch)?;
    let mut state = State::default();
    let mut chunks = Vec::new();
    for (start, mut rows) in stage(&recording, options.chunk_ms, &staged)? {
        let file = format!("chunk-{:014}.jsonl", chunks.len());
        let path = directory.join(&file);
        let counts = write_chunk(&path, &staged, &state, &rows)?;
        let (sha256, _) = sha256_file_stamped(&path, None)?;
        chunks.push(json!({
            "start_ms": start, "file": file, "counts": counts,
            "bytes": path.metadata()?.len(), "sha256": sha256
        }));
        rows.sort_by_key(|row| row.exchange_ns);
        for row in rows {
            state.observe(row);
        }
    }
    if let Some(last) = recording.events.iter().map(|event| event.ts_exch).max() {
        state.close(i128::from(last.as_nanos()) + 1);
    }
    let index = json!({
        "network": options.network.short_name(), "coin": options.coin,
        "commit": build_identity().commit, "recordings": recordings,
        "chunk_ms": options.chunk_ms, "chunks": chunks, "depth_spans": state.spans
    });
    let mut writer = BufWriter::new(File::create_new(directory.join("index.json"))?);
    writeln!(writer, "{index}")?;
    writer.flush()?;
    Ok(())
}
