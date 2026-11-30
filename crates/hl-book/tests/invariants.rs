//! Check the public L2 book against a price-keyed model after each input.

#[path = "invariants/model.rs"]
mod model;
#[path = "invariants/scenario.rs"]
mod scenario;

use std::fmt::Debug;
use std::panic::{AssertUnwindSafe, catch_unwind};

use hl_book::L2Book;
use hl_types::{L2Snapshot, Level, Px, Qty, Side, Timestamp};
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

fn run_case(steps: &[Step], mut record: impl FnMut(Outcome)) -> Result<(), (usize, Failure)> {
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
            view.check(model.as_ref())?;
            record(actual);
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
        set: vec![(8, 4), (7, 3)],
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
