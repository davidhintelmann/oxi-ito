// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use crate::swap::check_days;
use crate::{Error, Result};

/// How daily rates combine into the rate of a period.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Averaging {
    /// Interest is earned on interest every business day.
    #[default]
    Compounded,
    /// The average of the daily rates, weighted by days.
    Simple,
}

/// How the overnight rates of a period are observed and averaged.
///
/// The default compounds each day's own rate, as standard swaps do.
///
/// - **Lookback** uses the rate from some business days earlier.
/// - **Observation shift** also takes the day weights from those earlier dates,
///   so the whole observation period moves. It has no effect without a lookback.
/// - **Lockout** repeats one rate for the last business days of each period.
///
/// ```
/// use oxi_ito::OvernightAccrual;
///
/// // Compounded, five-day lookback with observation shift
/// let accrual = OvernightAccrual::compounded().with_lookback(5)?.with_observation_shift();
/// assert_eq!(accrual.lookback(), 5);
/// # Ok::<(), oxi_ito::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct OvernightAccrual {
    averaging: Averaging,
    lookback: i32,
    lockout: i32,
    observation_shift: bool,
}

impl OvernightAccrual {
    /// Daily compounding.
    pub fn compounded() -> Self {
        Self::default()
    }

    /// Simple averaging.
    pub fn simple() -> Self {
        Self {
            averaging: Averaging::Simple,
            ..Self::default()
        }
    }

    /// Uses rates from this many business days earlier.
    pub fn with_lookback(mut self, days: i32) -> Result<Self> {
        self.lookback = check_days("lookback", days)?;
        Ok(self)
    }

    /// Repeats a rate for this many business days at the end of each period.
    /// Every period must be longer than the lockout.
    pub fn with_lockout(mut self, days: i32) -> Result<Self> {
        self.lockout = check_days("lockout", days)?;
        Ok(self)
    }

    /// Weights rates by the days they were observed on.
    pub fn with_observation_shift(mut self) -> Self {
        self.observation_shift = true;
        self
    }

    /// How daily rates combine.
    pub fn averaging(self) -> Averaging {
        self.averaging
    }

    /// Lookback in business days.
    pub fn lookback(self) -> i32 {
        self.lookback
    }

    /// Lockout in business days.
    pub fn lockout(self) -> i32 {
        self.lockout
    }

    /// Whether day weights move with the lookback.
    pub fn observation_shift(self) -> bool {
        self.observation_shift
    }

    /// Whether every rate is compounded over its own overnight period.
    pub(crate) fn is_plain(self) -> bool {
        self.averaging == Averaging::Compounded && self.lookback == 0 && self.lockout == 0
    }

    pub(crate) fn check_period(self, days: usize) -> Result<()> {
        if (self.lockout as usize) < days {
            return Ok(());
        }
        Err(Error::invalid(format!(
            "a lockout of {} business days needs longer periods; one has {days}",
            self.lockout
        )))
    }
}
