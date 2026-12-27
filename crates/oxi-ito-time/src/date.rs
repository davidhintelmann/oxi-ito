// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. Calendar conversion follows the days-from-civil
// method described by Howard Hinnant, "chrono-Compatible Low-Level Date
// Algorithms". The supported range matches QuantLib's.

use std::fmt;
use std::str::FromStr;

use crate::{Tenor, TimeUnit};

/// Why a date, tenor or schedule could not be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DateError {
    /// The year, month and day do not name a real date.
    #[error("{year:04}-{month:02}-{day:02} is not a valid date")]
    Invalid {
        /// Year given.
        year: i32,
        /// Month given.
        month: u32,
        /// Day given.
        day: u32,
    },
    /// The date falls outside 1901-01-01 to 2199-12-31.
    #[error("date is outside the supported range 1901-01-01 to 2199-12-31")]
    OutOfRange,
    /// Text could not be read as a date, tenor, calendar or convention.
    #[error("cannot read {0:?} as {1}")]
    Parse(String, &'static str),
    /// Schedule inputs contradict each other.
    #[error("invalid schedule: {0}")]
    Schedule(String),
    /// The reference period of a day count does not fit the dates.
    #[error("invalid reference period: {0}")]
    ReferencePeriod(String),
}

/// A calendar date between 1901-01-01 and 2199-12-31.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date(i32); // days since 1970-01-01

const MIN: i32 = days_from_civil(1901, 1, 1);
const MAX: i32 = days_from_civil(2199, 12, 31);

/// First and last supported dates, and how many there are.
pub(crate) const FIRST: Date = Date(MIN);
pub(crate) const LAST: Date = Date(MAX);
pub(crate) const DAYS: usize = (MAX - MIN) as usize + 1;

pub(crate) const fn days_from_civil(year: i32, month: u32, day: u32) -> i32 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let shifted = (month as i32 + 9) % 12; // March is 0
    let doy = (153 * shifted + 2) / 5 + day as i32 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(crate) const fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

const fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl Date {
    /// Builds a date from its year, month (1 to 12) and day.
    pub fn new(year: i32, month: u32, day: u32) -> Result<Self, DateError> {
        if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
            return Err(DateError::Invalid { year, month, day });
        }
        if !(1901..=2199).contains(&year) {
            return Err(DateError::OutOfRange);
        }
        Ok(Self(days_from_civil(year, month, day)))
    }

    /// Builds a date from a count of days since 1970-01-01, as NumPy uses.
    pub fn from_unix_days(days: i64) -> Result<Self, DateError> {
        match i32::try_from(days) {
            Ok(d) if (MIN..=MAX).contains(&d) => Ok(Self(d)),
            _ => Err(DateError::OutOfRange),
        }
    }

    /// Days since 1970-01-01.
    #[inline]
    pub fn unix_days(self) -> i32 {
        self.0
    }

    /// Position among the supported dates.
    pub(crate) fn days_from_first(self) -> usize {
        (self.0 - MIN) as usize
    }

    /// Year, month and day.
    pub fn ymd(self) -> (i32, u32, u32) {
        let z = self.0 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = yoe + era * 400 + i32::from(month <= 2);
        (year, month, day)
    }

    /// Day of the week, with Monday as 0 and Sunday as 6.
    #[inline]
    pub fn weekday(self) -> u32 {
        (self.0 + 3).rem_euclid(7) as u32
    }

    /// Moves by a number of calendar days.
    pub fn add_days(self, days: i32) -> Result<Self, DateError> {
        Self::from_unix_days(i64::from(self.0) + i64::from(days))
    }

    /// Moves by a tenor. Month and year steps keep the day of the month, or use
    /// the last day when the target month is shorter.
    pub fn add_tenor(self, tenor: Tenor) -> Result<Self, DateError> {
        let days = |n: i32| self.add_days(n);
        let months = |n: i32| {
            let (y, m, d) = self.ymd();
            let index = i64::from(y) * 12 + i64::from(m) - 1 + i64::from(n);
            let year = i32::try_from(index.div_euclid(12)).map_err(|_| DateError::OutOfRange)?;
            let month = index.rem_euclid(12) as u32 + 1;
            Self::new(year, month, d.min(days_in_month(year, month)))
        };
        let n = tenor.count();
        match tenor.unit() {
            TimeUnit::Days => days(n),
            TimeUnit::Weeks => days(n.checked_mul(7).ok_or(DateError::OutOfRange)?),
            TimeUnit::Months => months(n),
            TimeUnit::Years => months(n.checked_mul(12).ok_or(DateError::OutOfRange)?),
        }
    }

    /// Last calendar day of this date's month.
    pub fn end_of_month(self) -> Self {
        let (y, m, d) = self.ymd();
        Self(self.0 + (days_in_month(y, m) - d) as i32)
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (y, m, d) = self.ymd();
        write!(f, "{y:04}-{m:02}-{d:02}")
    }
}

impl fmt::Debug for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for Date {
    type Err = DateError;

    /// Reads an ISO date such as `2009-02-05`.
    fn from_str(text: &str) -> Result<Self, DateError> {
        let bad = || DateError::Parse(text.to_owned(), "a YYYY-MM-DD date");
        let bytes = text.as_bytes();
        let shaped = bytes.len() == 10
            && bytes.iter().enumerate().all(|(i, b)| match i {
                4 | 7 => *b == b'-',
                _ => b.is_ascii_digit(),
            });
        if !shaped {
            return Err(bad());
        }
        let part = |r: std::ops::Range<usize>| text[r].parse::<u32>().map_err(|_| bad());
        Self::new(part(0..4)? as i32, part(5..7)?, part(8..10)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn every_supported_day_round_trips() {
        let mut previous = None;
        for n in MIN..=MAX {
            let date = Date(n);
            let (y, m, d) = date.ymd();
            assert_eq!(Date::new(y, m, d), Ok(date));
            if let Some((py, pm, pd)) = previous {
                assert!((y, m, d) > (py, pm, pd));
            }
            previous = Some((y, m, d));
        }
        assert_eq!(Date::new(1970, 1, 1).unwrap().unix_days(), 0);
        assert_eq!(Date::new(1970, 1, 1).unwrap().weekday(), 3); // Thursday
    }

    #[test]
    fn rejects_bad_dates() {
        assert!(Date::new(2023, 2, 29).is_err());
        assert!(Date::new(2024, 13, 1).is_err());
        assert_eq!(Date::new(1900, 1, 1), Err(DateError::OutOfRange));
        for text in ["", "2024-1-1", "2024-02-30", "２０24-01-01", "+024-01-01"] {
            assert!(text.parse::<Date>().is_err(), "{text}");
        }
    }

    #[test]
    fn month_steps_clamp_to_month_end() {
        let jan31 = Date::new(2024, 1, 31).unwrap();
        let month = "1M".parse().unwrap();
        assert_eq!(jan31.add_tenor(month).unwrap().to_string(), "2024-02-29");
    }

    proptest! {
        #[test]
        fn parsing_never_panics(text in ".{0,14}") {
            let _ = text.parse::<Date>();
            let _ = text.parse::<Tenor>();
        }

        #[test]
        fn text_round_trips(n in MIN..=MAX) {
            prop_assert_eq!(Date(n).to_string().parse::<Date>(), Ok(Date(n)));
        }
    }
}
