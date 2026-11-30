//! Generated fill and mark paths through the public ledger.

#[path = "support/account.rs"]
mod account;
#[path = "support/corpus.rs"]
mod corpus;

use account::{Account, Entry, Fault, Step, UNIT};
use corpus::{Counts, Rng, exercise};
use hl_ledger::{Ledger, LedgerError};
use hl_types::{Fill, InstrumentId, Liquidity, OrderId, Px, Qty, Side, TradeId, Usd};

const SYNTH: InstrumentId = InstrumentId::new(17);
const KINDS: &[&str] = &[
    "buy",
    "sell",
    "mark",
    "cost",
    "rebate",
    "zero fee",
    "equal time",
    "older time",
    "applied",
    "inexact",
    "overflow",
    "unmarked position",
];

fn fill(side: Side, price: i64, size: i64, fee: i64) -> Entry {
    Entry::Fill {
        side,
        price,
        size,
        fee,
    }
}

fn magnitude(rng: &mut Rng) -> i64 {
    match rng.below(12) {
        0 => 1,
        1 => i64::MAX - rng.below(4) as i64,
        2 => 1 + rng.below(i64::MAX as u64) as i64,
        3 => 1 + rng.below(UNIT as u64) as i64,
        4..=6 => (1 + rng.below(80) as i64) * (UNIT / 8),
        _ => (1 + rng.below(100) as i64) * UNIT,
    }
}

fn generate(seed: u64, length: usize) -> Vec<Step> {
    let mut rng = Rng::new(seed);
    let side = if rng.below(2) == 0 {
        Side::Buy
    } else {
        Side::Sell
    };
    let opening = match seed % 5 {
        0 => [
            fill(side, i64::MAX, UNIT, 0),
            fill(side.opposite(), 1, UNIT, 0),
        ],
        1 => [
            fill(Side::Sell, UNIT / 2, i64::MAX - 1, 0),
            fill(Side::Sell, UNIT / 2, 2, 0),
        ],
        2 => [Entry::Mark(UNIT), fill(side, UNIT, UNIT, i64::MIN)],
        3 => [fill(side, UNIT, UNIT / 2, 1), Entry::Mark(1)],
        _ => [Entry::Mark(UNIT), fill(side, 2 * UNIT, UNIT, -1)],
    };
    let mut time = 0;
    (0..length)
        .map(|index| {
            time += rng.below(5) as i64 - 2;
            let entry = if let Some(entry) = opening.get(index) {
                *entry
            } else if rng.below(4) == 0 {
                Entry::Mark(magnitude(&mut rng))
            } else {
                let side = if rng.below(2) == 0 {
                    Side::Buy
                } else {
                    Side::Sell
                };
                let fee = match rng.below(9) {
                    0 => i64::MIN,
                    1 => i64::MAX,
                    2..=4 => 0,
                    _ => rng.below(201) as i64 - 100,
                };
                fill(side, magnitude(&mut rng), magnitude(&mut rng), fee)
            };
            Step { time, entry }
        })
        .collect()
}

fn apply(ledger: &mut Ledger, entry: Entry, index: usize) -> Result<(), LedgerError> {
    match entry {
        Entry::Mark(price) => ledger.apply_mark(Px::from_e8(price)),
        Entry::Fill {
            side,
            price,
            size,
            fee,
        } => ledger.apply_fill(
            SYNTH,
            &Fill {
                tid: TradeId(index as u64),
                oid: OrderId(1),
                side,
                px: Px::from_e8(price),
                qty: Qty::from_e8(size),
                fee: Usd::from_e8(fee),
                liquidity: Liquidity::Maker,
            },
        ),
    }
}

fn kind(error: LedgerError) -> Fault {
    match error {
        LedgerError::Overflow { .. } => Fault::Overflow,
        LedgerError::InexactProduct { .. } => Fault::Inexact,
        LedgerError::MissingMark { .. } => Fault::MissingMark,
        LedgerError::WrongInstrument { .. } => panic!("ledger rejected its own instrument"),
    }
}

fn check(_: u64, steps: &[Step], counts: &mut Counts) {
    let mut ledger = Ledger::new(SYNTH);
    let mut repeated = Ledger::new(SYNTH);
    let mut model = Account::default();
    let (mut peak, mut low, mut first_low) = (0, 0, None);
    for (index, &step) in steps.iter().enumerate() {
        match step.entry {
            Entry::Mark(_) => counts.hit("mark"),
            Entry::Fill { side, fee, .. } => {
                counts.hit(if side == Side::Buy { "buy" } else { "sell" });
                counts.hit(match fee.cmp(&0) {
                    std::cmp::Ordering::Greater => "cost",
                    std::cmp::Ordering::Equal => "zero fee",
                    std::cmp::Ordering::Less => "rebate",
                });
            }
        }
        if index > 0 {
            match step.time.cmp(&steps[index - 1].time) {
                std::cmp::Ordering::Less => counts.hit("older time"),
                std::cmp::Ordering::Equal => counts.hit("equal time"),
                std::cmp::Ordering::Greater => {}
            }
        }
        let before = ledger;
        let result = apply(&mut ledger, step.entry, index);
        let replayed = apply(&mut repeated, step.entry, index);
        // RFC 0008 D8: repeat every input, including rejected updates.
        assert_eq!(
            (result, ledger, ledger.profit()),
            (replayed, repeated, repeated.profit()),
            "ledger repeat"
        );
        // Ledger::apply_fill and Ledger::apply_mark promise atomic updates.
        if result.is_err() {
            assert_eq!(ledger, before, "failed update changed the ledger");
        }
        // docs/usage.md, "Run a recording backtest": exact products and range.
        let expected = model.after(step);
        assert_eq!(
            result.map_err(kind),
            expected.map(|_| ()),
            "ledger update kind"
        );
        match expected {
            Ok(next) => {
                model = next;
                counts.hit("applied");
            }
            Err(Fault::Inexact) => counts.hit("inexact"),
            Err(Fault::Overflow) => counts.hit("overflow"),
            Err(Fault::MissingMark) => unreachable!("opening a position can precede its mark"),
        }
        // RFC 0008 D6: compare the complete account after every call.
        assert_eq!(
            (
                ledger.instrument(),
                ledger.position().as_e8(),
                ledger.cash().as_e8(),
                ledger.fees().as_e8(),
                ledger.notional().as_e8(),
                ledger.mark().map(Px::as_e8)
            ),
            (
                SYNTH,
                model.position,
                model.cash,
                model.fees,
                model.notional,
                model.mark.map(|(price, _)| price)
            ),
            "ledger balances"
        );
        let profit = ledger
            .profit()
            .map(|profit| (profit.gross.as_e8(), profit.net.as_e8()))
            .map_err(kind);
        assert_eq!(profit, model.profit(), "marked profit");
        // docs/session-file.md, "end": sample public balances for the path
        // extrema. The driver owns their timestamps, not the raw ledger.
        peak = peak.max(ledger.position().as_e8().unsigned_abs());
        if let Ok((_, net)) = profit {
            if net < low {
                low = net;
                first_low = Some(step.time);
            }
        } else {
            counts.hit("unmarked position");
        }
        assert_eq!(
            (peak, low, first_low),
            (model.max_abs_position, model.min_net, model.min_time),
            "ledger path extrema"
        );
    }
}

#[test]
fn generated_accounts() {
    exercise(200, |seed| (seed, generate(seed, 128)), check, KINDS);
}

#[test]
#[ignore = "larger generated corpus"]
fn extended_accounts() {
    exercise(1_000, |seed| (seed, generate(seed, 512)), check, KINDS);
}
