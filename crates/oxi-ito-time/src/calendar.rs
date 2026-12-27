// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/time/calendar.cpp,
// ql/time/calendars/jointcalendar.cpp
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2003, 2004, 2005, 2006, 2007 StatPro Italia srl
// Copyright (C) 2004 Jeff Yu
// Copyright (C) 2014 Paolo Mazzocchi
// Copyright (C) 2020 Leonardo Arcari
// Copyright (C) 2020 Kline s.r.l.
// Copyright (C) 2020 Piotr Siejda
// The holiday rules are in holidays.rs.

use std::fmt;
use std::str::FromStr;
use std::sync::OnceLock;

use crate::date;
use crate::holidays::{self, Day};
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

/// Names of the conventions, as read from text.
const CONVENTIONS: [(&str, Convention); 5] = [
    ("unadjusted", Convention::Unadjusted),
    ("following", Convention::Following),
    ("modified_following", Convention::ModifiedFollowing),
    ("preceding", Convention::Preceding),
    ("modified_preceding", Convention::ModifiedPreceding),
];

impl FromStr for Convention {
    type Err = DateError;

    /// Reads a name such as `modified_following`.
    fn from_str(text: &str) -> Result<Self, DateError> {
        let found = CONVENTIONS
            .iter()
            .find(|(name, _)| text.eq_ignore_ascii_case(name));
        found.map(|c| c.1).ok_or_else(|| {
            DateError::Parse(
                text.to_owned(),
                "a convention: unadjusted, following, modified_following, preceding or \
                 modified_preceding",
            )
        })
    }
}

/// A business-day calendar.
///
/// Reads from and prints as a short name, such as `TARGET`. Joint calendars
/// join names with a plus sign:
///
/// ```
/// use oxi_ito_time::{Calendar, Date};
///
/// let both: Calendar = "US+UK".parse()?;
/// assert_eq!(both, Calendar::joint(&[Calendar::UsSettlement, Calendar::Uk]));
/// assert!(!both.is_business_day(Date::new(2024, 7, 4)?)); // Independence Day
/// # Ok::<(), oxi_ito_time::DateError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Calendar {
    /// `NONE`: every day is a business day, weekends included.
    None,
    /// `TARGET`: euro settlement (now T2).
    Target,
    /// `US`: days off for US federal employees. A Saturday holiday closes the
    /// Friday before; for dollar payments, use `US-FED`.
    UsSettlement,
    /// `US-FED`: Federal Reserve Banks, which settle payments in US dollars. They
    /// stay open on the Friday before a Saturday holiday.
    UsFederalReserve,
    /// `US-GOVT`: US government bonds.
    UsGovernmentBond,
    /// `US-SOFR`: days on which SOFR is published.
    UsSofr,
    /// `NYSE`: New York Stock Exchange.
    Nyse,
    /// `CA`: banks in Toronto, and days on which CORRA is published.
    CanadaSettlement,
    /// `TSX`: Toronto Stock Exchange.
    Toronto,
    /// `UK`: settlement, stock exchange and metals exchange, which agree.
    Uk,
    /// `DE`: national bank business days in Germany.
    GermanySettlement,
    /// `FRANKFURT`: Frankfurt Stock Exchange.
    Frankfurt,
    /// `XETRA`: Xetra.
    Xetra,
    /// `EUREX`: Eurex.
    Eurex,
    /// `EUWAX`: Stuttgart Stock Exchange.
    Euwax,
    /// `FR`: public holidays in France.
    FranceSettlement,
    /// `PARIS`: Euronext Paris.
    Paris,
    /// `JP`: national and bank holidays in Japan.
    Japan,
    /// `CH`: settlement of Swiss francs, and days on which SARON is published.
    Switzerland,
    /// Open only when every member is open. Built by [`Calendar::joint`].
    Joint(CalendarSet),
}

/// The members of a [`Calendar::Joint`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CalendarSet(u32); // bit i is SINGLE[i]

/// Whether a weekday is a holiday.
type Rule = fn(Day) -> bool;

/// Every calendar with its own holidays, in the order of [`Calendar::index`].
const SINGLE: [(&str, Calendar, Rule); 18] = [
    ("TARGET", Calendar::Target, holidays::target),
    ("US", Calendar::UsSettlement, holidays::us_settlement),
    (
        "US-FED",
        Calendar::UsFederalReserve,
        holidays::us_federal_reserve,
    ),
    (
        "US-GOVT",
        Calendar::UsGovernmentBond,
        holidays::us_government_bond,
    ),
    ("US-SOFR", Calendar::UsSofr, holidays::us_sofr),
    ("NYSE", Calendar::Nyse, holidays::nyse),
    ("CA", Calendar::CanadaSettlement, holidays::canada),
    ("TSX", Calendar::Toronto, holidays::toronto),
    ("UK", Calendar::Uk, holidays::uk),
    ("DE", Calendar::GermanySettlement, holidays::germany),
    ("FRANKFURT", Calendar::Frankfurt, holidays::frankfurt),
    ("XETRA", Calendar::Xetra, holidays::frankfurt),
    ("EUREX", Calendar::Eurex, holidays::eurex),
    ("EUWAX", Calendar::Euwax, holidays::euwax),
    ("FR", Calendar::FranceSettlement, holidays::france),
    ("PARIS", Calendar::Paris, holidays::paris),
    ("JP", Calendar::Japan, holidays::japan),
    ("CH", Calendar::Switzerland, holidays::switzerland),
];

/// Business days of each calendar, one bit per supported date. Built on first
/// use, which takes about 2 ms; a check is then one lookup.
static OPEN: [OnceLock<Vec<u64>>; SINGLE.len()] = [const { OnceLock::new() }; SINGLE.len()];

fn is_open(index: usize, date: Date) -> bool {
    let days = OPEN[index].get_or_init(|| {
        let mut bits = vec![0; date::DAYS.div_ceil(64)];
        for date in days(date::FIRST, date::LAST) {
            let i = date.days_from_first();
            let open = date.weekday() < 5 && !SINGLE[index].2(Day::new(date));
            bits[i / 64] |= u64::from(open) << (i % 64);
        }
        bits
    });
    let i = date.days_from_first();
    days[i / 64] >> (i % 64) & 1 == 1
}

impl CalendarSet {
    fn members(self) -> impl Iterator<Item = usize> {
        (0..SINGLE.len()).filter(move |i| self.0 & (1 << i) != 0)
    }
}

impl fmt::Display for Calendar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut separator = "";
        for i in self.set().members() {
            write!(f, "{separator}{}", SINGLE[i].0)?;
            separator = "+";
        }
        if separator.is_empty() {
            f.write_str("NONE")?;
        }
        Ok(())
    }
}

impl FromStr for Calendar {
    type Err = DateError;

    /// Reads a name, or several joined by `+`, in either case.
    fn from_str(text: &str) -> Result<Self, DateError> {
        let one = |name: &str| {
            if name.eq_ignore_ascii_case("NONE") {
                return Ok(Self::None);
            }
            let found = SINGLE.iter().find(|e| name.eq_ignore_ascii_case(e.0));
            found.map(|e| e.1).ok_or_else(|| {
                DateError::Parse(text.to_owned(), "a calendar such as TARGET or US+UK")
            })
        };
        let members = text.split('+').map(one).collect::<Result<Vec<_>, _>>()?;
        Ok(Self::joint(&members))
    }
}

impl Calendar {
    /// A calendar that is open only when all of the given ones are.
    ///
    /// Order and repetition do not matter, and one member gives that member.
    pub fn joint(members: &[Calendar]) -> Self {
        let set = CalendarSet(members.iter().fold(0, |bits, c| bits | c.set().0));
        match set.0.count_ones() {
            0 => Self::None,
            1 => set.members().next().map_or(Self::None, |i| SINGLE[i].1),
            _ => Self::Joint(set),
        }
    }

    fn set(self) -> CalendarSet {
        match self {
            Self::Joint(set) => set,
            _ => CalendarSet(self.index().map_or(0, |i| 1 << i)),
        }
    }

    /// Position in [`SINGLE`].
    fn index(self) -> Option<usize> {
        Some(match self {
            Self::None | Self::Joint(_) => return None,
            Self::Target => 0,
            Self::UsSettlement => 1,
            Self::UsFederalReserve => 2,
            Self::UsGovernmentBond => 3,
            Self::UsSofr => 4,
            Self::Nyse => 5,
            Self::CanadaSettlement => 6,
            Self::Toronto => 7,
            Self::Uk => 8,
            Self::GermanySettlement => 9,
            Self::Frankfurt => 10,
            Self::Xetra => 11,
            Self::Eurex => 12,
            Self::Euwax => 13,
            Self::FranceSettlement => 14,
            Self::Paris => 15,
            Self::Japan => 16,
            Self::Switzerland => 17,
        })
    }

    /// Whether markets on this calendar are open.
    pub fn is_business_day(self, date: Date) -> bool {
        match self {
            Self::Joint(set) => set.members().all(|i| is_open(i, date)),
            _ => self.index().is_none_or(|i| is_open(i, date)),
        }
    }

    /// Business days from `start` to `end`, both included.
    pub fn business_days(self, start: Date, end: Date) -> impl Iterator<Item = Date> {
        days(start, end).filter(move |&d| self.is_business_day(d))
    }

    /// Weekdays from `start` to `end`, both included, that are not business days.
    pub fn holidays(self, start: Date, end: Date) -> impl Iterator<Item = Date> {
        days(start, end).filter(move |&d| d.weekday() < 5 && !self.is_business_day(d))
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

fn days(start: Date, end: Date) -> impl Iterator<Item = Date> {
    (start.unix_days()..=end.unix_days()).filter_map(|n| Date::from_unix_days(n.into()).ok())
}
