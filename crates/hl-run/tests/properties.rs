//! Receipt-ordered replay of generated sessions across explicit time boundaries.

#[path = "../../hl-ledger/tests/support/account.rs"]
mod account;
#[path = "properties/audit.rs"]
mod audit;
#[path = "../../hl-ledger/tests/support/corpus.rs"]
mod corpus;
#[path = "properties/intervals.rs"]
mod intervals;
#[path = "properties/market.rs"]
mod market;

use corpus::{Counts, Rng, exercise};
use hl_run::pnl::{PnlSummary, summarize};
use hl_run::recording::EventOrigin;
use hl_run::session::{ManifestEntry, Session, SessionEnd, checkpoint_line};
use hl_run::{IncrementalDriver, ReplayTrace, replay, replay_with_session};
use hl_sim::{SimConfig, SimGateway};
use hl_types::{MarketEvent, MarketEventKind, Timestamp};
use market::{SYNTH, Tick, at};
use serde_json::Value;

const ROWS: &[&str] = &[
    "start",
    "action",
    "report",
    "gap",
    "timer_set",
    "timer_fired",
    "checkpoint",
    "end",
];
const VARIANTS: &[&str] = &[
    "place",
    "modify",
    "cancel",
    "cancel_all",
    "accepted",
    "rejected",
    "modified",
    "modify_rejected",
    "canceled",
    "cancel_rejected",
    "filled",
];

struct Fixture {
    market: Vec<MarketEvent>,
    origins: Vec<EventOrigin>,
    admitted: usize,
    stop: Timestamp,
    config: SimConfig,
}

impl Fixture {
    fn new(seed: u64, stop: Timestamp, ticks: &[Tick]) -> Self {
        let (market, origins): (Vec<_>, _) = ticks
            .iter()
            .enumerate()
            .map(|(index, tick)| tick.decode(index))
            .unzip();
        let admitted = market.partition_point(|event| event.ts_local <= stop);
        Self {
            market,
            origins,
            admitted,
            stop,
            config: market::config(seed),
        }
    }

    fn footer(&self, session: &mut Session, trace: &ReplayTrace, open_orders: usize) -> PnlSummary {
        let pnl = summarize(SYNTH, &self.market[..self.admitted], &trace.order_events)
            .expect("trace account");
        session.finish(&SessionEnd {
            stop: self.stop,
            last_raw: self.origins[..self.admitted]
                .last()
                .map(|origin| origin.position),
            manifest: manifest(self.admitted),
            pnl,
            open_orders,
            pending: trace.pending_at_end,
            late_print_misses: trace.late_print_misses,
        });
        pnl
    }
}

fn manifest(records: usize) -> Vec<ManifestEntry> {
    if records == 0 {
        return Vec::new();
    }
    vec![ManifestEntry {
        path: "synthetic.hlrec".into(),
        file_seq: Some(0),
        sha256: "1".repeat(64),
    }]
}

fn json(line: &str) -> Value {
    serde_json::from_str(line).expect("session JSON line")
}

fn number(row: &Value, field: &str) -> i64 {
    row[field]
        .as_str()
        .expect("integer string")
        .parse()
        .expect("integer")
}

struct Baseline {
    lines: Vec<String>,
    trace: ReplayTrace,
    times: Vec<i64>,
}

impl Baseline {
    fn through(&self, time: Timestamp) -> usize {
        1 + self
            .times
            .partition_point(|&local| local <= time.as_nanos())
    }
}

fn compare_lines(property: &str, actual: &[String], expected: &[String]) {
    assert_eq!(actual.len(), expected.len(), "{property} row count");
    for (row, reference) in actual.iter().zip(expected) {
        assert_eq!(row, reference, "{property} row bytes");
    }
}

#[derive(Clone, Copy)]
enum Division {
    Every,
    Random,
    End,
}

fn divided(input: &Fixture, baseline: &Baseline, mode: Division, seed: u64) {
    let mut rng = Rng::new(seed);
    let mut host = market::host();
    let mut sim = SimGateway::new(input.config);
    let mut session = market::session(input.config);
    let mut driver = IncrementalDriver::with_session(&mut host, &mut sim, &mut session);
    let mut consumed = 0;
    let events = &input.market[..input.admitted];
    for (index, event) in events.iter().enumerate() {
        if matches!(event.kind, MarketEventKind::FeedGap) {
            driver
                .on_market_event_with_origin(event, &input.origins[index])
                .expect("admit gap");
        } else {
            driver.on_market_event(event).expect("admit market input");
        }
        let next = events.get(index + 1);
        if next.is_some_and(|next| next.ts_local == event.ts_local) {
            continue;
        }
        // RFC 0008 D4: close only after the last tied input. During silence
        // any nanosecond before the next receipt is also a legal closure.
        let close = match mode {
            Division::Every => event.ts_local,
            Division::Random if rng.below(3) == 0 => {
                let latest =
                    next.map_or(input.stop.as_nanos(), |next| next.ts_local.as_nanos() - 1);
                let room = latest - event.ts_local.as_nanos();
                Timestamp::from_nanos(event.ts_local.as_nanos() + rng.below(room as u64 + 1) as i64)
            }
            _ => continue,
        };
        driver.close_through(close).expect("close admitted prefix");
        let end = baseline.through(close);
        compare_lines(
            "division prefix",
            &driver.take_session_lines(),
            &baseline.lines[consumed..end],
        );
        consumed = end;
    }
    driver
        .close_through(input.stop)
        .expect("inclusive end closure");
    let trace = driver.finish(input.stop).expect("finish divided replay");
    // RFC 0008 D3/D7/D8: identical decisions, cutoff counts and session bytes.
    assert_eq!(trace, baseline.trace, "division trace");
    input.footer(&mut session, &trace, host.orders().len());
    compare_lines(
        "division suffix",
        session.lines(),
        &baseline.lines[consumed..],
    );
}

fn checkpoint(input: &Fixture, baseline: &Baseline, counts: &mut Counts) {
    let cutoff = at(0);
    let prefix = input
        .market
        .partition_point(|event| event.ts_local < cutoff);
    let mut host = market::host();
    let mut sim = SimGateway::new(input.config);
    let mut session = market::session(input.config);
    let mut driver = IncrementalDriver::with_session(&mut host, &mut sim, &mut session);
    let admit = |driver: &mut IncrementalDriver<'_, _>, index: usize| {
        driver
            .on_market_event_with_origin(&input.market[index], &input.origins[index])
            .expect("admit checkpoint input");
    };
    for index in 0..prefix {
        admit(&mut driver, index);
    }
    // RFC 0008 D6/D8: only work strictly before midnight belongs to the
    // checkpoint, including deadlines in the silence after its last input.
    let boundary = driver
        .checkpoint_before(cutoff)
        .expect("exclusive checkpoint");
    let split = baseline.through(at(-1));
    compare_lines(
        "checkpoint prefix",
        &driver.take_session_lines(),
        &baseline.lines[..split],
    );
    let last_seq = split.checked_sub(2).map(|index| index as u64);
    assert_eq!(boundary.last_seq, last_seq, "checkpoint last sequence");
    let prefix_trace = replay(
        &mut market::host(),
        &mut SimGateway::new(input.config),
        &input.market,
        at(-1),
    )
    .expect("prefix replay");
    assert_eq!(
        boundary.late_print_misses, prefix_trace.late_print_misses,
        "checkpoint missed prints"
    );
    let raw = input.origins[..prefix].last().map(|origin| origin.position);
    let row = json(&checkpoint_line(boundary, raw, &manifest(prefix)));
    assert_eq!(row["kind"], "checkpoint", "checkpoint row");
    assert_eq!(
        number(&row, "cutoff_ns"),
        cutoff.as_nanos(),
        "checkpoint cutoff"
    );
    assert_eq!(
        row["last_seq"],
        serde_json::json!(last_seq.map(|seq| seq.to_string())),
        "encoded checkpoint sequence"
    );
    assert_eq!(
        row["late_print_misses"],
        serde_json::json!({
            "trades": prefix_trace.late_print_misses.trades,
            "qty": prefix_trace.late_print_misses.qty.to_string(),
        }),
        "encoded checkpoint missed prints"
    );
    if prefix_trace.late_print_misses.trades > 0 {
        counts.hit("checkpoint with missed prints");
    }
    counts.hit("checkpoint");
    for index in prefix..input.admitted {
        admit(&mut driver, index);
    }
    let trace = driver.finish(input.stop).expect("finish after checkpoint");
    // RFC 0008 D7/D8: continuing the same host and venue reproduces the
    // uninterrupted suffix, including its inclusive footer.
    assert_eq!(trace, baseline.trace, "checkpoint trace");
    input.footer(&mut session, &trace, host.orders().len());
    compare_lines(
        "checkpoint suffix",
        session.lines(),
        &baseline.lines[split..],
    );
}

fn batch(input: &Fixture) -> (Vec<String>, ReplayTrace, PnlSummary, Vec<market::Callback>) {
    let mut host = market::host();
    let mut sim = SimGateway::new(input.config);
    let mut session = market::session(input.config);
    let trace = replay_with_session(
        &mut host,
        &mut sim,
        &input.market,
        &input.origins,
        input.stop,
        &mut session,
    )
    .expect("session replay");
    let pnl = input.footer(&mut session, &trace, host.orders().len());
    (
        session.take_lines(),
        trace,
        pnl,
        host.strategy().callbacks.clone(),
    )
}

fn check((seed, stop): (u64, Timestamp), ticks: &[Tick], counts: &mut Counts) {
    let input = Fixture::new(seed, stop, ticks);
    let (lines, trace, pnl, callbacks) = batch(&input);
    // docs/session-file.md, "Encoding and ordering": two fresh runs have
    // identical bytes, including the newlines and the complete footer.
    let (again, repeated, _, _) = batch(&input);
    compare_lines("repeated session", &again, &lines);
    assert_eq!(repeated, trace, "repeated trace");
    let rows: Vec<_> = lines.iter().map(|line| json(line)).collect();
    let work = &rows[1..rows.len() - 1];
    audit::rows(&input, &rows, &callbacks, &trace, counts);
    audit::account(
        &input.market[..input.admitted],
        work,
        rows.last().expect("footer"),
        pnl,
        counts,
    );
    let baseline = Baseline {
        lines,
        trace,
        times: work.iter().map(|row| number(row, "ts_local_ns")).collect(),
    };
    for mode in [Division::Every, Division::Random, Division::End] {
        divided(&input, &baseline, mode, seed);
    }
    checkpoint(&input, &baseline, counts);
}

fn sessions(seeds: u64, length: usize) {
    let kinds = [
        ROWS,
        VARIANTS,
        &[
            "bbo",
            "trade",
            "feed_gap",
            "buy fill",
            "sell fill",
            "inexact midpoint",
            "stop before first mark",
            "checkpoint with missed prints",
        ],
    ]
    .concat();
    exercise(
        seeds,
        |seed| {
            let ticks = market::generate(seed, length);
            ((seed, market::stop(seed, &ticks)), ticks)
        },
        check,
        &kinds,
    );
}

#[test]
fn generated_sessions() {
    sessions(200, 24);
}

#[test]
#[ignore = "larger generated corpus"]
fn extended_sessions() {
    sessions(1_000, 64);
}
