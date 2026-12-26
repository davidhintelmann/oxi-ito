// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation of the ISDA day-count definitions.

use crate::Date;

/// How the time between two dates is turned into years.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DayCount {
    /// Actual days divided by 360.
    Actual360,
    /// Actual days divided by 365, ignoring leap years.
    Actual365Fixed,
}

impl DayCount {
    /// Years from `start` to `end`; negative if `end` comes first.
    pub fn year_fraction(self, start: Date, end: Date) -> f64 {
        let days = f64::from(end.unix_days() - start.unix_days());
        match self {
            Self::Actual360 => days / 360.0,
            Self::Actual365Fixed => days / 365.0,
        }
    }
}
