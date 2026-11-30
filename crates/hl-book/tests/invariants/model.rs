use std::collections::BTreeMap;

use hl_book::{BookError, DiffOutcome};
use hl_types::Side;

use super::scenario::{Edits, Outcome, Row, Step};

type Levels = BTreeMap<i64, (i64, u32)>;

#[derive(Default)]
pub(super) struct Model {
    pub bids: Levels,
    pub asks: Levels,
    pub time: Option<i64>,
}

pub(super) fn rows(levels: &Levels, side: Side) -> Vec<Row> {
    let mut result: Vec<_> = levels
        .iter()
        .map(|(&px, &(qty, orders))| (px, qty, orders))
        .collect();
    if side == Side::Buy {
        result.reverse();
    }
    result
}

fn snapshot_side(side: Side, input: &[Row]) -> Result<Levels, BookError> {
    if input.iter().any(|&(px, qty, _)| px <= 0 || qty <= 0) {
        return Err(BookError::InvalidLevel { side });
    }
    let levels = input
        .iter()
        .map(|&(px, qty, orders)| (px, (qty, orders)))
        .collect();
    if rows(&levels, side) != input {
        return Err(BookError::Unsorted { side });
    }
    Ok(levels)
}

fn edit_side(levels: &mut Levels, side: Side, edits: &Edits) -> Result<(), BookError> {
    // HL-71: resolve all ranks against the old price keys before erasing any.
    let mut prices = Vec::with_capacity(edits.remove.len());
    for &position in &edits.remove {
        let rank = position as usize;
        let price = match side {
            Side::Buy => levels.keys().rev().nth(rank),
            Side::Sell => levels.keys().nth(rank),
        };
        prices.push(*price.ok_or(BookError::PositionOutOfRange {
            side,
            position,
            levels: levels.len(),
        })?);
    }
    for price in prices {
        levels.remove(&price);
    }
    // RFC 0003 D3 / HL-72–74: sets insert or replace after removals.
    for &(px, qty, _) in &edits.set {
        if px <= 0 || qty <= 0 {
            return Err(BookError::InvalidLevel { side });
        }
        levels.insert(px, (qty, 0));
    }
    Ok(())
}

impl Model {
    fn uncrossed(&self) -> Result<(), BookError> {
        if let (Some(bid), Some(ask)) = (self.bids.keys().next_back(), self.asks.keys().next())
            && bid >= ask
        {
            return Err(BookError::Crossed);
        }
        Ok(())
    }

    fn edit(&mut self, bids: &Edits, asks: &Edits) -> Result<(), BookError> {
        edit_side(&mut self.bids, Side::Buy, bids)?;
        edit_side(&mut self.asks, Side::Sell, asks)?;
        self.uncrossed()
    }

    pub fn advance(state: &mut Option<Self>, step: &Step) -> Outcome {
        match step {
            Step::Snapshot { time, bids, asks } => {
                if time.is_some() {
                    *state = None;
                }
                let next = Self {
                    bids: snapshot_side(Side::Buy, bids)?,
                    asks: snapshot_side(Side::Sell, asks)?,
                    time: *time,
                };
                next.uncrossed()?;
                *state = Some(next);
                Ok(None)
            }
            Step::Diff { time, bids, asks } => {
                let book = state.as_mut().ok_or(BookError::NotSynced)?;
                // RFC 0003 D3 / HL-75: only a snapshot establishes a cutoff.
                if book.time.is_some_and(|cutoff| *time <= cutoff) {
                    return Ok(Some(DiffOutcome::SkippedStale));
                }
                let result = book.edit(bids, asks);
                if result.is_err() {
                    *state = None;
                }
                result.map(|()| Some(DiffOutcome::Applied))
            }
            Step::FeedGap | Step::Desync => {
                *state = None;
                Ok(None)
            }
        }
    }
}
