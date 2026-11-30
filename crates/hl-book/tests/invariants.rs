//! Check the public L2 book against a price-keyed model after each input.

#[path = "invariants/generator.rs"]
mod generator;
#[path = "invariants/model.rs"]
mod model;
#[path = "invariants/scenario.rs"]
mod scenario;

use std::collections::BTreeMap;
use std::fmt::{Debug, Write as _};
use std::io::{self, Write as _};
use std::panic::{AssertUnwindSafe, catch_unwind};

use hl_book::{BookError, DiffOutcome, L2Book};
use hl_types::{L2Diff, L2Snapshot, Level, Px, Qty, Side, Timestamp};
use model::Model;
use scenario::{Edits, Outcome, Step};

#[derive(Debug)]
struct Failure {
    property: &'static str,
    detail: String,
}

fn equal<T: Debug + PartialEq>(
    property: &'static str,
    actual: T,
    expected: T,
) -> Result<(), Failure> {
    if actual == expected {
        Ok(())
    } else {
        Err(Failure {
            property,
            detail: format!("got {actual:?}, expected {expected:?}"),
        })
    }
}

#[derive(Debug, PartialEq)]
struct View<'a> {
    synced: bool,
    time: Option<Timestamp>,
    bids: &'a [Level],
    asks: &'a [Level],
    best_bid: Option<&'a Level>,
    best_ask: Option<&'a Level>,
    snapshot: Option<L2Snapshot>,
}

impl<'a> View<'a> {
    fn read(book: &'a L2Book) -> Self {
        Self {
            synced: book.is_synced(),
            time: book.snapshot_time(),
            bids: book.bids(),
            asks: book.asks(),
            best_bid: book.best_bid(),
            best_ask: book.best_ask(),
            snapshot: book.to_snapshot(),
        }
    }

    fn check(&self, model: Option<&Model>) -> Result<(), Failure> {
        // RFC 0003 D3 / HL-75: errors and gaps lose sync; diffs preserve the snapshot clock.
        equal("sync", self.synced, model.is_some())?;
        equal(
            "snapshot time",
            self.time.map(Timestamp::as_nanos),
            model.and_then(|book| book.time),
        )?;
        for (side, levels) in [(Side::Buy, self.bids), (Side::Sell, self.asks)] {
            // RFC 0003 D3 / HL-73, HL-77: positive levels, strictly best first, one per price.
            equal(
                "positive levels",
                levels
                    .iter()
                    .all(|level| level.px > Px::ZERO && level.qty > Qty::ZERO),
                true,
            )?;
            equal(
                "price order",
                levels.windows(2).all(|pair| match side {
                    Side::Buy => pair[0].px > pair[1].px,
                    Side::Sell => pair[0].px < pair[1].px,
                }),
                true,
            )?;
            // RFC 0003 D3 / HL-71–74, HL-76: compare every price, size and order count.
            let expected = model
                .map(|book| match side {
                    Side::Buy => model::rows(&book.bids, side),
                    Side::Sell => model::rows(&book.asks, side),
                })
                .unwrap_or_default();
            let actual: Vec<_> = levels
                .iter()
                .map(|level| (level.px.as_e8(), level.qty.as_e8(), level.orders))
                .collect();
            equal("model levels", actual, expected)?;
        }
        // HL-77, HL-78: an empty side has no best level.
        equal("best bid", self.best_bid, self.bids.first())?;
        equal("best ask", self.best_ask, self.asks.first())?;

        // RFC 0003 D3 / HL-75, HL-76: a stored snapshot restores the same visible book and cutoff.
        equal("snapshot presence", self.snapshot.is_some(), self.synced)?;
        if let Some(snapshot) = &self.snapshot {
            equal("snapshot bids", snapshot.bids.as_slice(), self.bids)?;
            equal("snapshot asks", snapshot.asks.as_slice(), self.asks)?;
            let restored = L2Book::from_snapshot(snapshot, self.time).map_err(|error| Failure {
                property: "snapshot round trip",
                detail: error.to_string(),
            })?;
            equal("snapshot round trip", &View::read(&restored), self)?;
        }
        Ok(())
    }
}

fn run_case(
    steps: &[Step],
    mut record: impl FnMut((&Step, Outcome)),
) -> Result<(), (usize, Failure)> {
    let (mut book, mut replay, mut model) = (L2Book::new(), L2Book::new(), None);
    for (index, step) in steps.iter().enumerate() {
        // RFC 0003 D3: damaged inputs return a book outcome, including loss of sync.
        let checked = catch_unwind(AssertUnwindSafe(|| {
            let actual = step.drive(&mut book);
            let repeated = step.drive(&mut replay);
            let view = View::read(&book);
            // RFC 0006 D9: replay the same inputs on a fresh book; compare every observable.
            equal("replay outcome", actual, repeated)?;
            equal("replay state", &view, &View::read(&replay))?;
            equal("input outcome", actual, Model::advance(&mut model, step))?;
            // RFC 0003 D3 / HL-77: restoring damaged depth must also reject the input.
            if let (Step::Snapshot { bids, asks, time }, Err(error)) = (step, actual) {
                let snapshot = scenario::snapshot(bids, asks);
                for cutoff in [None, time.map(Timestamp::from_nanos)] {
                    equal(
                        "invalid snapshot restore",
                        L2Book::from_snapshot(&snapshot, cutoff).err(),
                        Some(error),
                    )?;
                }
            }
            view.check(model.as_ref())?;
            record((step, actual));
            Ok(())
        }));
        match checked {
            Ok(Ok(())) => {}
            Ok(Err(failure)) => return Err((index, failure)),
            Err(payload) => {
                let detail = payload
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| payload.downcast_ref::<&str>().copied())
                    .unwrap_or("unknown panic");
                return Err((
                    index,
                    Failure {
                        property: "no panic",
                        detail: detail.to_owned(),
                    },
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn stale_removals_and_recovery_use_the_source_snapshot() {
    let edits = Edits {
        remove: vec![2, 0],
        set: vec![(8, 4, 0), (7, 3, 0)],
    };
    let steps = [
        Step::Snapshot {
            time: Some(4),
            bids: vec![(9, 1, 2), (8, 2, 3), (7, 3, 4)],
            asks: vec![],
        },
        Step::Diff {
            time: 4,
            bids: edits.clone(),
            asks: Edits::default(),
        },
        Step::Diff {
            time: 6,
            bids: edits.clone(),
            asks: Edits::default(),
        },
        Step::FeedGap,
        Step::Diff {
            time: 5,
            bids: edits.clone(),
            asks: Edits::default(),
        },
        Step::Snapshot {
            time: None,
            bids: vec![],
            asks: vec![(11, 4, 2)],
        },
        Step::Diff {
            time: 3,
            bids: Edits::default(),
            asks: edits,
        },
        Step::Desync,
    ];
    if let Err((index, failure)) = run_case(&steps, |_| {}) {
        panic!("{} at step {index}: {}", failure.property, failure.detail);
    }
}

#[test]
fn applied_diff_levels_have_unknown_order_counts() {
    // RFC 0003 D3 / HL-74: every set level has zero orders; untouched snapshot levels keep theirs.
    let original = scenario::snapshot(&[(8, 1, 2), (7, 5, 4)], &[(11, 2, 6), (14, 3, 5)]);
    let mut book = L2Book::from_snapshot(&original, Some(Timestamp::EPOCH)).expect("snapshot");
    let updates = scenario::snapshot(&[(9, 2, 7), (8, 3, 8)], &[(11, 4, 9), (12, 5, 10)]);
    let diff = L2Diff {
        set_bids: updates.bids,
        set_asks: updates.asks,
        ..L2Diff::default()
    };
    assert_eq!(
        book.apply_diff(&diff, Timestamp::from_nanos(1)),
        Ok(DiffOutcome::Applied)
    );
    assert_eq!(
        book.to_snapshot(),
        Some(scenario::snapshot(
            &[(9, 2, 0), (8, 3, 0), (7, 5, 4)],
            &[(11, 4, 0), (12, 5, 0), (14, 3, 5)],
        ))
    );
}

fn reduce<T: Clone>(mut steps: Vec<T>, mut reproduces: impl FnMut(&[T]) -> bool) -> Vec<T> {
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

fn fail(seed: u64, prefix: &[Step], failure: Failure) -> ! {
    let mut detail = failure.detail.clone();
    let reduced = reduce(prefix.to_vec(), |trial| {
        let Err((_, other)) = run_case(trial, |_| {}) else {
            return false;
        };
        if other.property != failure.property
            || (matches!(
                failure.property,
                "input outcome" | "replay outcome" | "no panic"
            ) && other.detail != failure.detail)
        {
            return false;
        }
        detail = other.detail;
        true
    });
    let mut case =
        format!("#[test]\nfn regression_seed_{seed}() {{\n    use Step::*;\n    run_case(&[\n");
    for step in &reduced {
        let expression = format!("{step:?}").replace('[', "vec![");
        writeln!(case, "        {expression},").expect("write step");
    }
    case.push_str("    ], |_| {}).expect(\"book invariants\");\n}");
    panic!(
        "{} failed at seed {seed}, step {} (reduced to {}): {detail}\n\n{case}",
        failure.property,
        prefix.len(),
        reduced.len()
    );
}

fn outcome_name(outcome: Outcome) -> &'static str {
    match outcome {
        Ok(None) => "no diff outcome",
        Ok(Some(DiffOutcome::Applied)) => "applied",
        Ok(Some(DiffOutcome::SkippedStale)) => "skipped stale",
        Err(BookError::NotSynced) => "not synced",
        Err(BookError::Crossed) => "crossed",
        Err(BookError::InvalidLevel { side: Side::Buy }) => "invalid bid",
        Err(BookError::InvalidLevel { side: Side::Sell }) => "invalid ask",
        Err(BookError::Unsorted { side: Side::Buy }) => "unsorted bids",
        Err(BookError::Unsorted { side: Side::Sell }) => "unsorted asks",
        Err(BookError::PositionOutOfRange {
            side: Side::Buy, ..
        }) => "bad bid position",
        Err(BookError::PositionOutOfRange {
            side: Side::Sell, ..
        }) => "bad ask position",
    }
}

#[derive(Default)]
struct ListLengths {
    generated: [usize; 4],
    applied: [usize; 4],
    applied_wide_sides: [usize; 3],
}

impl ListLengths {
    fn record(&mut self, bids: usize, asks: usize, applied: bool) {
        for len in [bids, asks] {
            let bucket = match len {
                0 => 0,
                1..=3 => 1,
                4..=15 => 2,
                _ => 3,
            };
            self.generated[bucket] += 1;
            if applied {
                self.applied[bucket] += 1;
            }
        }
        if applied {
            match (bids, asks) {
                (16.., 0) => self.applied_wide_sides[0] += 1,
                (0, 16..) => self.applied_wide_sides[1] += 1,
                (16.., 16..) => self.applied_wide_sides[2] += 1,
                _ => {}
            }
        }
    }
}

fn exercise(seeds: u64, steps_per_seed: usize) {
    let mut inputs = BTreeMap::new();
    let mut outcomes = BTreeMap::new();
    let mut sets = ListLengths::default();
    let mut removals = ListLengths::default();
    for seed in 0..seeds {
        let steps = generator::generate(seed, steps_per_seed, |input| {
            *inputs.entry(input).or_insert(0_usize) += 1;
        });
        if let Err((index, failure)) = run_case(&steps, |(step, outcome)| {
            *outcomes.entry(outcome_name(outcome)).or_insert(0_usize) += 1;
            if let Step::Diff { bids, asks, .. } = step {
                let applied = outcome == Ok(Some(DiffOutcome::Applied));
                sets.record(bids.set.len(), asks.set.len(), applied);
                removals.record(bids.remove.len(), asks.remove.len(), applied);
            }
        }) {
            fail(seed, &steps[..=index], failure);
        }
    }
    let total = seeds as usize * steps_per_seed;
    writeln!(
        io::stdout().lock(),
        "{seeds} seeds x {steps_per_seed} steps = {total}\ninputs {inputs:?}\noutcomes {outcomes:?}"
    )
    .expect("write coverage");
    assert_eq!(inputs.values().sum::<usize>(), total);
    assert_eq!(outcomes.values().sum::<usize>(), total);
    assert_eq!(inputs.len(), generator::INPUTS.len(), "input coverage");
    assert_eq!(outcomes.len(), 11, "outcome coverage");
    for (name, lengths) in [("set", sets), ("removal", removals)] {
        writeln!(
            io::stdout().lock(),
            "{name} list lengths [0, 1-3, 4-15, 16+] generated {:?}, applied {:?}\n\
             {name} lists of 16+ in applied diffs [bids only, asks only, both] {:?}",
            lengths.generated,
            lengths.applied,
            lengths.applied_wide_sides
        )
        .expect("write list lengths");
        assert!(
            lengths.applied.iter().all(|&count| count > 0),
            "{name} lengths"
        );
        assert!(
            lengths.applied_wide_sides.iter().all(|&count| count > 0),
            "{name} lists of 16+ on one and both sides"
        );
    }
}

#[test]
fn generated_sequences() {
    exercise(200, 2_000);
}

#[test]
#[ignore = "larger generated corpus"]
fn extended_sequences() {
    exercise(1_000, 4_000);
}

#[test]
fn reducer_keeps_the_steps_that_trigger_a_failure() {
    let reduced = reduce((0..32).collect(), |steps| {
        steps.contains(&2) && steps.contains(&21)
    });
    assert_eq!(reduced, [2, 21]);
}

#[test]
#[ignore = "RFC 0003 D3 / HL-72 leave conflicting sizes for one price in one diff unspecified"]
fn conflicting_sets_in_one_diff_use_the_last_size() {
    let mut book = L2Book::new();
    Step::Snapshot {
        time: Some(7),
        bids: vec![],
        asks: vec![],
    }
    .drive(&mut book)
    .expect("snapshot");
    Step::Diff {
        time: 8,
        bids: Edits {
            remove: vec![],
            set: vec![(42, 1, 0), (42, 3, 0)],
        },
        asks: Edits::default(),
    }
    .drive(&mut book)
    .expect("diff");
    assert_eq!(book.best_bid().map(|level| level.qty.as_e8()), Some(3));
}
