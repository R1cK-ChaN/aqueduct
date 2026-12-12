//! Settings and per-order state of the L2 queue model, RFC 0007 F0, under
//! the receipt-order timing of RFC 0008 D2. RFC 0007 D13 maps the model
//! onto that timing.

use std::fmt;
use std::time::Duration;

use hl_types::{Qty, Timestamp};

/// Session name of the L2 queue model.
pub const QUEUE_MODEL_NAME: &str = "l2_queue";

/// Additions observed while an order is younger than this may join ahead of
/// it, as ALO priority permits (HL-8 in `docs/venues/hyperliquid.md`).
pub const JUMP_WINDOW: Duration = Duration::from_millis(400);

/// Where to remove an inferred cancellation at our price (RFC 0007 D2 step 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelPlacement {
    /// Remove it from the back. Quantity ahead shrinks only when the new
    /// displayed size forces the visible-size cap.
    Back,
}

impl CancelPlacement {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Back => "back",
        }
    }
}

/// The share of quantity added at a young order's price that joins ahead of
/// it (RFC 0007 D5), from 0 through 1 inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JumpShare(Qty);

impl fmt::Display for JumpShare {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl JumpShare {
    /// Every young addition joins ahead, as in F0.
    pub const ONE: Self = Self(Qty::from_e8(100_000_000));
    /// Every addition joins behind.
    pub const ZERO: Self = Self(Qty::ZERO);

    /// Accepts a decimal from 0 through 1 with at most eight decimal places.
    pub fn parse(text: &str) -> Result<Self, String> {
        let share: Qty = text
            .parse()
            .map_err(|error| format!("jump_share: {error}"))?;
        if share.is_negative() || share > Self::ONE.0 {
            return Err("jump_share must be from 0 through 1".into());
        }
        Ok(Self(share))
    }

    /// The part of `added` that joins ahead, rounded up to the quantity unit so
    /// that rounding never moves the order forward.
    fn ahead_of(self, added: Qty) -> Qty {
        let scale = i128::from(Self::ONE.0.as_e8());
        let product = i128::from(added.as_e8()) * i128::from(self.0.as_e8());
        let ahead = (product + scale - 1).div_euclid(scale);
        Qty::from_e8(i64::try_from(ahead).expect("share of a quantity fits a quantity"))
    }
}

/// Settings of the L2 queue model. F0 uses [`CancelPlacement::Back`] and
/// [`JumpShare::ONE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueSettings {
    /// Placement of inferred cancellations.
    pub cancel_placement: CancelPlacement,
    /// Share of young additions that joins ahead.
    pub jump_share: JumpShare,
}

impl QueueSettings {
    /// The conservative preset of RFC 0007 D1.
    pub const F0: Self = Self {
        cancel_placement: CancelPlacement::Back,
        jump_share: JumpShare::ONE,
    };

    /// The settings in session order, after the timing and fee parameters.
    pub fn parameters(&self) -> Vec<(String, String)> {
        vec![
            (
                "cancel_placement".into(),
                self.cancel_placement.as_str().into(),
            ),
            ("jump_share".into(), self.jump_share.to_string()),
        ]
    }

    /// Rebuilds the settings from exactly the pairs [`Self::parameters`] writes.
    pub fn from_parameters(pairs: &[(String, String)]) -> Result<Self, String> {
        let [(placement_key, placement), (share_key, share)] = pairs else {
            return Err("expected exactly cancel_placement and jump_share".into());
        };
        if placement_key != "cancel_placement" || share_key != "jump_share" {
            return Err("expected cancel_placement, then jump_share".into());
        }
        let cancel_placement = match placement.as_str() {
            "back" => CancelPlacement::Back,
            other => return Err(format!("cancel_placement: unknown placement {other:?}")),
        };
        Ok(Self {
            cancel_placement,
            jump_share: JumpShare::parse(share)?,
        })
    }
}

/// Outcomes of the queue model, summed over the run. All zero under the
/// strict trade-through model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueCounts {
    /// Fills by a print strictly through the order's price (RFC 0007 D3).
    pub through_fills: u64,
    /// Fills by a print at the order's price after the quantity ahead (D2).
    pub at_price_fills: u64,
    /// At-price prints whose block the order's depth observation already
    /// included. They change neither the queue nor a fill.
    pub prints_already_observed: u64,
    /// At-price prints that reached an order without a usable depth estimate:
    /// before its first observation, out of view or with the book out of sync.
    pub prints_without_estimate: u64,
}

/// One order's place in the queue at its price.
#[derive(Debug, Clone, Copy)]
pub(crate) struct QueuePosition {
    /// External quantity ahead. `None` until a depth observation covers the price.
    pub(crate) ahead: Option<Qty>,
    /// Displayed size at the price as of `seen_through`.
    pub(crate) displayed: Qty,
    /// Exchange time of the depth observation `ahead` and `displayed` reflect.
    pub(crate) seen_through: Timestamp,
    /// Historical at-price volume against the order's side after `seen_through`.
    pub(crate) printed: Qty,
    /// A later observation waiting for the trades of its own block.
    pub(crate) pending: Option<(Qty, Timestamp)>,
    /// Out of view or after a gap: the next observation sets a new baseline.
    pub(crate) rebaseline: bool,
    /// Effect time of the placement or of the last reset (RFC 0007 D7).
    pub(crate) age_from: Timestamp,
}

impl QueuePosition {
    /// A position seeded from the displayed size observed at `seen_through`,
    /// or one waiting for its first observation when the size is unknown.
    pub(crate) fn new(displayed: Option<Qty>, seen_through: Timestamp, placed: Timestamp) -> Self {
        Self {
            ahead: displayed,
            displayed: displayed.unwrap_or(Qty::ZERO),
            seen_through,
            printed: Qty::ZERO,
            pending: None,
            rebaseline: displayed.is_none(),
            age_from: placed,
        }
    }

    /// True when a print at the price with exchange time `at` can move this
    /// position. Otherwise the caller counts why it could not.
    pub(crate) fn estimate_for(&self, at: Timestamp) -> Result<Qty, SkippedPrint> {
        match self.ahead {
            Some(_) if self.rebaseline => Err(SkippedPrint::WithoutEstimate),
            None => Err(SkippedPrint::WithoutEstimate),
            Some(_) if at <= self.seen_through => Err(SkippedPrint::AlreadyObserved),
            Some(ahead) => Ok(ahead),
        }
    }

    /// Records a new depth observation at `at`, or `None` when the price is
    /// out of view. A usable observation after a gap or out of view only
    /// caps the quantity ahead. A later one waits for its block's trades.
    pub(crate) fn observe(&mut self, displayed: Option<Qty>, at: Timestamp) {
        let Some(displayed) = displayed else {
            self.pending = None;
            self.rebaseline = true;
            return;
        };
        if self.rebaseline {
            let ahead = self.ahead.map_or(displayed, |ahead| ahead.min(displayed));
            *self = Self {
                ahead: Some(ahead),
                displayed,
                seen_through: at,
                printed: Qty::ZERO,
                pending: None,
                rebaseline: false,
                age_from: self.age_from,
            };
        } else if at > self.seen_through {
            self.pending = Some((displayed, at));
        }
    }

    /// Reconciles a pending observation with the trades printed since the
    /// baseline (RFC 0007 D2 steps 2 and 3, D5).
    pub(crate) fn finalize(&mut self, settings: QueueSettings) {
        let (Some((now_displayed, at)), Some(mut ahead)) = (self.pending.take(), self.ahead) else {
            return;
        };
        let residual = self.displayed - self.printed - now_displayed;
        if residual.is_negative() {
            let added = -residual;
            if at < self.age_from {
                // Quantity that arrived before the order took effect is ahead of it.
                ahead += added;
            } else if at.as_nanos() - self.age_from.as_nanos() < JUMP_WINDOW.as_nanos() as i64 {
                ahead += settings.jump_share.ahead_of(added);
            }
        }
        // With back placement a cancellation moves the order forward only
        // through the visible-size cap.
        self.ahead = Some(ahead.min(now_displayed).max(Qty::ZERO));
        self.displayed = now_displayed;
        self.seen_through = at;
        self.printed = Qty::ZERO;
    }
}

/// Why an at-price print could not move an order's queue position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SkippedPrint {
    AlreadyObserved,
    WithoutEstimate,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn qty(text: &str) -> Qty {
        text.parse().unwrap()
    }

    #[test]
    fn jump_share_accepts_the_unit_interval_and_rounds_ahead_up() {
        assert_eq!(JumpShare::parse("1"), Ok(JumpShare::ONE));
        assert_eq!(JumpShare::parse("0"), Ok(JumpShare::ZERO));
        assert!(JumpShare::parse("1.00000001").is_err());
        assert!(JumpShare::parse("-0.1").is_err());
        assert!(JumpShare::parse("half").is_err());
        let half = JumpShare::parse("0.5").unwrap();
        assert_eq!(half.ahead_of(qty("3")), qty("1.5"));
        // Half of one raw unit rounds up to one unit.
        assert_eq!(half.ahead_of(Qty::from_e8(1)), Qty::from_e8(1));
        assert_eq!(JumpShare::ZERO.ahead_of(qty("3")), Qty::ZERO);
    }

    #[test]
    fn settings_round_trip_through_session_parameters() {
        let settings = QueueSettings {
            cancel_placement: CancelPlacement::Back,
            jump_share: JumpShare::parse("0.25").unwrap(),
        };
        let pairs = settings.parameters();
        assert_eq!(
            pairs,
            [
                ("cancel_placement".to_owned(), "back".to_owned()),
                ("jump_share".to_owned(), "0.25".to_owned()),
            ]
        );
        assert_eq!(QueueSettings::from_parameters(&pairs), Ok(settings));
        assert_eq!(
            QueueSettings::F0.parameters()[1],
            ("jump_share".to_owned(), "1".to_owned())
        );
        for bad in [
            vec![],
            vec![pairs[1].clone(), pairs[0].clone()],
            vec![
                ("cancel_placement".into(), "front".into()),
                pairs[1].clone(),
            ],
            vec![pairs[0].clone(), ("jump_share".into(), "2".into())],
        ] {
            assert!(QueueSettings::from_parameters(&bad).is_err(), "{bad:?}");
        }
    }
}
