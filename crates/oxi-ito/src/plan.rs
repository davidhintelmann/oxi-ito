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
use oxi_ito_time::{Convention, Date, DayCount};

use crate::curve::View;
use crate::market::Fixings;
use crate::{Error, OvernightIndex, OvernightSwap, Result};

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

#[derive(Debug, Clone, PartialEq)]
struct Period {
    /// Payment time on the discount curve.
    pay: f64,
    /// Accrual fraction, the same for both legs.
    accrual: f64,
    /// Growth already fixed.
    known: f64,
    ahead: Vec<Growth>,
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
    /// Value of the compounded overnight rate, without spread.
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
        for (start, end) in swap.schedule().periods() {
            let pay_date = payment_date(index, end, swap.payment_lag())?;
            // Payments on or before the curve's reference date are settled.
            if pay_date <= discount.reference {
                continue;
            }
            let (known, ahead) = compounding(index, start, end, as_of, fixings, forecast)?;
            periods.push(Period {
                pay: discount.time(pay_date),
                accrual: index.day_count().year_fraction(start, end),
                known,
                ahead,
            });
        }
        Ok(Self { periods })
    }

    pub(crate) fn legs<T: Real>(&self, forecast: &View<T>, discount: &View<T>) -> Result<Legs<T>> {
        let mut annuity = T::from(0.0);
        let mut overnight = T::from(0.0);
        for p in &self.periods {
            let df = discount.discount(p.pay)?;
            let mut growth = T::from(p.known);
            for g in &p.ahead {
                growth *= match *g {
                    Growth::Ratio { from, to } => {
                        forecast.discount(from)? / forecast.discount(to)?
                    }
                    Growth::Partial {
                        from,
                        to,
                        own,
                        accrued,
                    } => {
                        let ratio = forecast.discount(from)? / forecast.discount(to)?;
                        (ratio - 1.0) * (accrued / own) + 1.0
                    }
                };
            }
            annuity += df * p.accrual;
            // rate * accrual, where rate = (growth - 1) / accrual
            overnight += df * (growth - 1.0);
        }
        Ok(Legs { annuity, overnight })
    }
}

/// When a period ending on `end` pays.
pub(crate) fn payment_date(index: OvernightIndex, end: Date, lag: i32) -> Result<Date> {
    Ok(index.calendar().add_business_days(end, lag)?)
}

/// Splits a period into growth that is already fixed and growth to forecast.
fn compounding(
    index: OvernightIndex,
    start: Date,
    end: Date,
    as_of: Date,
    fixings: Option<&Fixings>,
    forecast: Clock,
) -> Result<(f64, Vec<Growth>)> {
    let calendar = index.calendar();
    let years = |a, b| index.day_count().year_fraction(a, b);
    let next = |d| calendar.add_business_days(d, 1);
    let fixing = |d: Date| fixings.and_then(|f| f.get(&d)).copied();

    // `fix` is both the fixing date and the start of the overnight deposit. If
    // the period starts on a holiday, the first deposit started before it.
    let mut fix = calendar.adjust(start, Convention::Preceding)?;
    let mut known = 1.0;
    while fix < end && fix <= as_of {
        let rate = match fixing(fix) {
            Some(rate) => rate,
            // Today's rate may not be published yet; forecast it.
            None if fix == as_of => break,
            None => {
                return Err(Error::MissingFixing {
                    index: index.name().to_owned(),
                    date: fix,
                });
            }
        };
        let to = next(fix)?;
        known *= 1.0 + rate * years(fix.max(start), to.min(end));
        fix = to;
    }

    let mut ahead = Vec::new();
    let partial = |from: Date, to: Date| Growth::Partial {
        from: forecast.time(from),
        to: forecast.time(to),
        own: years(from, to),
        accrued: years(from.max(start), to.min(end)),
    };
    if fix < start {
        let to = next(fix)?;
        ahead.push(partial(fix, to));
        fix = to;
    }
    let whole_end = calendar.adjust(end, Convention::Preceding)?;
    if fix < whole_end {
        ahead.push(Growth::Ratio {
            from: forecast.time(fix),
            to: forecast.time(whole_end),
        });
        fix = whole_end;
    }
    if fix < end {
        ahead.push(partial(fix, next(fix)?));
    }
    Ok((known, ahead))
}
