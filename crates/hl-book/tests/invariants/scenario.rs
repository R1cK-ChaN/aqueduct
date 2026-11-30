use hl_book::{BookError, DiffOutcome, L2Book};
use hl_types::{
    InstrumentId, L2Diff, L2Snapshot, Level, MarketEvent, MarketEventKind, Px, Qty, Timestamp,
};

pub(super) type Row = (i64, i64, u32);
pub(super) type Outcome = Result<Option<DiffOutcome>, BookError>;

#[derive(Clone, Debug, Default)]
pub(super) struct Edits {
    pub remove: Vec<u32>,
    pub set: Vec<(i64, i64)>,
}

#[derive(Clone, Debug)]
pub(super) enum Step {
    Snapshot {
        time: Option<i64>,
        bids: Vec<Row>,
        asks: Vec<Row>,
    },
    Diff {
        time: i64,
        bids: Edits,
        asks: Edits,
    },
    FeedGap,
    Desync,
}

fn level((price, size, orders): Row) -> Level {
    Level {
        px: Px::from_e8(price),
        qty: Qty::from_e8(size),
        orders,
    }
}

pub(super) fn snapshot(bids: &[Row], asks: &[Row]) -> L2Snapshot {
    L2Snapshot {
        bids: bids.iter().copied().map(level).collect(),
        asks: asks.iter().copied().map(level).collect(),
    }
}

impl Edits {
    fn levels(&self) -> Vec<Level> {
        self.set
            .iter()
            .map(|&(px, qty)| level((px, qty, 0)))
            .collect()
    }
}

impl Step {
    pub fn drive(&self, book: &mut L2Book) -> Outcome {
        let (time, kind) = match self {
            Self::Snapshot { time, bids, asks } => {
                let snapshot = snapshot(bids, asks);
                let Some(time) = time else {
                    *book = L2Book::from_snapshot(&snapshot, None)?;
                    return Ok(None);
                };
                (*time, MarketEventKind::L2Snapshot(snapshot))
            }
            Self::Diff { time, bids, asks } => (
                *time,
                MarketEventKind::L2Diff(L2Diff {
                    remove_bids: bids.remove.clone(),
                    remove_asks: asks.remove.clone(),
                    set_bids: bids.levels(),
                    set_asks: asks.levels(),
                }),
            ),
            Self::FeedGap => (0, MarketEventKind::FeedGap),
            Self::Desync => {
                book.desync();
                return Ok(None);
            }
        };
        book.apply(&MarketEvent {
            instrument: InstrumentId::new(42),
            ts_exch: Timestamp::from_nanos(time),
            ts_local: Timestamp::from_nanos(90_000),
            kind,
        })
    }
}
