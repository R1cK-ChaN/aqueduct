//! Shared core-v1 budget for order-report and timer deliveries.

use hl_types::Timestamp;

use crate::runtime::RuntimeError;

const CAPACITY: i128 = 100_000;
const CREDITS_PER_SECOND: i128 = 10_000;
const NANOS_PER_CREDIT: i128 = 1_000_000_000 / CREDITS_PER_SECOND;

pub(super) struct CallbackAllowance {
    // Logical time when every spent credit will have refilled. Widening the
    // timestamp lets this instant extend beyond i64::MAX at the end of a run.
    full_at_ns: i128,
}

impl CallbackAllowance {
    pub(super) fn full() -> Self {
        Self {
            full_at_ns: i128::from(i64::MIN),
        }
    }

    pub(super) fn charge(&mut self, now: Timestamp) -> Result<(), RuntimeError> {
        let now = i128::from(now.as_nanos());
        // Once full, extra idle time earns nothing. Otherwise each charge
        // extends the existing refill schedule, preserving fractional credit.
        let full_after_charge = self.full_at_ns.max(now) + NANOS_PER_CREDIT;
        if full_after_charge - now > CAPACITY * NANOS_PER_CREDIT {
            return Err(RuntimeError::Strategy(format!(
                "order-report and timer callback allowance exhausted (capacity {CAPACITY}, refill {CREDITS_PER_SECOND} per logical second)"
            )));
        }
        self.full_at_ns = full_after_charge;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spend_full_allowance(allowance: &mut CallbackAllowance, now: Timestamp) {
        for _ in 0..100_000 {
            allowance.charge(now).expect("credit within capacity");
        }
        assert!(allowance.charge(now).is_err(), "no credit beyond capacity");
    }

    #[test]
    fn starts_full_and_quiet_period_refills_exactly_to_capacity() {
        let mut allowance = CallbackAllowance::full();
        spend_full_allowance(&mut allowance, Timestamp::from_nanos(i64::MIN));
        spend_full_allowance(&mut allowance, Timestamp::from_nanos(i64::MAX));
    }

    #[test]
    fn retains_sub_credit_elapsed_time_across_successive_charges() {
        let mut allowance = CallbackAllowance::full();
        for _ in 0..99_999 {
            allowance.charge(Timestamp::EPOCH).expect("initial credit");
        }
        allowance
            .charge(Timestamp::from_nanos(50_000))
            .expect("last initial credit");
        assert!(allowance.charge(Timestamp::from_nanos(99_999)).is_err());
        let boundary = Timestamp::from_nanos(100_000);
        allowance.charge(boundary).expect("one replenished credit");
        assert!(allowance.charge(boundary).is_err());
    }
}
