// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/time/schedule.cpp (backward generation only)
// Copyright (C) 2006, 2007, 2008, 2010, 2011, 2015 Ferdinando Ametrano
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2009, 2012 StatPro Italia srl

use crate::{Calendar, Convention, Date, DateError, Tenor, TimeUnit};

/// The ordered accrual dates of a leg.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    dates: Vec<Date>,
}

impl Schedule {
    /// Steps back from `end` to `start`, leaving any short period at the front.
    pub fn backward(
        start: Date,
        end: Date,
        step: Tenor,
        calendar: Calendar,
        convention: Convention,
        end_of_month: bool,
    ) -> Result<Self, DateError> {
        if start >= end {
            return Err(DateError::Schedule(format!(
                "start {start} is not before end {end}"
            )));
        }
        if step.count() <= 0 {
            return Err(DateError::Schedule(format!("step {step} is not positive")));
        }
        let end_of_month =
            end_of_month && matches!(step.unit(), TimeUnit::Months | TimeUnit::Years);
        let adjust = |d| calendar.adjust(d, convention);

        let mut dates = vec![end];
        let mut last = adjust(end)?;
        for k in 1.. {
            let date = match Calendar::None.advance(end, step.times(-k)?, convention, end_of_month)
            {
                Ok(date) if date >= start => date,
                // Before the start, or before the first supported date.
                Ok(_) | Err(DateError::OutOfRange) => break,
                Err(e) => return Err(e),
            };
            // Skip dates that would coincide once adjusted.
            if adjust(date)? != last {
                last = adjust(date)?;
                dates.push(date);
            }
        }
        if last != adjust(start)? {
            dates.push(start);
        }
        dates.reverse();

        let n = dates.len();
        let to_month_end = end_of_month && calendar.is_end_of_month(end)?;
        for (i, date) in dates.iter_mut().enumerate() {
            let inner = i != 0 && i != n - 1;
            *date = adjust(if to_month_end && inner {
                date.end_of_month()
            } else {
                *date
            })?;
        }
        // End-of-month moves can make inner dates meet the ends.
        if n > 2 && dates[n - 2] >= dates[n - 1] {
            dates.remove(n - 2);
        }
        if dates.len() > 2 && dates[1] <= dates[0] {
            dates.remove(1);
        }
        if dates.len() < 2 || dates.windows(2).any(|w| w[0] >= w[1]) {
            return Err(DateError::Schedule(format!(
                "{start} to {end} has no accrual period after adjustment"
            )));
        }
        Ok(Self { dates })
    }

    /// Accrual dates, first to last. There are always at least two.
    pub fn dates(&self) -> &[Date] {
        &self.dates
    }

    /// Consecutive (start, end) pairs.
    pub fn periods(&self) -> impl Iterator<Item = (Date, Date)> + '_ {
        self.dates.windows(2).map(|w| (w[0], w[1]))
    }
}
