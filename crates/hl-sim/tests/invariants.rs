//! Deterministic sequences of public simulated venue inputs.

#[path = "invariants/driver.rs"]
mod driver;
#[path = "invariants/ledger.rs"]
mod ledger;
#[path = "invariants/market.rs"]
mod market;
#[path = "invariants/open_orders.rs"]
mod open_orders;
#[path = "invariants/scenario.rs"]
mod scenario;

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::panic::Location;

use driver::{Observer, drive, gateway};
use hl_types::{
    InstrumentId, L2Snapshot, OrderAction, OrderEvent, OrderEventKind, Side, TimeInForce, Timestamp,
};
use scenario::{Op, Step};

type Check = Result<(), Failure>;

#[derive(Debug)]
struct Failure {
    property: &'static str,
    detail: String,
    check: &'static Location<'static>,
}

impl Failure {
    #[track_caller]
    fn new(property: &'static str, detail: impl Into<String>) -> Self {
        Self {
            property,
            detail: detail.into(),
            check: Location::caller(),
        }
    }
}

#[derive(Debug, Default)]
struct Counts {
    inputs: BTreeMap<&'static str, usize>,
    reports: BTreeMap<&'static str, usize>,
    pending: usize,
    undelivered: usize,
    scarce_different_prices: usize,
    scarce_same_price: usize,
    snapshots_while_pending: usize,
    snapshots_crossing_pending_limits: usize,
}

impl Counts {
    fn record(&mut self, op: Op, delivered: &[OrderEvent]) {
        let input = match op {
            Op::Place { .. } => "place",
            Op::Modify { .. } => "modify",
            Op::Cancel { .. } => "cancel",
            Op::CancelAll(_) => "cancel_all",
            Op::Bbo { .. } => "bbo",
            Op::Snapshot { .. } => "snapshot",
            Op::Trade { .. } => "trade",
            Op::Gap { .. } => "feed_gap",
            Op::Advance => "advance",
        };
        *self.inputs.entry(input).or_default() += 1;
        for report in delivered {
            let kind = match report.kind {
                OrderEventKind::Accepted { .. } => "accepted",
                OrderEventKind::Rejected { .. } => "rejected",
                OrderEventKind::Modified { .. } => "modified",
                OrderEventKind::ModifyRejected { .. } => "modify_rejected",
                OrderEventKind::Canceled { .. } => "canceled",
                OrderEventKind::CancelRejected { .. } => "cancel_rejected",
                OrderEventKind::Filled(_) => "filled",
            };
            *self.reports.entry(kind).or_default() += 1;
        }
    }

    fn record_snapshot(
        &mut self,
        instrument: InstrumentId,
        snapshot: &L2Snapshot,
        pending: &VecDeque<(Timestamp, OrderAction)>,
    ) {
        if pending.is_empty() {
            return;
        }
        self.snapshots_while_pending += 1;
        if pending.iter().any(|(_, action)| {
            let OrderAction::Place { order, .. } = action else {
                return false;
            };
            order.instrument == instrument
                && order.tif == TimeInForce::Alo
                && !order.reduce_only
                && order.px.is_positive()
                && order.qty.is_positive()
                && match order.side {
                    Side::Buy => snapshot.asks.first().is_some_and(|ask| order.px >= ask.px),
                    Side::Sell => snapshot.bids.first().is_some_and(|bid| order.px <= bid.px),
                }
        }) {
            self.snapshots_crossing_pending_limits += 1;
        }
    }
}

fn run_case(seed: u64, steps: &[Step]) -> Result<Counts, (usize, Failure)> {
    let (config, rules) = scenario::configuration(seed);
    let mut sim = gateway(config, rules.clone());
    let mut replay = gateway(config, rules.clone());
    let mut observer = Observer::new(config, rules.clone());
    let mut audit = open_orders::Audit::new(config, rules);
    let (mut reports, mut replayed) = (Vec::new(), Vec::new());
    let mut counts = Counts::default();
    for (index, &step) in steps.iter().enumerate() {
        drive(&mut sim, step, &mut reports).map_err(|e| (index, e))?;
        drive(&mut replay, step, &mut replayed).map_err(|e| (index, e))?;
        // RFC 0008 D8: replay the inputs on a fresh gateway and compare every
        // field and the order of reports, including polls that returned none.
        if !reports.is_empty() || !replayed.is_empty() {
            let actual = format!("{reports:?}");
            let repeated = format!("{replayed:?}");
            if actual.as_bytes() != repeated.as_bytes() {
                return Err((
                    index,
                    Failure::new("replay", format!("{actual} replayed as {repeated}")),
                ));
            }
        }
        observer
            .step(step, &sim, &reports, &mut counts)
            .map_err(|e| (index, e))?;
        audit
            .check(
                &steps[..=index],
                observer.first_pending_effect(),
                &observer.ledger,
            )
            .map_err(|e| (index, e))?;
        counts.record(step.op, &reports);
    }
    // RFC 0008 D6/D7: the inclusive cutoff keeps unproved actions and
    // determined reports still waiting for delivery as distinct counts.
    counts.pending = observer.pending();
    counts.undelivered = sim.undelivered_reports();
    Ok(counts)
}

// Start at the first failing prefix. Try removing contiguous chunks, then
// single steps, restarting after a deletion so earlier steps can drop out too.
fn reduce<T: Copy>(mut steps: Vec<T>, reproduces: impl Fn(&[T]) -> bool) -> Vec<T> {
    let mut width = steps.len().div_ceil(2);
    while width > 0 {
        let mut start = 0;
        while start < steps.len() {
            let mut trial = steps.clone();
            trial.drain(start..(start + width).min(steps.len()));
            if reproduces(&trial) {
                steps = trial;
                start = 0;
            } else {
                start += width;
            }
        }
        width /= 2;
    }
    steps
}

fn fail(seed: u64, steps: &[Step], index: usize, failure: Failure) -> ! {
    let reduced = reduce(steps[..=index].to_vec(), |trial| {
        run_case(seed, trial).is_err_and(|(_, other)| {
            other.property == failure.property && other.check == failure.check
        })
    });
    let (_, reduced_failure) = run_case(seed, &reduced).expect_err("reduced case reproduces");
    let mut case = format!(
        "#[test]\nfn regression_seed_{seed}() {{\n    use scenario::Op::*;\n    use hl_types::{{Side::*, TimeInForce::*}};\n    run_case({seed}, &[\n"
    );
    for step in &reduced {
        writeln!(case, "        {step:?},").expect("write to string");
    }
    case.push_str("    ]).expect(\"simulator invariants\");\n}");
    panic!(
        "{} failed at seed {seed}, step {} (reduced to {}): {}\n\n{case}",
        failure.property,
        index + 1,
        reduced.len(),
        reduced_failure.detail
    );
}

fn exercise(seeds: u64, steps_per_seed: usize) {
    let mut totals = Counts::default();
    for seed in 0..seeds {
        let steps = scenario::generate(seed, steps_per_seed);
        let counts =
            run_case(seed, &steps).unwrap_or_else(|(index, e)| fail(seed, &steps, index, e));
        for (kind, n) in counts.inputs {
            *totals.inputs.entry(kind).or_default() += n;
        }
        for (kind, n) in counts.reports {
            *totals.reports.entry(kind).or_default() += n;
        }
        totals.pending += counts.pending;
        totals.undelivered += counts.undelivered;
        totals.scarce_different_prices += counts.scarce_different_prices;
        totals.scarce_same_price += counts.scarce_same_price;
        totals.snapshots_while_pending += counts.snapshots_while_pending;
        totals.snapshots_crossing_pending_limits += counts.snapshots_crossing_pending_limits;
    }
    let steps: usize = totals.inputs.values().sum();
    assert_eq!(steps, seeds as usize * steps_per_seed);
    assert_eq!(
        totals.inputs.len(),
        9,
        "input coverage: {:?}",
        totals.inputs
    );
    assert_eq!(
        totals.reports.len(),
        7,
        "report coverage: {:?}",
        totals.reports
    );
    assert!(
        totals.scarce_different_prices > 0,
        "no scarce trade across different prices"
    );
    assert!(
        totals.scarce_same_price > 0,
        "no scarce trade at a shared price"
    );
    assert!(
        totals.snapshots_crossing_pending_limits > 0,
        "no snapshot crossed a pending ALO placement's limit price"
    );
    // Keep coverage visible under the default capturing test harness.
    writeln!(io::stdout().lock(),
        "{seeds} seeds x {steps_per_seed} steps = {steps}\ninputs {:?}\nreports {:?}\nscarce trades: {} across different prices, {} at a shared price\nsnapshots while actions were pending: {}, including {} crossing a pending ALO limit\nat cutoff: {} unproved actions, {} undelivered reports",
        totals.inputs, totals.reports, totals.scarce_different_prices, totals.scarce_same_price,
        totals.snapshots_while_pending, totals.snapshots_crossing_pending_limits,
        totals.pending, totals.undelivered
    ).expect("write coverage");
}

#[test]
fn generated_sequences() {
    exercise(200, 2_000);
}

/// Run with `cargo test --offline -p hl-sim --test invariants extended_sequences -- --ignored`.
#[test]
#[ignore = "larger generated corpus"]
fn extended_sequences() {
    exercise(1_000, 4_000);
}

#[test]
fn reducer_retains_only_steps_needed_for_the_same_failure() {
    let reduced = reduce((0..30).collect(), |steps| {
        steps.contains(&3) && steps.contains(&27)
    });
    assert_eq!(reduced, [3, 27]);
}
