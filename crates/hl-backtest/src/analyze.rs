//! Offline analysis of recorded decisions and their market prices.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use hl_types::{Px, Side};
use serde_json::json;

use crate::{output, session};

mod metrics;
mod orders;
#[cfg(test)]
mod tests;

pub(super) struct Options {
    session: PathBuf,
    out: PathBuf,
    horizons: Vec<i64>,
    files: Vec<PathBuf>,
}

pub(super) fn parse(args: &[OsString]) -> Result<Options, String> {
    let mut session = None;
    let mut out = None;
    let mut horizons = None;
    let mut files = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(flag) = arg.to_str().filter(|flag| flag.starts_with('-')) else {
            files.push(PathBuf::from(arg));
            continue;
        };
        let option = match flag {
            "--session" => &mut session,
            "--out" => &mut out,
            "--horizons-ms" => &mut horizons,
            "--" => {
                files.extend(args.map(PathBuf::from));
                break;
            }
            _ => return Err(format!("unknown option {flag}")),
        };
        let value = args
            .next()
            .filter(|value| !value.is_empty() && !value.as_encoded_bytes().starts_with(b"--"))
            .ok_or_else(|| format!("missing value for {flag}"))?;
        if option.replace(value).is_some() {
            return Err(format!("duplicate option {flag}"));
        }
    }
    let list = match horizons {
        Some(value) => value.to_str().ok_or("--horizons-ms must be UTF-8")?,
        None => "-500,-100,100,500,1000,5000,60000",
    };
    let mut seen = BTreeSet::new();
    let horizons = list
        .split(',')
        .map(|text| {
            text.parse::<i64>()
                .ok()
                .filter(|&ms| seen.insert(ms))
                .ok_or_else(|| format!("invalid or duplicate --horizons-ms entry {text:?}"))
        })
        .collect::<Result<_, _>>()?;
    let out = PathBuf::from(out.ok_or("missing --out")?);
    Ok(Options {
        session: session.ok_or("missing --session")?.into(),
        out: out.components().collect(),
        horizons,
        files,
    })
}

impl Options {
    pub(super) fn run(self) -> Result<(), Box<dyn std::error::Error>> {
        let cutoff = output::publish_directory(&self.out, |directory| self.write(directory))?;
        if let Some(last) = cutoff {
            eprintln!("analyzed through checkpoint cutoff_ns={last} (exclusive)");
        }
        Ok(())
    }

    fn write(&self, directory: &Path) -> Result<Option<i64>, Box<dyn std::error::Error>> {
        let mut orders = orders::Orders::default();
        let input =
            session::read_for_analysis(&self.session, &self.files, |row| orders.observe(row))?;
        let first = input
            .recording
            .events
            .first()
            .map(|event| event.ts_local.as_nanos());
        let last = input
            .cutoff
            .or(input.recording.stop_time)
            .ok_or("missing session boundary")?
            .as_nanos();
        let window = Window {
            first: first.unwrap_or(last),
            last,
            open: input.cutoff.is_some(),
        };
        let account = metrics::value(input.instrument, &input.recording.events, &orders.fills)?;
        if let Some(pnl) = input.pnl {
            account.check_end(&pnl)?;
        }
        let mut csv = BufWriter::new(File::create_new(directory.join("fills.csv"))?);
        let mut metrics = account.write_fills(&orders, window, &self.horizons, &mut csv)?;
        csv.flush()?;
        let mut identity = input.identity;
        identity["first_ns"] = json!(first.map(|ns| ns.to_string()));
        identity["last_ns"] = json!(last.to_string());
        let cutoff = window.open.then_some(last);
        identity["checkpoint_cutoff_ns"] = json!(cutoff.map(|ns| ns.to_string()));
        metrics["identity"] = identity;
        orders.add_metrics(&account.quotes, window, &mut metrics);
        writeln!(
            File::create_new(directory.join("metrics.json"))?,
            "{metrics}"
        )?;
        Ok(cutoff)
    }
}

#[derive(Clone, Copy)]
struct Window {
    first: i64,
    last: i64,
    open: bool,
}

struct Quote {
    time: i64,
    bid: Px,
    ask: Px,
}

impl Quote {
    fn mid(&self) -> Px {
        self.bid.midpoint(self.ask)
    }
}

fn quote_at(quotes: &[Quote], time: i64) -> Option<&Quote> {
    quotes[..quotes.partition_point(|quote| quote.time <= time)].last()
}

fn side_index(side: Side) -> usize {
    usize::from(side == Side::Sell)
}

fn ratio(numerator: i128, denominator: i128) -> Option<String> {
    if denominator <= 0 {
        return None;
    }
    let magnitude = numerator.unsigned_abs();
    let divisor = denominator as u128;
    let rounded = (magnitude % divisor * 1_000_000 + divisor / 2) / divisor;
    let whole = magnitude / divisor + rounded / 1_000_000;
    let fraction = rounded % 1_000_000;
    let sign = if numerator < 0 && (whole != 0 || fraction != 0) {
        "-"
    } else {
        ""
    };
    Some(format!("{sign}{whole}.{fraction:06}"))
}
