use super::model::Model;
use super::scenario::{Edits, Row, Step};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Input {
    Snapshot,
    EmptySide,
    Restore,
    Unsorted,
    DuplicatePrice,
    InvalidSnapshot,
    CrossedSnapshot,
    LimitSnapshot,
    Set,
    RemoveAndSet,
    BatchDiff,
    MoveSpread,
    RepeatedSet,
    MissingPosition,
    InvalidSet,
    CrossedDiff,
    LimitDiff,
    FeedGap,
    Desync,
}

use Input::*;

pub(super) const INPUTS: &[Input] = &[
    Snapshot,
    EmptySide,
    Restore,
    Unsorted,
    DuplicatePrice,
    InvalidSnapshot,
    CrossedSnapshot,
    LimitSnapshot,
    Set,
    RemoveAndSet,
    BatchDiff,
    MoveSpread,
    RepeatedSet,
    MissingPosition,
    InvalidSet,
    CrossedDiff,
    LimitDiff,
    FeedGap,
    Desync,
];

struct Generator(u64);

impl Generator {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut bits = self.0;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (bits ^ (bits >> 31)) % bound
    }

    fn input(&mut self) -> Input {
        match self.below(17) {
            0..=6 => Set,
            7..=9 => RemoveAndSet,
            10..=11 => Snapshot,
            12 => BatchDiff,
            _ => INPUTS[self.below(INPUTS.len() as u64) as usize],
        }
    }

    fn rows(&mut self, bid: bool, deep: bool) -> Vec<Row> {
        let depth = if deep {
            16 + self.below(9)
        } else {
            1 + self.below(6)
        };
        (0..depth as i64)
            .map(|offset| {
                let px = if bid { 45 - offset } else { 49 + offset };
                (px, 1 + self.below(32) as i64, self.below(12) as u32)
            })
            .collect()
    }

    fn damage(&mut self, px: &mut i64, qty: &mut i64) {
        let value = [0, -1, i64::MIN][self.below(3) as usize];
        if self.below(2) == 0 {
            *px = value
        } else {
            *qty = value
        }
    }

    fn snapshot(&mut self, input: Input, at: i64) -> Step {
        let deep = input == Snapshot && self.below(4) == 0;
        let (mut bids, mut asks) = (self.rows(true, deep), self.rows(false, deep));
        let bid = self.below(2) == 0;
        let side = if bid { &mut bids } else { &mut asks };
        match input {
            Snapshot | Restore => {}
            EmptySide => {
                side.clear();
                if self.below(3) == 0 {
                    bids.clear();
                    asks.clear();
                }
            }
            Unsorted | DuplicatePrice => {
                let (px, qty, orders) = side[0];
                side.insert(0, (px, qty + 1, orders));
                if input == Unsorted {
                    side[0].0 += if bid { -1 } else { 1 };
                }
            }
            InvalidSnapshot => {
                let (px, qty, _) = &mut side[0];
                self.damage(px, qty);
            }
            CrossedSnapshot => bids[0].0 = asks[0].0 + self.below(2) as i64,
            LimitSnapshot => {
                let low = (1, i64::MAX, 0);
                let high = (i64::MAX, i64::MAX, u32::MAX);
                (bids, asks) = match self.below(3) {
                    0 => (vec![high, low], vec![]),
                    1 => (vec![], vec![low, high]),
                    _ => (vec![(i64::MAX - 1, 1, u32::MAX), low], vec![high]),
                };
            }
            _ => unreachable!("snapshot input"),
        }
        Step::Snapshot {
            time: (input != Restore).then_some(at),
            bids,
            asks,
        }
    }

    fn edits(&mut self, bid: bool, depth: usize, remove: bool) -> Edits {
        let mut edits = Edits::default();
        if remove && depth > 0 {
            let mut ranks: Vec<_> = (0..depth as u32).collect();
            for _ in 0..=self.below(depth.min(4) as u64) {
                let index = self.below(ranks.len() as u64) as usize;
                edits.remove.push(ranks.swap_remove(index));
            }
        }
        for _ in 0..self.below(4) {
            let base = if bid { 39 } else { 47 };
            let px = base + self.below(8) as i64;
            if !edits.set.iter().any(|&(price, _, _)| price == px) {
                edits.set.push((px, 1 + self.below(32) as i64, 0));
            }
        }
        edits
    }

    fn one_or_both(&mut self) -> (bool, bool) {
        match self.below(3) {
            0 => (true, false),
            1 => (false, true),
            _ => (true, true),
        }
    }

    fn batch<T: Copy>(&mut self, mut choices: Vec<T>) -> Vec<T> {
        if choices.is_empty() {
            return choices;
        }
        let count = 1 + self.below(choices.len().min(24) as u64) as usize;
        for index in 0..count {
            let pick = index + self.below((choices.len() - index) as u64) as usize;
            choices.swap(index, pick);
        }
        choices.truncate(count);
        if self.below(2) == 0 {
            let repeat = choices[self.below(count as u64) as usize];
            choices.insert(self.below((count + 1) as u64) as usize, repeat);
        }
        choices
    }

    fn batch_diff(&mut self, time: i64, bid_depth: usize, ask_depth: usize) -> Step {
        let (on_bids, on_asks) = self.one_or_both();
        let (set, remove) = self.one_or_both();
        let (mut bids, mut asks) = (Edits::default(), Edits::default());
        for (active, base, depth, edits) in [
            (on_bids, 15, bid_depth, &mut bids),
            (on_asks, 47, ask_depth, &mut asks),
        ] {
            if !active {
                continue;
            }
            if set {
                let levels = (base..base + 32)
                    .map(|px| (px, 1 + self.below(32) as i64, 0))
                    .collect();
                edits.set = self.batch(levels);
            }
            if remove {
                edits.remove = self.batch((0..depth as u32).collect());
                if self.below(2) == 0 {
                    edits.remove.sort_unstable();
                }
            }
        }
        Step::Diff { time, bids, asks }
    }

    fn diff(&mut self, input: Input, time: i64, model: Option<&Model>) -> Step {
        let (bid_depth, ask_depth) =
            model.map_or((0, 0), |book| (book.bids.len(), book.asks.len()));
        if input == BatchDiff {
            return self.batch_diff(time, bid_depth, ask_depth);
        }
        let mut bids = self.edits(true, bid_depth, input == RemoveAndSet);
        let mut asks = self.edits(false, ask_depth, input == RemoveAndSet);
        let (side, depth, px) = if self.below(2) == 0 {
            (&mut bids, bid_depth, 42)
        } else {
            (&mut asks, ask_depth, 50)
        };
        match input {
            Set | RemoveAndSet => {}
            MoveSpread => {
                let base = if self.below(2) == 0 { 30 } else { 60 };
                bids = Edits {
                    remove: (0..bid_depth as u32).rev().collect(),
                    set: vec![(base, 3, 0)],
                };
                asks = Edits {
                    remove: (0..ask_depth as u32).collect(),
                    set: vec![(base + 1, 2, 0)],
                };
            }
            RepeatedSet => {
                let size = 1 + self.below(32) as i64;
                side.set = vec![(px, size, 0), (px, size, 0)];
            }
            MissingPosition => {
                if depth > 0 {
                    side.remove.push(0);
                }
                side.remove.push(if self.below(2) == 0 {
                    depth as u32
                } else {
                    u32::MAX
                });
            }
            InvalidSet => {
                let (mut price, mut size) = (px, 1);
                self.damage(&mut price, &mut size);
                side.set.push((price, size, 0));
            }
            CrossedDiff => {
                bids.set = vec![(50 + self.below(2) as i64, 1, 0)];
                asks.set = vec![(50, 2, 0)];
            }
            LimitDiff => {
                (bids.set, asks.set) = match (bid_depth, ask_depth) {
                    (_, 0) => (vec![(i64::MAX, i64::MAX, u32::MAX)], vec![]),
                    (0, _) => (vec![], vec![(1, i64::MAX, u32::MAX)]),
                    _ => (vec![(1, i64::MAX, u32::MAX)], vec![(i64::MAX, 1, u32::MAX)]),
                };
            }
            _ => unreachable!("diff input"),
        }
        Step::Diff { time, bids, asks }
    }
}

pub(super) fn generate(seed: u64, count: usize, mut record: impl FnMut(Input)) -> Vec<Step> {
    let mut rng = Generator(seed);
    let mut model: Option<Model> = None;
    let mut previous = 0;
    (0..count)
        .map(|index| {
            let input = if index == 0 { Set } else { rng.input() };
            let now = index as i64;
            let cutoff = model.as_ref().and_then(|book| book.time).unwrap_or(now);
            let step = match input {
                Snapshot | EmptySide | Restore | Unsorted | DuplicatePrice | InvalidSnapshot
                | CrossedSnapshot | LimitSnapshot => {
                    let at = now - rng.below(9) as i64;
                    rng.snapshot(input, at)
                }
                FeedGap => Step::FeedGap,
                Desync => Step::Desync,
                _ => {
                    let time = match rng.below(8) {
                        0 => cutoff,
                        1 => cutoff - 1,
                        2 => cutoff + 1,
                        3 => previous,
                        _ => now + 2,
                    };
                    previous = time;
                    rng.diff(input, time, model.as_ref())
                }
            };
            let _ = Model::advance(&mut model, &step);
            record(input);
            step
        })
        .collect()
}
