// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/indexes/iborindex.cpp, and
// estr.cpp, sofr.cpp, sonia.cpp, tonar.hpp, saron.cpp, corra.cpp and
// euribor.cpp in ql/indexes/ibor. Swap start dates: ql/instruments/makeois.cpp
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2003, 2004, 2005, 2006, 2008, 2009 StatPro Italia srl
// Copyright (C) 2009 Ferdinando Ametrano
// Copyright (C) 2021 Magnus Mencke
// Copyright (C) 2018 Roy Zywina
// Copyright (C) 2011 Ferdinando Ametrano
// Copyright (C) 2022 Jonghee Lee
// Copyright (C) 2025 Paolo D'Elia
// Copyright (C) 2023 Aditya Narayan Das
// Copyright (C) 2007 Ferdinando Ametrano
// Copyright (C) 2007 Chiara Fornarola
// Copyright (C) 2009, 2014, 2015 Ferdinando Ametrano
// Copyright (C) 2015 Paolo Mazzocchi
// Copyright (C) 2017 Joseph Jeisman
// Copyright (C) 2017 Fabrice Lecuyer
// Copyright (C) 2026 Sergio Araujo

use std::fmt;
use std::str::FromStr;

use oxi_ito_time::{Calendar, Convention, Date, DayCount, Tenor, TimeUnit};

use crate::{Currency, Error, Result};

/// A published overnight interest rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum OvernightIndex {
    /// Euro short-term rate, €STR.
    Estr,
    /// Secured overnight financing rate, in US dollars.
    Sofr,
    /// Sterling overnight index average.
    Sonia,
    /// Tokyo overnight average rate, also called TONAR.
    Tona,
    /// Swiss average rate overnight.
    Saron,
    /// Canadian overnight repo rate average.
    Corra,
}

impl OvernightIndex {
    const ALL: [Self; 6] = [
        Self::Estr,
        Self::Sofr,
        Self::Sonia,
        Self::Tona,
        Self::Saron,
        Self::Corra,
    ];

    /// Name used for its curve and fixings in a [`Market`](crate::Market).
    pub fn name(self) -> &'static str {
        match self {
            Self::Estr => "ESTR",
            Self::Sofr => "SOFR",
            Self::Sonia => "SONIA",
            Self::Tona => "TONA",
            Self::Saron => "SARON",
            Self::Corra => "CORRA",
        }
    }

    /// Currency of the loans behind the rate.
    pub fn currency(self) -> Currency {
        match self {
            Self::Estr => Currency::Eur,
            Self::Sofr => Currency::Usd,
            Self::Sonia => Currency::Gbp,
            Self::Tona => Currency::Jpy,
            Self::Saron => Currency::Chf,
            Self::Corra => Currency::Cad,
        }
    }

    /// Calendar on which the rate is published.
    pub fn calendar(self) -> Calendar {
        match self {
            Self::Estr => Calendar::Target,
            Self::Sofr => Calendar::UsSofr,
            Self::Sonia => Calendar::Uk,
            Self::Tona => Calendar::Japan,
            Self::Saron => Calendar::Switzerland,
            Self::Corra => Calendar::CanadaSettlement,
        }
    }

    /// Day count used to accrue the rate.
    pub fn day_count(self) -> DayCount {
        match self {
            Self::Estr | Self::Sofr | Self::Saron => DayCount::Actual360,
            Self::Sonia | Self::Tona | Self::Corra => DayCount::Actual365Fixed,
        }
    }

    /// Business days from trade date to the usual swap start.
    pub fn spot_days(self) -> i32 {
        match self {
            Self::Sonia => 0,
            Self::Corra => 1,
            Self::Estr | Self::Sofr | Self::Tona | Self::Saron => 2,
        }
    }
}

/// A published rate for borrowing over a fixed term.
///
/// EURIBOR is published for these five tenors only. Its 2-week, 2-month and
/// 9-month rates ended in December 2018.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum TermIndex {
    /// One-week EURIBOR.
    Euribor1W,
    /// One-month EURIBOR.
    Euribor1M,
    /// Three-month EURIBOR.
    Euribor3M,
    /// Six-month EURIBOR.
    Euribor6M,
    /// Twelve-month EURIBOR.
    Euribor12M,
}

impl TermIndex {
    const ALL: [Self; 5] = [
        Self::Euribor1W,
        Self::Euribor1M,
        Self::Euribor3M,
        Self::Euribor6M,
        Self::Euribor12M,
    ];

    /// Name used for its curve and fixings in a [`Market`](crate::Market).
    pub fn name(self) -> &'static str {
        match self {
            Self::Euribor1W => "EURIBOR-1W",
            Self::Euribor1M => "EURIBOR-1M",
            Self::Euribor3M => "EURIBOR-3M",
            Self::Euribor6M => "EURIBOR-6M",
            Self::Euribor12M => "EURIBOR-12M",
        }
    }

    /// Length of the loan.
    pub fn tenor(self) -> Tenor {
        match self {
            Self::Euribor1W => Tenor::new(1, TimeUnit::Weeks),
            Self::Euribor1M => Tenor::new(1, TimeUnit::Months),
            Self::Euribor3M => Tenor::new(3, TimeUnit::Months),
            Self::Euribor6M => Tenor::new(6, TimeUnit::Months),
            Self::Euribor12M => Tenor::new(12, TimeUnit::Months),
        }
    }
}

/// Any published interest rate.
///
/// ```
/// use oxi_ito::{Date, RateIndex, TermIndex::Euribor3M};
///
/// let index = RateIndex::from(Euribor3M);
/// let start = index.value_date(Date::new(2026, 3, 16)?)?;
/// assert_eq!(start.to_string(), "2026-03-18");
/// assert_eq!(index.maturity_date(start)?.to_string(), "2026-06-18");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum RateIndex {
    /// An overnight rate.
    Overnight(OvernightIndex),
    /// A term rate.
    Term(TermIndex),
}

impl RateIndex {
    /// Name used for its curve and fixings in a [`Market`](crate::Market).
    pub fn name(self) -> &'static str {
        match self {
            Self::Overnight(i) => i.name(),
            Self::Term(i) => i.name(),
        }
    }

    /// Currency of the loans behind the rate.
    pub fn currency(self) -> Currency {
        match self {
            Self::Overnight(i) => i.currency(),
            Self::Term(_) => Currency::Eur,
        }
    }

    /// Calendar on which the rate is published.
    pub fn calendar(self) -> Calendar {
        match self {
            Self::Overnight(i) => i.calendar(),
            Self::Term(_) => Calendar::Target,
        }
    }

    /// Day count used to accrue the rate.
    pub fn day_count(self) -> DayCount {
        match self {
            Self::Overnight(i) => i.day_count(),
            Self::Term(_) => DayCount::Actual360,
        }
    }

    /// Length of the loan.
    pub fn tenor(self) -> Tenor {
        match self {
            Self::Overnight(_) => Tenor::new(1, TimeUnit::Days),
            Self::Term(i) => i.tenor(),
        }
    }

    /// Business days from the fixing to the start of the loan.
    pub fn fixing_days(self) -> i32 {
        match self {
            Self::Overnight(_) => 0,
            Self::Term(_) => 2,
        }
    }

    /// Day on which the rate of a loan starting on `value_date` is fixed.
    pub fn fixing_date(self, value_date: Date) -> Result<Date> {
        self.check_open(value_date)?;
        let calendar = self.calendar();
        Ok(calendar.add_business_days(value_date, -self.fixing_days())?)
    }

    /// Start of the loan whose rate is fixed on `fixing_date`.
    pub fn value_date(self, fixing_date: Date) -> Result<Date> {
        self.check_open(fixing_date)?;
        let calendar = self.calendar();
        Ok(calendar.add_business_days(fixing_date, self.fixing_days())?)
    }

    /// End of the loan starting on `value_date`.
    pub fn maturity_date(self, value_date: Date) -> Result<Date> {
        self.loan_date(value_date, self.tenor())
    }

    /// The date a tenor after `start`, by the rules for loans in this index's
    /// market: loans of whole months keep to month ends.
    pub(crate) fn loan_date(self, start: Date, tenor: Tenor) -> Result<Date> {
        let monthly = matches!(tenor.unit(), TimeUnit::Months | TimeUnit::Years);
        let convention = if monthly {
            Convention::ModifiedFollowing
        } else {
            Convention::Following
        };
        let calendar = self.calendar();
        Ok(calendar.advance(start, tenor, convention, monthly)?)
    }

    /// Business days from trade date to the start of a spot loan or swap.
    pub(crate) fn spot_days(self) -> i32 {
        match self {
            Self::Overnight(i) => i.spot_days(),
            Self::Term(_) => self.fixing_days(),
        }
    }

    pub(crate) fn check_open(self, date: Date) -> Result<()> {
        if self.calendar().is_business_day(date) {
            return Ok(());
        }
        Err(Error::invalid(format!(
            "{self} has no fixing on {date}, which is not a business day"
        )))
    }
}

impl From<OvernightIndex> for RateIndex {
    fn from(index: OvernightIndex) -> Self {
        Self::Overnight(index)
    }
}

impl From<TermIndex> for RateIndex {
    fn from(index: TermIndex) -> Self {
        Self::Term(index)
    }
}

/// Finds a name in a list, or says what the list holds.
fn find<T: Copy>(kind: &str, all: &[T], name: impl Fn(T) -> &'static str, text: &str) -> Result<T> {
    let wanted = text.to_ascii_uppercase();
    let found = all.iter().copied().find(|&i| name(i) == wanted);
    found.ok_or_else(|| {
        let names: Vec<_> = all.iter().map(|&i| name(i)).collect();
        Error::Unsupported(format!(
            "unknown {kind} {text:?}; supported: {}",
            names.join(", ")
        ))
    })
}

impl FromStr for OvernightIndex {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        find("overnight index", &Self::ALL, Self::name, text)
    }
}

impl FromStr for TermIndex {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        find("term index", &Self::ALL, Self::name, text)
    }
}

impl FromStr for RateIndex {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let overnight = OvernightIndex::ALL.map(Self::Overnight);
        let all = [&overnight[..], &TermIndex::ALL.map(Self::Term)].concat();
        find("index", &all, Self::name, text)
    }
}

impl fmt::Display for OvernightIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl fmt::Display for TermIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl fmt::Display for RateIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
