// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/time/daycounters/{actual360,actual365fixed,
// actualactual,thirty360}
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2004 Ferdinando Ametrano
// Copyright (C) 2013 BGC Partners L.P.
// Copyright (C) 2018 Alexey Indiryakov

use std::fmt;
use std::str::FromStr;

use crate::date::{days_from_civil, is_leap};
use crate::{Date, DateError, Tenor, TimeUnit};

/// How the time between two dates is turned into years.
///
/// Reads from and prints as its market name, such as `ACT/360`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DayCount {
    /// `ACT/360`: actual days divided by 360.
    Actual360,
    /// `ACT/365F`: actual days divided by 365, ignoring leap years.
    Actual365Fixed,
    /// `ACT/ACT ISDA`: days in leap years divided by 366, the others by 365.
    ActualActualIsda,
    /// `ACT/ACT ISMA`, also called ICMA: actual days as a share of a coupon
    /// period, so that every full period counts the same. Use
    /// [`year_fraction_in`](Self::year_fraction_in) to give that period.
    ActualActualIsma,
    /// `30/360`, the bond basis: months have 30 days, and a period may end on
    /// the 31st unless it starts on the 30th or 31st.
    Thirty360,
    /// `30/360 US`: like `30/360`, and the end of February counts as the 30th.
    Thirty360Us,
    /// `30E/360`, the Eurobond basis: the 31st always counts as the 30th.
    Thirty360European,
}

const NAMES: [(&str, DayCount); 7] = [
    ("ACT/360", DayCount::Actual360),
    ("ACT/365F", DayCount::Actual365Fixed),
    ("ACT/ACT ISDA", DayCount::ActualActualIsda),
    ("ACT/ACT ISMA", DayCount::ActualActualIsma),
    ("30/360", DayCount::Thirty360),
    ("30/360 US", DayCount::Thirty360Us),
    ("30E/360", DayCount::Thirty360European),
];

impl fmt::Display for DayCount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = NAMES.iter().find(|e| e.1 == *self);
        f.write_str(name.map_or("", |e| e.0))
    }
}

impl FromStr for DayCount {
    type Err = DateError;

    fn from_str(text: &str) -> Result<Self, DateError> {
        let found = NAMES.iter().find(|e| text.eq_ignore_ascii_case(e.0));
        found.map(|e| e.1).ok_or_else(|| {
            DateError::Parse(
                text.to_owned(),
                "a day count: ACT/360, ACT/365F, ACT/ACT ISDA, ACT/ACT ISMA, 30/360, \
                 30/360 US or 30E/360",
            )
        })
    }
}

impl DayCount {
    /// Years from `start` to `end`; negative if `end` comes first.
    ///
    /// For [`ActualActualIsma`](Self::ActualActualIsma) the two dates are taken
    /// to be one coupon period of a whole number of months, or part of a year
    /// if they are less than half a month apart.
    #[inline]
    pub fn year_fraction(self, start: Date, end: Date) -> f64 {
        let days = f64::from(end.unix_days() - start.unix_days());
        match self {
            Self::Actual360 => days / 360.0,
            Self::Actual365Fixed => days / 365.0,
            _ => self.calendar_fraction(start, end),
        }
    }

    /// Day counts that depend on more than the number of days.
    fn calendar_fraction(self, start: Date, end: Date) -> f64 {
        let days = f64::from(end.unix_days() - start.unix_days());
        match self {
            Self::Thirty360 | Self::Thirty360Us | Self::Thirty360European => {
                f64::from(self.thirty_360_days(start, end)) / 360.0
            }
            _ if days < 0.0 => -self.calendar_fraction(end, start),
            Self::ActualActualIsda => isda(start, end),
            _ => match months_in(start, end) {
                0 => {
                    let (y, m, d) = start.ymd();
                    let leap_day = m == 2 && d == 29;
                    let next = days_from_civil(y + 1, m, if leap_day { 28 } else { d });
                    days / f64::from(next - start.unix_days())
                }
                months => f64::from(months) / 12.0,
            },
        }
    }

    /// Years from `start` to `end`, given the coupon period they belong to.
    ///
    /// Only [`ActualActualIsma`](Self::ActualActualIsma) uses the period. The
    /// dates may start before it or end after it, as in a long first coupon.
    ///
    /// ```
    /// use oxi_ito_time::{Date, DayCount};
    ///
    /// // Half of a six-month coupon period, whatever its length in days.
    /// let (from, to) = (Date::new(2024, 1, 15)?, Date::new(2024, 7, 15)?);
    /// let halfway = Date::new(2024, 4, 15)?;
    /// let years = DayCount::ActualActualIsma.year_fraction_in(from, halfway, (from, to))?;
    /// assert_eq!(years, 0.25);
    /// # Ok::<(), oxi_ito_time::DateError>(())
    /// ```
    pub fn year_fraction_in(
        self,
        start: Date,
        end: Date,
        period: (Date, Date),
    ) -> Result<f64, DateError> {
        match self {
            Self::ActualActualIsma if start == end => Ok(0.0),
            Self::ActualActualIsma if start > end => Ok(-isma(end, start, period)?),
            Self::ActualActualIsma => isma(start, end, period),
            _ => Ok(self.year_fraction(start, end)),
        }
    }

    fn thirty_360_days(self, start: Date, end: Date) -> i32 {
        let (y1, m1, mut d1) = start.ymd();
        let (y2, m2, mut d2) = end.ymd();
        if self == Self::Thirty360Us && m1 == 2 && start == start.end_of_month() {
            if m2 == 2 && end == end.end_of_month() {
                d2 = 30;
            }
            d1 = 30;
        }
        if d2 == 31 && (d1 >= 30 || self == Self::Thirty360European) {
            d2 = 30;
        }
        d1 = d1.min(30);
        360 * (y2 - y1) + 30 * (m2 as i32 - m1 as i32) + (d2 as i32 - d1 as i32)
    }
}

/// Requires `start <= end`.
fn isda(start: Date, end: Date) -> f64 {
    if start == end {
        return 0.0;
    }
    let (y1, y2) = (start.ymd().0, end.ymd().0);
    let length = |y| if is_leap(y) { 366.0 } else { 365.0 };
    let first = days_from_civil(y1 + 1, 1, 1) - start.unix_days();
    let last = end.unix_days() - days_from_civil(y2, 1, 1);
    f64::from(y2 - y1 - 1) + f64::from(first) / length(y1) + f64::from(last) / length(y2)
}

/// Length of a period, to the nearest month.
fn months_in(start: Date, end: Date) -> i32 {
    (12.0 * f64::from(end.unix_days() - start.unix_days()) / 365.0).round() as i32
}

/// Requires `start < end`.
fn isma(start: Date, end: Date, period: (Date, Date)) -> Result<f64, DateError> {
    let (mut from, mut to) = period;
    if to <= from || to <= start {
        return Err(DateError::ReferencePeriod(format!(
            "{from} to {to} for an accrual from {start} to {end}"
        )));
    }
    let days = |a: Date, b: Date| f64::from(b.unix_days() - a.unix_days());
    let mut months = months_in(from, to);
    if months == 0 {
        from = start;
        to = start.add_tenor(Tenor::new(1, TimeUnit::Years))?;
        months = 12;
    }
    let step = |d: Date, n: i32| {
        let tenor = Tenor::new(months, TimeUnit::Months).times(n)?;
        d.add_tenor(tenor)
    };
    let length = f64::from(months) / 12.0;

    if end <= to {
        if start >= from {
            return Ok(length * days(start, end) / days(from, to));
        }
        // A long first coupon: carry on in the period before.
        let before = (step(from, -1)?, from);
        if end <= from {
            return isma(start, end, before);
        }
        return Ok(isma(start, from, before)? + isma(from, end, (from, to))?);
    }
    if start < from {
        return Err(DateError::ReferencePeriod(format!(
            "{from} to {to} lies inside the accrual from {start} to {end}"
        )));
    }
    // Finish this period, then count whole ones after it.
    let mut sum = isma(start, to, (from, to))?;
    for n in 0.. {
        let (next, after) = (step(to, n)?, step(to, n + 1)?);
        if end < after {
            if end > next {
                sum += isma(next, end, (next, after))?;
            }
            break;
        }
        sum += length;
    }
    Ok(sum)
}
