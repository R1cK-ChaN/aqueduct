use hl_types::Side;

pub const UNIT: i64 = 100_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Fill {
        side: Side,
        price: i64,
        size: i64,
        fee: i64,
    },
    Mark(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub time: i64,
    pub entry: Entry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Inexact,
    Overflow,
    MissingMark,
}

fn bounded(value: i128) -> Result<i64, Fault> {
    i64::try_from(value).map_err(|_| Fault::Overflow)
}

// docs/usage.md, "Run a recording backtest" requires exact money products.
fn value(price: i64, size: i64) -> Result<i64, Fault> {
    let numerator = i128::from(price) * i128::from(size);
    let denominator = i128::from(UNIT);
    if numerator % denominator != 0 {
        return Err(Fault::Inexact);
    }
    bounded(numerator / denominator)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Account {
    bought: i128,
    sold: i128,
    spent: i128,
    received: i128,
    pub position: i64,
    pub cash: i64,
    pub fees: i64,
    pub notional: i64,
    pub mark: Option<(i64, i64)>,
    pub max_abs_position: u64,
    pub min_net: i64,
    pub min_time: Option<i64>,
}

impl Account {
    // RFC 0008 D6 and docs/session-file.md, "end", define all account fields.
    pub fn after(mut self, step: Step) -> Result<Self, Fault> {
        match step.entry {
            Entry::Mark(price) => self.mark = Some((price, step.time)),
            Entry::Fill {
                side,
                price,
                size,
                fee,
            } => {
                let amount = i128::from(value(price, size)?);
                match side {
                    Side::Buy => {
                        self.bought += i128::from(size);
                        self.spent += amount;
                    }
                    Side::Sell => {
                        self.sold += i128::from(size);
                        self.received += amount;
                    }
                }
                self.position = bounded(self.bought - self.sold)?;
                self.cash = bounded(self.received - self.spent)?;
                self.notional = bounded(self.spent + self.received)?;
                self.fees = bounded(i128::from(self.fees) + i128::from(fee))?;
            }
        }
        self.max_abs_position = self.max_abs_position.max(self.position.unsigned_abs());
        match self.profit() {
            Ok((_, net)) if net < self.min_net => {
                self.min_net = net;
                self.min_time = Some(step.time);
            }
            Ok(_) | Err(Fault::MissingMark) => {}
            Err(error) => return Err(error),
        }
        Ok(self)
    }

    // docs/usage.md, "Run a recording backtest" defines gross and net and
    // permits an unmarked profit only while the account is flat.
    pub fn profit(&self) -> Result<(i64, i64), Fault> {
        let inventory = match (self.mark, self.position) {
            (None, 0) => 0,
            (None, _) => return Err(Fault::MissingMark),
            (Some((price, _)), size) => value(price, size)?,
        };
        let gross = bounded(i128::from(self.cash) + i128::from(inventory))?;
        let net = bounded(i128::from(gross) - i128::from(self.fees))?;
        Ok((gross, net))
    }
}
