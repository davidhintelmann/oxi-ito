// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/time/calendar.cpp, ql/time/calendars/target.cpp
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2003, 2004, 2005, 2006, 2007 StatPro Italia srl
// Copyright (C) 2004 Jeff Yu
// Copyright (C) 2014 Paolo Mazzocchi
// Copyright (C) 2020 Leonardo Arcari
// Copyright (C) 2020 Kline s.r.l.
// Easter is computed with the anonymous Gregorian algorithm, not a table.

use crate::{Date, DateError, Tenor, TimeUnit};

/// How a date that is not a business day is moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Convention {
    /// Leave the date alone.
    Unadjusted,
    /// Move to the next business day.
    Following,
    /// Next business day, unless that changes the month; then the previous one.
    ModifiedFollowing,
    /// Move to the previous business day.
    Preceding,
    /// Previous business day, unless that changes the month; then the next one.
    ModifiedPreceding,
}

/// A business-day calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Calendar {
    /// Every day is a business day.
    None,
    /// The euro settlement calendar (TARGET, now T2).
    Target,
}

/// Month and day of Easter Sunday.
fn easter_sunday(year: i32) -> (u32, u32) {
    let a = year % 19;
    let (b, c) = (year / 100, year % 100);
    let (d, e) = (b / 4, b % 4);
    let g = (b - (b + 8) / 25 + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let l = (32 + 2 * e + 2 * (c / 4) - h - c % 4) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let n = h + l - 7 * m + 114;
    ((n / 31) as u32, (n % 31 + 1) as u32)
}

impl Calendar {
    /// Whether markets on this calendar are open.
    pub fn is_business_day(self, date: Date) -> bool {
        match self {
            Self::None => true,
            Self::Target => date.weekday() < 5 && !is_target_holiday(date),
        }
    }

    /// Moves a date to a business day.
    pub fn adjust(self, date: Date, convention: Convention) -> Result<Date, DateError> {
        let walk = |step: i32| {
            let mut d = date;
            while !self.is_business_day(d) {
                d = d.add_days(step)?;
            }
            Ok::<_, DateError>(d)
        };
        let same_month = |d: Date| d.ymd().1 == date.ymd().1;
        match convention {
            Convention::Unadjusted => Ok(date),
            Convention::Following => walk(1),
            Convention::Preceding => walk(-1),
            Convention::ModifiedFollowing => {
                let d = walk(1)?;
                if same_month(d) { Ok(d) } else { walk(-1) }
            }
            Convention::ModifiedPreceding => {
                let d = walk(-1)?;
                if same_month(d) { Ok(d) } else { walk(1) }
            }
        }
    }

    /// Moves by whole business days. Zero days rolls a holiday forward.
    pub fn add_business_days(self, date: Date, days: i32) -> Result<Date, DateError> {
        if days == 0 {
            return self.adjust(date, Convention::Following);
        }
        let step = days.signum();
        let mut d = date;
        for _ in 0..days.unsigned_abs() {
            d = d.add_days(step)?;
            while !self.is_business_day(d) {
                d = d.add_days(step)?;
            }
        }
        Ok(d)
    }

    /// Moves by a tenor, then adjusts. Day tenors count business days.
    ///
    /// With `end_of_month`, month and year steps from the last business day of a
    /// month land on the last business day of the target month.
    pub fn advance(
        self,
        date: Date,
        tenor: Tenor,
        convention: Convention,
        end_of_month: bool,
    ) -> Result<Date, DateError> {
        if tenor.count() == 0 {
            return self.adjust(date, convention);
        }
        if tenor.unit() == TimeUnit::Days {
            return self.add_business_days(date, tenor.count());
        }
        let moved = date.add_tenor(tenor)?;
        if end_of_month && tenor.unit() != TimeUnit::Weeks {
            if convention == Convention::Unadjusted {
                if date == date.end_of_month() {
                    return Ok(moved.end_of_month());
                }
            } else if self.is_end_of_month(date)? {
                return self.end_of_month(moved);
            }
        }
        self.adjust(moved, convention)
    }

    /// Whether no later business day falls in the same month.
    pub fn is_end_of_month(self, date: Date) -> Result<bool, DateError> {
        let next = self.adjust(date.add_days(1)?, Convention::Following)?;
        Ok(next.ymd().1 != date.ymd().1)
    }

    /// Last business day of the date's month.
    pub fn end_of_month(self, date: Date) -> Result<Date, DateError> {
        self.adjust(date.end_of_month(), Convention::Preceding)
    }
}

fn is_target_holiday(date: Date) -> bool {
    let (y, m, d) = date.ymd();
    match (m, d) {
        (1, 1) | (12, 25) => return true,
        (5, 1) | (12, 26) if y >= 2000 => return true,
        (12, 31) if matches!(y, 1998 | 1999 | 2001) => return true,
        _ => {}
    }
    if y < 2000 || !(3..=4).contains(&m) {
        return false;
    }
    let (em, ed) = easter_sunday(y);
    let Ok(easter) = Date::new(y, em, ed) else {
        return false;
    };
    // Good Friday and Easter Monday
    matches!(date.unix_days() - easter.unix_days(), -2 | 1)
}
