// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/time/schedule.cpp (forward and backward
// generation), and reference periods from ql/cashflows/fixedratecoupon.cpp
// Copyright (C) 2006, 2007, 2008, 2010, 2011, 2015 Ferdinando Ametrano
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2009, 2012 StatPro Italia srl
// Copyright (C) 2003, 2004, 2007 StatPro Italia srl
// Copyright (C) 2007 Piter Dias
// Copyright (C) 2010 Ferdinando Ametrano
// Copyright (C) 2017 Joseph Jeisman
// Copyright (C) 2017 Fabrice Lecuyer

use crate::{Calendar, Convention, Date, DateError, Tenor, TimeUnit};

/// The ordered accrual dates of a leg.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    dates: Vec<Date>,
    /// One entry per period.
    regular: Vec<bool>,
    step: Option<Step>,
}

/// How to count one full period from a date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Step {
    tenor: Tenor,
    calendar: Calendar,
    convention: Convention,
    end_of_month: bool,
}

impl Step {
    fn from(self, date: Date, periods: i32) -> Result<Date, DateError> {
        let tenor = self.tenor.times(periods)?;
        self.calendar
            .advance(date, tenor, self.convention, self.end_of_month)
    }
}

/// Settings for a [`Schedule`], starting from [`Schedule::builder`].
///
/// By default dates are generated backwards from the end, no calendar applies
/// and nothing is adjusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct ScheduleBuilder {
    start: Date,
    end: Date,
    step: Tenor,
    calendar: Calendar,
    convention: Convention,
    end_convention: Convention,
    forward: bool,
    end_of_month: bool,
    first: Option<Date>,
    next_to_last: Option<Date>,
}

impl ScheduleBuilder {
    /// Moves every date to a business day of a calendar.
    pub fn with_calendar(mut self, calendar: Calendar, convention: Convention) -> Self {
        self.calendar = calendar;
        self.convention = convention;
        self.end_convention = convention;
        self
    }

    /// Adjusts the final date differently from the others. Bonds often leave it
    /// unadjusted. Call this after [`with_calendar`](Self::with_calendar).
    pub fn with_end_convention(mut self, convention: Convention) -> Self {
        self.end_convention = convention;
        self
    }

    /// Steps forward from the start, which puts any odd period at the end.
    pub fn forward(mut self) -> Self {
        self.forward = true;
        self
    }

    /// Keeps dates at month end when the date they are counted from is one.
    /// Ignored for steps in days or weeks.
    pub fn with_end_of_month(mut self, on: bool) -> Self {
        self.end_of_month = on;
        self
    }

    /// Sets the end of the first period, to give it an unusual length.
    pub fn with_first_date(mut self, date: Date) -> Self {
        self.first = Some(date);
        self
    }

    /// Sets the start of the last period, to give it an unusual length.
    pub fn with_next_to_last_date(mut self, date: Date) -> Self {
        self.next_to_last = Some(date);
        self
    }

    /// Generates the dates.
    pub fn build(self) -> Result<Schedule, DateError> {
        let Self { start, end, .. } = self;
        let fail = |text: String| Err(DateError::Schedule(text));
        if start >= end {
            return fail(format!("start {start} is not before end {end}"));
        }
        if self.step.count() <= 0 {
            return fail(format!("step {} is not positive", self.step));
        }
        let first = self.first.filter(|&d| d != start);
        let next_to_last = self.next_to_last.filter(|&d| d != end);
        if let Some(d) = first.filter(|&d| d <= start || d > end) {
            return fail(format!("first date {d} is not between {start} and {end}"));
        }
        if let Some(d) = next_to_last.filter(|&d| d < start || d >= end) {
            return fail(format!(
                "next-to-last date {d} is not between {start} and {end}"
            ));
        }
        if let (Some(a), Some(b)) = (first, next_to_last)
            && a > b
        {
            return fail(format!("first date {a} is after next-to-last date {b}"));
        }
        let end_of_month =
            self.end_of_month && matches!(self.step.unit(), TimeUnit::Months | TimeUnit::Years);
        let sign = if self.forward { 1 } else { -1 };

        // Walk from one end to the other. `near` and `far` are the optional
        // fixed dates next to each end, in walking order.
        let (origin, near, far, target) = if self.forward {
            (start, first, next_to_last, end)
        } else {
            (end, next_to_last, first, start)
        };
        let target_convention = if self.forward {
            self.end_convention
        } else {
            self.convention
        };
        let adjust = |d| self.calendar.adjust(d, self.convention);
        // None once the step leaves the supported range of dates.
        let step = |from: Date, n: i32| -> Result<Option<Date>, DateError> {
            let tenor = self.step.times(sign * n)?;
            match Calendar::None.advance(from, tenor, self.convention, end_of_month) {
                Ok(date) => Ok(Some(date)),
                Err(DateError::OutOfRange) => Ok(None),
                Err(e) => Err(e),
            }
        };

        let mut walk = Walk {
            dates: vec![origin],
            regular: Vec::new(),
        };
        let mut seed = origin;
        if let Some(date) = near {
            walk.push(date, step(origin, 1)? == Some(date));
            seed = date;
        }
        let stop = far.unwrap_or(target);
        for n in 1.. {
            let inside = |d: &Date| if self.forward { *d <= stop } else { *d >= stop };
            let Some(date) = step(seed, n)?.filter(inside) else {
                break;
            };
            // Skip dates that would coincide once adjusted.
            if adjust(walk.last())? != adjust(date)? {
                walk.push(date, true);
            }
        }
        if let Some(date) = far
            && adjust(walk.last())? != adjust(date)?
        {
            walk.push(date, step(walk.last(), 1)? == Some(date));
        }
        let to_target = |d| self.calendar.adjust(d, target_convention);
        if to_target(walk.last())? != to_target(target)? {
            // QuantLib marks this last period irregular when stepping forward.
            let regular = !self.forward && step(walk.last(), 1)? == Some(target);
            walk.push(target, regular);
        }
        let Walk {
            mut dates,
            mut regular,
        } = walk;
        if !self.forward {
            dates.reverse();
            regular.reverse();
        }

        let last = dates.len() - 1;
        let to_month_end = end_of_month && self.calendar.is_end_of_month(seed)?;
        for (i, date) in dates.iter_mut().enumerate() {
            let inner = i != 0 && i != last;
            *date = if i == last {
                self.calendar.adjust(*date, self.end_convention)?
            } else if inner && to_month_end {
                adjust(date.end_of_month())?
            } else {
                adjust(*date)?
            };
        }
        // Adjusted inner dates can meet or pass the ends.
        if last >= 2 && dates[last - 1] >= dates[last] {
            regular[last - 2] = dates[last - 1] == dates[last];
            dates.remove(last - 1);
            regular.pop();
        }
        if dates.len() > 2 && dates[1] <= dates[0] {
            regular[1] = dates[1] == dates[0];
            dates.remove(1);
            regular.remove(0);
        }
        if dates.len() < 2 || dates.windows(2).any(|w| w[0] >= w[1]) {
            return fail(format!(
                "{start} to {end} has dates out of order after adjustment"
            ));
        }
        let step = Step {
            tenor: self.step,
            calendar: self.calendar,
            convention: self.convention,
            end_of_month: self.end_of_month,
        };
        Ok(Schedule {
            dates,
            regular,
            step: Some(step),
        })
    }
}

struct Walk {
    dates: Vec<Date>,
    regular: Vec<bool>,
}

impl Walk {
    fn push(&mut self, date: Date, regular: bool) {
        self.dates.push(date);
        self.regular.push(regular);
    }

    fn last(&self) -> Date {
        self.dates[self.dates.len() - 1]
    }
}

impl Schedule {
    /// Starts a schedule from `start` to `end` with one date every `step`.
    ///
    /// ```
    /// use oxi_ito_time::{Calendar, Convention, Date, Schedule};
    ///
    /// let (start, end) = (Date::new(2024, 1, 15)?, Date::new(2025, 3, 31)?);
    /// let schedule = Schedule::builder(start, end, "6M".parse()?)
    ///     .with_calendar(Calendar::Target, Convention::ModifiedFollowing)
    ///     .with_end_of_month(true)
    ///     .build()?;
    /// let dates: Vec<String> = schedule.dates().iter().map(|d| d.to_string()).collect();
    /// assert_eq!(dates, ["2024-01-15", "2024-03-28", "2024-09-30", "2025-03-31"]);
    /// assert_eq!(schedule.regular(), [false, true, true]); // a short first period
    /// # Ok::<(), oxi_ito_time::DateError>(())
    /// ```
    pub fn builder(start: Date, end: Date, step: Tenor) -> ScheduleBuilder {
        ScheduleBuilder {
            start,
            end,
            step,
            calendar: Calendar::None,
            convention: Convention::Unadjusted,
            end_convention: Convention::Unadjusted,
            forward: false,
            end_of_month: false,
            first: None,
            next_to_last: None,
        }
    }

    /// Uses dates as given. They must increase, and there must be two or more.
    /// Every period counts as regular.
    pub fn from_dates(dates: Vec<Date>) -> Result<Self, DateError> {
        if dates.len() < 2 || dates.windows(2).any(|w| w[0] >= w[1]) {
            return Err(DateError::Schedule(
                "a schedule needs two or more increasing dates".to_owned(),
            ));
        }
        let regular = vec![true; dates.len() - 1];
        Ok(Self {
            dates,
            regular,
            step: None,
        })
    }

    /// Says how long the periods of [`from_dates`](Self::from_dates) are meant to
    /// be, and which of them have that full length.
    pub fn with_step(mut self, step: Tenor, regular: Vec<bool>) -> Result<Self, DateError> {
        if regular.len() != self.regular.len() || step.count() <= 0 {
            return Err(DateError::Schedule(format!(
                "expected a positive step and {} flags, got {step} and {}",
                self.regular.len(),
                regular.len()
            )));
        }
        self.regular = regular;
        self.step = Some(Step {
            tenor: step,
            calendar: Calendar::None,
            convention: Convention::Unadjusted,
            end_of_month: false,
        });
        Ok(self)
    }

    /// The part that starts on one of the dates.
    ///
    /// ```
    /// use oxi_ito_time::{Date, Schedule};
    ///
    /// let (start, end) = (Date::new(2024, 1, 15)?, Date::new(2026, 1, 15)?);
    /// let schedule = Schedule::builder(start, end, "1Y".parse()?).build()?;
    /// assert_eq!(schedule.starting_on(Date::new(2025, 1, 15)?)?.dates().len(), 2);
    /// # Ok::<(), oxi_ito_time::DateError>(())
    /// ```
    pub fn starting_on(&self, date: Date) -> Result<Self, DateError> {
        match self.dates.binary_search(&date) {
            Ok(i) if i < self.regular.len() => Ok(Self {
                dates: self.dates[i..].to_vec(),
                regular: self.regular[i..].to_vec(),
                step: self.step,
            }),
            _ => Err(DateError::Schedule(format!(
                "no period of the schedule starts on {date}"
            ))),
        }
    }

    /// Accrual dates, first to last. There are always at least two.
    pub fn dates(&self) -> &[Date] {
        &self.dates
    }

    /// Whether each period has the full length of the step.
    pub fn regular(&self) -> &[bool] {
        &self.regular
    }

    /// Time between dates, unless the dates were given without one.
    pub fn step(&self) -> Option<Tenor> {
        self.step.map(|s| s.tenor)
    }

    /// The full coupon period that each period belongs to, which is what
    /// [`DayCount::year_fraction_in`](crate::DayCount::year_fraction_in) asks for.
    ///
    /// These are the periods themselves, except for a first or last period of
    /// unusual length.
    pub fn reference_periods(&self) -> Result<Vec<(Date, Date)>, DateError> {
        let mut periods: Vec<_> = self.periods().collect();
        let Some(step) = self.step else {
            return Ok(periods);
        };
        let last = periods.len() - 1;
        if !self.regular[last] {
            periods[last].1 = step.from(periods[last].0, 1)?;
        }
        if !self.regular[0] {
            let end = self.dates[1];
            periods[0] = (step.from(end, -1)?, end);
        }
        Ok(periods)
    }

    /// Consecutive (start, end) pairs.
    pub fn periods(&self) -> impl Iterator<Item = (Date, Date)> + '_ {
        self.dates.windows(2).map(|w| (w[0], w[1]))
    }
}
