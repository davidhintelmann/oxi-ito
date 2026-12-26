// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use std::fmt;
use std::str::FromStr;

use crate::DateError;

/// Unit of a [`Tenor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimeUnit {
    /// Days: business days in [`Calendar::advance`](crate::Calendar::advance),
    /// calendar days in [`Date::add_tenor`](crate::Date::add_tenor).
    Days,
    /// Seven calendar days.
    Weeks,
    /// Calendar months.
    Months,
    /// Twelve calendar months.
    Years,
}

/// A length of time such as `10Y`, `18M`, `2W` or `1D`.
///
/// `12M` and `1Y` move dates identically but are different values, because
/// markets quote them under different names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Tenor {
    count: i32,
    unit: TimeUnit,
}

impl Tenor {
    /// Builds a tenor. Negative counts move backwards.
    pub fn new(count: i32, unit: TimeUnit) -> Self {
        Self { count, unit }
    }

    /// Number of units.
    pub fn count(self) -> i32 {
        self.count
    }

    /// The unit.
    pub fn unit(self) -> TimeUnit {
        self.unit
    }

    /// This tenor repeated `n` times.
    pub fn times(self, n: i32) -> Result<Self, DateError> {
        let count = self.count.checked_mul(n).ok_or(DateError::OutOfRange)?;
        Ok(Self { count, ..self })
    }
}

impl fmt::Display for Tenor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let unit = match self.unit {
            TimeUnit::Days => 'D',
            TimeUnit::Weeks => 'W',
            TimeUnit::Months => 'M',
            TimeUnit::Years => 'Y',
        };
        write!(f, "{}{unit}", self.count)
    }
}

impl FromStr for Tenor {
    type Err = DateError;

    /// Reads a count and a unit letter, in either case: `10Y` or `10y`.
    fn from_str(text: &str) -> Result<Self, DateError> {
        let bad = || DateError::Parse(text.to_owned(), "a tenor such as 10Y, 6M, 2W or 1D");
        let unit = match text.chars().last() {
            Some('D' | 'd') => TimeUnit::Days,
            Some('W' | 'w') => TimeUnit::Weeks,
            Some('M' | 'm') => TimeUnit::Months,
            Some('Y' | 'y') => TimeUnit::Years,
            _ => return Err(bad()),
        };
        let count = text[..text.len() - 1].parse().map_err(|_| bad())?;
        Ok(Self { count, unit })
    }
}
