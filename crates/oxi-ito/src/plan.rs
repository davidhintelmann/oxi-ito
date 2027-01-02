// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/cashflows/overnightindexedcoupon.cpp,
// ql/cashflows/overnightindexedcouponpricer.cpp, ql/cashflows/cashflows.cpp
// Copyright (C) 2009 Roland Lichters
// Copyright (C) 2009 Ferdinando Ametrano
// Copyright (C) 2014 Peter Caspers
// Copyright (C) 2016 Stefano Fondi
// Copyright (C) 2017 Joseph Jeisman
// Copyright (C) 2017 Fabrice Lecuyer
// Copyright (C) 2005, 2006 StatPro Italia srl
// Copyright (C) 2005 Charles Whitmore
// Copyright (C) 2007, 2008, 2009, 2010, 2011, 2012 Ferdinando Ametrano
// Copyright (C) 2008 Toyin Akin

//! Swaps with all date arithmetic done, ready to price repeatedly.

use oxi_ito_math::Real;
use oxi_ito_time::{Calendar, Convention, Date, DayCount};

use crate::curve::View;
use crate::market::Fixings;
use crate::{Averaging, Error, OvernightAccrual, OvernightIndex, OvernightSwap, RateIndex, Result};

/// Turns dates into times on one curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Clock {
    pub(crate) reference: Date,
    pub(crate) day_count: DayCount,
}

impl Clock {
    pub(crate) fn time(self, date: Date) -> f64 {
        self.day_count.year_fraction(self.reference, date)
    }
}

/// How the overnight investment grows over part of a period.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Growth {
    /// Whole overnight periods, whose product telescopes to a discount ratio.
    Ratio { from: f64, to: f64 },
    /// One overnight rate accrued for a length other than its own.
    Partial {
        from: f64,
        to: f64,
        own: f64,
        accrued: f64,
    },
}

impl Growth {
    #[inline(always)]
    fn factor<T: Real>(&self, forecast: &View<T>) -> Result<T> {
        Ok(match *self {
            Self::Ratio { from, to } => forecast.discount(from)? / forecast.discount(to)?,
            Self::Partial {
                from,
                to,
                own,
                accrued,
            } => {
                let ratio = forecast.discount(from)? / forecast.discount(to)?;
                (ratio - 1.0) * (accrued / own) + 1.0
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Period {
    /// Payment time on the discount curve.
    pay: f64,
    /// Accrual fraction, the same for both legs.
    accrual: f64,
    /// Accrual fraction over the one on which rates were observed.
    scale: f64,
    interest: Interest,
}

/// Overnight interest earned over a period on a notional of 1.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Interest {
    averaging: Averaging,
    /// Growth factor already fixed when compounding, interest when averaging.
    known: f64,
    ahead: Vec<Growth>,
}

impl Interest {
    fn new(averaging: Averaging) -> Self {
        let known = match averaging {
            Averaging::Compounded => 1.0,
            Averaging::Simple => 0.0,
        };
        Self {
            averaging,
            known,
            ahead: Vec::new(),
        }
    }

    /// Adds a published rate.
    fn fix(&mut self, rate: f64, accrued: f64) {
        match self.averaging {
            Averaging::Compounded => self.known *= 1.0 + rate * accrued,
            Averaging::Simple => self.known += rate * accrued,
        }
    }

    /// Overnight interest for a single period from `start` to `end`, counting
    /// only what is earned before `until`. Also returns the years over which rates
    /// were observed.
    #[inline(never)]
    pub(crate) fn single(
        index: OvernightIndex,
        (start, end, until): (Date, Date, Date),
        rules: OvernightAccrual,
        as_of: Date,
        fixings: Option<&Fixings>,
        forecast: Clock,
    ) -> Result<(Self, f64)> {
        let observer = Observer {
            index,
            calendar: index.calendar(),
            day_count: index.day_count(),
            as_of,
            fixings,
            forecast,
        };
        if rules.is_plain() {
            let interest = observer.compounded(start, until)?;
            return Ok((interest, observer.years(start, until)));
        }
        observer.daily(start, end, until, rules)
    }

    #[inline(always)]
    pub(crate) fn value<T: Real>(&self, forecast: &View<T>) -> Result<T> {
        if self.averaging == Averaging::Simple {
            return self.simple(forecast);
        }
        let mut growth = T::from(self.known);
        for g in &self.ahead {
            growth *= g.factor(forecast)?;
        }
        Ok(growth - 1.0)
    }

    /// How the interest still to come moves with forward rates. `twin` is the same interest
    /// planned with another clock, in whose times the spans are.
    pub(crate) fn spans<'a, T: Real>(
        &'a self,
        twin: &'a Self,
        forecast: &'a View<T>,
    ) -> impl Iterator<Item = Result<Span<T>>> + 'a {
        self.ahead.iter().zip(&twin.ahead).map(|(own, other)| {
            let (from, to) = match *other {
                Growth::Ratio { from, to } | Growth::Partial { from, to, .. } => (from, to),
            };
            let weight = match *own {
                Growth::Ratio { .. } => T::from(1.0),
                Growth::Partial {
                    from,
                    to,
                    own: length,
                    accrued,
                } => {
                    let ratio = forecast.discount(from)? / forecast.discount(to)?;
                    let slope = ratio * (accrued / length);
                    match self.averaging {
                        Averaging::Compounded => slope / own.factor(forecast)?,
                        Averaging::Simple => slope,
                    }
                }
            };
            Ok(Span { from, to, weight })
        })
    }

    pub(crate) fn averaging(&self) -> Averaging {
        self.averaging
    }

    /// Kept out of line so that compounding, the usual case, stays fast.
    #[inline(never)]
    fn simple<T: Real>(&self, forecast: &View<T>) -> Result<T> {
        let mut interest = T::from(self.known);
        for g in &self.ahead {
            interest += g.factor(forecast)? - 1.0;
        }
        Ok(interest)
    }
}

/// A time over which money earns the forward rate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Span<T> {
    pub(crate) from: f64,
    pub(crate) to: f64,
    /// Change of the logarithm of growth over that of the forward growth factor, or for simple
    /// averages, change of the interest over it.
    pub(crate) weight: T,
}

/// One period of a swap: its discount factor and overnight interest.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Coupon<T> {
    pub(crate) discount: T,
    pub(crate) accrual: f64,
    pub(crate) scale: f64,
    pub(crate) interest: T,
}

/// The unpaid periods of a swap.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SwapPlan {
    periods: Vec<Period>,
}

/// Leg values for a notional of 1, before signs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Legs<T> {
    /// Value of paying 1 per year on the accrual dates.
    pub(crate) annuity: T,
    /// Value of the averaged overnight rate, without spread.
    pub(crate) overnight: T,
}

impl SwapPlan {
    pub(crate) fn new(
        swap: &OvernightSwap,
        as_of: Date,
        fixings: Option<&Fixings>,
        forecast: Clock,
        discount: Clock,
    ) -> Result<Self> {
        let index = swap.index();
        let mut periods = Vec::with_capacity(swap.schedule().dates().len());
        let rules = swap.accrual();
        let observer = Observer {
            index,
            calendar: index.calendar(),
            day_count: index.day_count(),
            as_of,
            fixings,
            forecast,
        };
        for (start, end) in swap.schedule().periods() {
            let pay_date = observer
                .calendar
                .add_business_days(end, swap.payment_lag())?;
            // Payments on or before the curve's reference date are settled.
            if pay_date <= discount.reference {
                continue;
            }
            let accrual = observer.years(start, end);
            let (interest, scale) = if rules.is_plain() {
                (observer.compounded(start, end)?, 1.0)
            } else {
                let (interest, observed) = observer.daily(start, end, end, rules)?;
                (interest, accrual / observed)
            };
            periods.push(Period {
                pay: discount.time(pay_date),
                accrual,
                scale,
                interest,
            });
        }
        Ok(Self { periods })
    }

    /// Every period on its own.
    pub(crate) fn coupons<'a, T: Real>(
        &'a self,
        forecast: &'a View<T>,
        discount: &'a View<T>,
    ) -> impl Iterator<Item = Result<Coupon<T>>> + 'a {
        self.periods.iter().map(|p| {
            Ok(Coupon {
                discount: discount.discount(p.pay)?,
                accrual: p.accrual,
                scale: p.scale,
                interest: p.interest.value(forecast)?,
            })
        })
    }

    /// Payment time and interest of every period.
    pub(crate) fn interests(&self) -> impl Iterator<Item = (f64, &Interest)> {
        self.periods.iter().map(|p| (p.pay, &p.interest))
    }

    pub(crate) fn legs<T: Real>(&self, forecast: &View<T>, discount: &View<T>) -> Result<Legs<T>> {
        let mut annuity = T::from(0.0);
        let mut overnight = T::from(0.0);
        for p in &self.periods {
            let df = discount.discount(p.pay)?;
            annuity += df * p.accrual;
            let mut interest = p.interest.value(forecast)?;
            if p.scale != 1.0 {
                interest = interest * p.scale;
            }
            overnight += df * interest;
        }
        Ok(Legs { annuity, overnight })
    }
}

/// When a period ending on `end` pays.
pub(crate) fn payment_date(index: OvernightIndex, end: Date, lag: i32) -> Result<Date> {
    Ok(index.calendar().add_business_days(end, lag)?)
}

/// The published rate, or `None` if it has to be forecast.
pub(crate) fn published(
    index: RateIndex,
    date: Date,
    as_of: Date,
    fixings: Option<&Fixings>,
) -> Result<Option<f64>> {
    if date > as_of {
        return Ok(None);
    }
    let rate = fixings.and_then(|f| f.get(&date)).copied();
    // Today's rate may not be published yet.
    if rate.is_none() && date < as_of {
        return Err(Error::MissingFixing {
            index: index.name().to_owned(),
            date,
        });
    }
    Ok(rate)
}

/// The rate of one coupon on a term index.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum FloatingRate {
    /// Already published.
    Known(f64),
    /// Read from the forecast curve, over the index's own dates.
    Forecast { from: f64, to: f64, years: f64 },
}

impl FloatingRate {
    /// The rate for a period that starts on `start`.
    pub(crate) fn new(
        index: RateIndex,
        start: Date,
        as_of: Date,
        fixings: Option<&Fixings>,
        forecast: Clock,
    ) -> Result<Self> {
        let calendar = index.calendar();
        let fixing = calendar.add_business_days(start, -index.fixing_days())?;
        if let Some(rate) = published(index, fixing, as_of, fixings)? {
            return Ok(Self::Known(rate));
        }
        let start = index.value_date(fixing)?;
        let end = index.maturity_date(start)?;
        Ok(Self::Forecast {
            from: forecast.time(start),
            to: forecast.time(end),
            years: index.day_count().year_fraction(start, end),
        })
    }

    #[inline]
    pub(crate) fn value<T: Real>(&self, forecast: &View<T>) -> Result<T> {
        Ok(match *self {
            Self::Known(rate) => T::from(rate),
            Self::Forecast { from, to, years } => {
                (forecast.discount(from)? / forecast.discount(to)? - 1.0) / years
            }
        })
    }

    /// Latest time at which it reads the forecast curve.
    pub(crate) fn last_time(&self) -> f64 {
        match *self {
            Self::Known(_) => 0.0,
            Self::Forecast { to, .. } => to,
        }
    }
}

/// Splits periods into interest that is already fixed and interest to forecast.
#[derive(Clone, Copy)]
struct Observer<'a> {
    index: OvernightIndex,
    // Looked up once, because every period needs them.
    calendar: Calendar,
    day_count: DayCount,
    as_of: Date,
    fixings: Option<&'a Fixings>,
    forecast: Clock,
}

impl Observer<'_> {
    #[inline]
    fn years(&self, from: Date, to: Date) -> f64 {
        self.day_count.year_fraction(from, to)
    }

    fn published(&self, date: Date) -> Result<Option<f64>> {
        published(self.index.into(), date, self.as_of, self.fixings)
    }

    /// The overnight rate from `from` to `to`, earned for `accrued` years.
    fn partial(&self, from: Date, to: Date, accrued: f64) -> Growth {
        Growth::Partial {
            from: self.forecast.time(from),
            to: self.forecast.time(to),
            own: self.years(from, to),
            accrued,
        }
    }

    /// Plain compounding, without visiting the days still to come.
    #[inline(always)]
    fn compounded(&self, start: Date, end: Date) -> Result<Interest> {
        let calendar = self.calendar;
        let next = |d| calendar.add_business_days(d, 1);
        let accrued = |from: Date, to: Date| self.years(from.max(start), to.min(end));
        let mut result = Interest::new(Averaging::Compounded);

        // `fix` is both the fixing date and the start of the overnight deposit. If
        // the period starts on a holiday, the first deposit started before it.
        let mut fix = calendar.adjust(start, Convention::Preceding)?;
        while fix < end && fix <= self.as_of {
            let Some(rate) = self.published(fix)? else {
                break;
            };
            let to = next(fix)?;
            result.fix(rate, accrued(fix, to));
            fix = to;
        }
        if fix < start {
            let to = next(fix)?;
            result.ahead.push(self.partial(fix, to, accrued(fix, to)));
            fix = to;
        }
        let whole_end = calendar.adjust(end, Convention::Preceding)?;
        if fix < whole_end {
            result.ahead.push(Growth::Ratio {
                from: self.forecast.time(fix),
                to: self.forecast.time(whole_end),
            });
            fix = whole_end;
        }
        if fix < end {
            let to = next(fix)?;
            result.ahead.push(self.partial(fix, to, accrued(fix, to)));
        }
        Ok(result)
    }

    /// Any way of averaging, day by day, up to `until`. Also returns the years over
    /// which rates were observed.
    #[inline(never)]
    fn daily(
        &self,
        start: Date,
        end: Date,
        until: Date,
        rules: OvernightAccrual,
    ) -> Result<(Interest, f64)> {
        let calendar = self.calendar;
        let lookback = rules.lookback();
        let first = calendar.adjust(start, Convention::Preceding)?;
        let last = calendar.adjust(end, Convention::Following)?;
        // Rate `i` is published on `days[i]` and applies from `days[i + lookback]`.
        let days: Vec<Date> = calendar
            .business_days(calendar.add_business_days(first, -lookback)?, last)
            .collect();
        let applied = &days[lookback as usize..];
        let count = applied.len() - 1;
        rules.check_period(count)?;
        let last_used = count - 1 - rules.lockout() as usize;
        let shifted = rules.observation_shift() && lookback > 0;

        let mut result = Interest::new(rules.averaging());
        let counted = applied[..count].partition_point(|&d| d < until);
        for i in 0..counted {
            let used = i.min(last_used);
            let (from, to) = (days[used], days[used + 1]);
            let accrued = if shifted {
                self.years(days[i], days[i + 1])
            } else {
                self.years(applied[i].max(start), applied[i + 1].min(until))
            };
            if let Some(rate) = self.published(from)? {
                result.fix(rate, accrued);
                continue;
            }
            let growth = self.partial(from, to, accrued);
            // Days that compound over their own length telescope.
            let whole = rules.averaging() == Averaging::Compounded
                && i == used
                && accrued == self.years(from, to);
            match (growth, result.ahead.last_mut()) {
                (Growth::Partial { from, to, .. }, Some(Growth::Ratio { to: end, .. }))
                    if whole && *end == from =>
                {
                    *end = to;
                }
                (Growth::Partial { from, to, .. }, _) if whole => {
                    result.ahead.push(Growth::Ratio { from, to });
                }
                _ => result.ahead.push(growth),
            }
        }
        let observed = if shifted {
            self.years(days[0], days[counted])
        } else {
            self.years(start, until)
        };
        Ok((result, observed))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn day_by_day_gives_the_shortcut() {
        let as_of: Date = "2026-03-16".parse().unwrap();
        let observer = Observer {
            index: OvernightIndex::Sofr,
            calendar: OvernightIndex::Sofr.calendar(),
            day_count: OvernightIndex::Sofr.day_count(),
            as_of,
            fixings: None,
            forecast: Clock {
                reference: as_of,
                day_count: DayCount::Actual365Fixed,
            },
        };
        // Business days, and starts and ends on weekends and Independence Day.
        let days = ["2026-03-16", "2026-03-21", "2026-07-03", "2026-07-05"];
        for start in days {
            for end in ["2026-10-01", "2026-10-03", "2026-07-06"] {
                let (start, end) = (start.parse().unwrap(), end.parse().unwrap());
                let (daily, _) = observer
                    .daily(start, end, end, OvernightAccrual::default())
                    .unwrap();
                assert_eq!(daily, observer.compounded(start, end).unwrap());
            }
        }
    }
}
