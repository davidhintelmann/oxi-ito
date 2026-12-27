// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/instruments/makevanillaswap.cpp,
// ql/instruments/fixedvsfloatingswap.cpp, ql/instruments/vanillaswap.cpp,
// ql/cashflows/iborcoupon.cpp
// Copyright (C) 2006, 2007, 2010, 2014, 2015 Ferdinando Ametrano
// Copyright (C) 2006 Katiuscia Manzoni
// Copyright (C) 2006 StatPro Italia srl
// Copyright (C) 2015 Paolo Mazzocchi
// Copyright (C) 2018 Matthias Groncki
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2003, 2004, 2005, 2006, 2007 StatPro Italia srl
// Copyright (C) 2007 Ferdinando Ametrano
// Copyright (C) 2007 Giorgio Facchinetti
// Copyright (C) 2007 Cristina Duminuco
// Copyright (C) 2010, 2011 Ferdinando Ametrano
// Copyright (C) 2017 Joseph Jeisman
// Copyright (C) 2017 Fabrice Lecuyer
// Copyright (C) 2026 Kyrylo Protsenko

use oxi_ito_math::Real;
use oxi_ito_time::{Convention, Date, DayCount, Schedule, Tenor, TimeUnit};

use crate::curve::View;
use crate::engine::{DiscountingEngine, PricingEngine, clock, gradient};
use crate::error::finite;
use crate::market::Fixings;
use crate::plan::{Clock, published};
use crate::{Error, Market, RateIndex, Result, Side, TermIndex};

/// A swap of a fixed rate against a term rate such as EURIBOR.
///
/// The swap is plain data. It holds no market, so one value can be priced
/// against any number of [`Market`] snapshots.
///
/// ```
/// use oxi_ito::{Date, Market, OvernightIndex, TermIndex, TermSwap};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_ois_curve(OvernightIndex::Estr, &[("1Y", 0.0201), ("10Y", 0.0256)])?
///     .with_term_curve(TermIndex::Euribor6M, "ESTR", &[("DEP-6M", 0.0213), ("10Y", 0.0271)])?;
///
/// let swap = TermSwap::new(TermIndex::Euribor6M, today, "10Y".parse()?)?
///     .with_discount_curve("ESTR");
/// let value = swap.price(&market)?;
/// assert!((value.fair_rate.unwrap() - 0.0271).abs() < 1e-10);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct TermSwap {
    index: TermIndex,
    start: Date,
    tenor: Tenor,
    fixed_schedule: Schedule,
    floating_schedule: Schedule,
    fixed_day_count: DayCount,
    side: Side,
    notional: f64,
    fixed_rate: f64,
    spread: f64,
    discount_curve: Option<String>,
}

impl TermSwap {
    /// A swap starting on the index's usual spot date for `trade_date`.
    ///
    /// Defaults: pay fixed at 0% once a year on a 30/360 day count, receive the
    /// index each time it matures, notional 1, no spread.
    pub fn new(index: TermIndex, trade_date: Date, tenor: Tenor) -> Result<Self> {
        let rate = RateIndex::from(index);
        let calendar = rate.calendar();
        let spot = calendar.add_business_days(trade_date, rate.fixing_days())?;
        Self::starting(index, spot, tenor)
    }

    /// A swap with an explicit start date.
    pub fn starting(index: TermIndex, start: Date, tenor: Tenor) -> Result<Self> {
        let yearly = Tenor::new(1, TimeUnit::Years);
        Ok(Self {
            index,
            start,
            tenor,
            fixed_schedule: schedule(index, start, tenor, yearly)?,
            floating_schedule: schedule(index, start, tenor, index.tenor())?,
            fixed_day_count: DayCount::Thirty360,
            side: Side::PayFixed,
            notional: 1.0,
            fixed_rate: 0.0,
            spread: 0.0,
            discount_curve: None,
        })
    }

    /// Sets which leg is paid.
    pub fn with_side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    /// Sets the notional.
    pub fn with_notional(mut self, notional: f64) -> Result<Self> {
        self.notional = finite("notional", notional)?;
        Ok(self)
    }

    /// Sets the fixed rate, as a decimal: 0.03 is 3%.
    pub fn with_fixed_rate(mut self, rate: f64) -> Result<Self> {
        self.fixed_rate = finite("fixed_rate", rate)?;
        Ok(self)
    }

    /// Adds a spread to the floating rate.
    pub fn with_spread(mut self, spread: f64) -> Result<Self> {
        self.spread = finite("spread", spread)?;
        Ok(self)
    }

    /// Sets the time between fixed payments, such as `6M`.
    pub fn with_fixed_step(mut self, step: Tenor) -> Result<Self> {
        self.fixed_schedule = schedule(self.index, self.start, self.tenor, step)?;
        Ok(self)
    }

    /// Sets the day count of the fixed leg.
    pub fn with_fixed_day_count(mut self, day_count: DayCount) -> Result<Self> {
        if day_count == DayCount::ActualActualIsma {
            return Err(Error::Unsupported(format!(
                "{day_count} is for bonds and cannot be used on a swap"
            )));
        }
        self.fixed_day_count = day_count;
        Ok(self)
    }

    /// Discounts on a named curve instead of the index's own.
    pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
        self.discount_curve = Some(name.into());
        self
    }

    /// The floating index.
    pub fn index(&self) -> TermIndex {
        self.index
    }

    /// Accrual dates of the fixed leg.
    pub fn fixed_schedule(&self) -> &Schedule {
        &self.fixed_schedule
    }

    /// Accrual dates of the floating leg.
    pub fn floating_schedule(&self) -> &Schedule {
        &self.floating_schedule
    }

    /// Day count of the fixed leg.
    pub fn fixed_day_count(&self) -> DayCount {
        self.fixed_day_count
    }

    /// Which leg is paid.
    pub fn side(&self) -> Side {
        self.side
    }

    /// The notional.
    pub fn notional(&self) -> f64 {
        self.notional
    }

    /// The fixed rate.
    pub fn fixed_rate(&self) -> f64 {
        self.fixed_rate
    }

    /// The spread over the floating rate.
    pub fn spread(&self) -> f64 {
        self.spread
    }

    /// Name of the curve used for discounting.
    pub fn discount_curve(&self) -> &str {
        self.discount_curve.as_deref().unwrap_or(self.index.name())
    }

    /// Values the swap with the [`DiscountingEngine`].
    pub fn price(&self, market: &Market) -> Result<TermSwapValue> {
        DiscountingEngine.price(self, market)
    }

    /// Exact derivatives of the NPV with respect to each quote of a curve.
    ///
    /// Entries are per unit of quote, in quote order; multiply by 1e-4 for a
    /// rate one basis point higher. The curve can be any that the swap depends
    /// on. If the forecast curve was itself built by discounting on `curve`,
    /// that effect is included.
    pub fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
        let plan = self.plan(market)?;
        let names = [self.index.name(), self.discount_curve()];
        gradient(market, curve, names, |forecast, discount| {
            Ok(self.npv(plan.legs(forecast, discount)?))
        })
    }

    fn plan(&self, market: &Market) -> Result<TermPlan> {
        let forecast = clock(market.curve(self.index.name())?);
        let discount = clock(market.curve(self.discount_curve())?);
        let fixings = market.fixings(self.index.into());
        TermPlan::new(self, market.as_of(), fixings, forecast, discount)
    }

    /// Holder's sign on the fixed leg, times the notional.
    fn scale(&self) -> f64 {
        match self.side {
            Side::PayFixed => -self.notional,
            Side::ReceiveFixed => self.notional,
        }
    }

    fn npv<T: Real>(&self, legs: TermLegs<T>) -> T {
        let fixed = legs.fixed_annuity * self.fixed_rate;
        let floating = legs.floating + legs.floating_annuity * self.spread;
        (fixed - floating) * self.scale()
    }
}

/// The value of a [`TermSwap`] and its legs.
///
/// Leg values carry the sign seen by the holder: paid legs are negative for
/// positive rates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct TermSwapValue {
    /// Net present value.
    pub npv: f64,
    /// Fixed rate at which the swap is worth zero. `None` once every fixed
    /// payment has been made.
    pub fair_rate: Option<f64>,
    /// Floating spread at which the swap is worth zero. `None` once every
    /// floating payment has been made.
    pub fair_spread: Option<f64>,
    /// Value of the fixed leg.
    pub fixed_leg_npv: f64,
    /// Value of the floating leg, including the spread.
    pub floating_leg_npv: f64,
    /// Change in the fixed leg for a fixed rate one basis point higher.
    pub fixed_leg_bps: f64,
    /// Change in the floating leg for a spread one basis point higher.
    pub floating_leg_bps: f64,
}

/// Each floating payment is the index rate forecast for the index's own dates,
/// times the accrual fraction of the payment period.
///
/// QuantLib counterpart: `DiscountingSwapEngine` on a `VanillaSwap` with
/// indexed coupons.
impl PricingEngine<TermSwap> for DiscountingEngine {
    type Output = TermSwapValue;

    fn price(&self, swap: &TermSwap, market: &Market) -> Result<TermSwapValue> {
        let plan = swap.plan(market)?;
        let forecast = View::Constant(market.curve(swap.index.name())?);
        let discount = View::Constant(market.curve(swap.discount_curve())?);
        let legs = plan.legs::<f64>(&forecast, &discount)?;
        let scale = swap.scale();
        let fixed = swap.fixed_rate * legs.fixed_annuity;
        let floating = legs.floating + swap.spread * legs.floating_annuity;
        let over = |x: f64, annuity: f64| (annuity > 0.0).then_some(x / annuity);
        Ok(TermSwapValue {
            npv: swap.npv(legs),
            fair_rate: over(floating, legs.fixed_annuity),
            fair_spread: over(fixed - legs.floating, legs.floating_annuity),
            fixed_leg_npv: scale * fixed,
            floating_leg_npv: -scale * floating,
            fixed_leg_bps: scale * legs.fixed_annuity * 1e-4,
            floating_leg_bps: -scale * legs.floating_annuity * 1e-4,
        })
    }
}

/// Accrual dates counted back from the end of the swap.
fn schedule(index: TermIndex, start: Date, tenor: Tenor, step: Tenor) -> Result<Schedule> {
    let calendar = RateIndex::from(index).calendar();
    Ok(Schedule::builder(start, start.add_tenor(tenor)?, step)
        .with_calendar(calendar, Convention::ModifiedFollowing)
        .build()?)
}

#[derive(Debug, Clone, Copy)]
struct Payment {
    /// Payment time on the discount curve.
    pay: f64,
    /// Accrual fraction.
    accrual: f64,
}

#[derive(Debug, Clone, Copy)]
enum FloatingRate {
    Known(f64),
    Forecast { from: f64, to: f64, years: f64 },
}

/// The unpaid cash flows of a swap, with all date arithmetic done.
#[derive(Debug, Clone)]
pub(crate) struct TermPlan {
    fixed: Vec<Payment>,
    floating: Vec<(Payment, FloatingRate)>,
}

/// Leg values for a notional of 1, before signs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TermLegs<T> {
    /// Value of paying 1 per year on the fixed dates.
    pub(crate) fixed_annuity: T,
    /// Value of paying 1 per year on the floating dates.
    pub(crate) floating_annuity: T,
    /// Value of the floating rate, without spread.
    pub(crate) floating: T,
}

impl TermPlan {
    pub(crate) fn new(
        swap: &TermSwap,
        as_of: Date,
        fixings: Option<&Fixings>,
        forecast: Clock,
        discount: Clock,
    ) -> Result<Self> {
        let index = RateIndex::from(swap.index);
        // Payments on or before the curve's reference date are settled.
        let unpaid = |&(_, end): &(Date, Date)| end > discount.reference;
        let payment = |(start, end), day_count: DayCount| Payment {
            pay: discount.time(end),
            accrual: day_count.year_fraction(start, end),
        };
        let fixed = swap.fixed_schedule.periods().filter(unpaid);
        let fixed = fixed.map(|p| payment(p, swap.fixed_day_count)).collect();
        let mut floating = Vec::with_capacity(swap.floating_schedule.dates().len());
        for period in swap.floating_schedule.periods().filter(unpaid) {
            let calendar = index.calendar();
            let fixing = calendar.add_business_days(period.0, -index.fixing_days())?;
            let rate = match published(index, fixing, as_of, fixings)? {
                Some(rate) => FloatingRate::Known(rate),
                None => {
                    let start = index.value_date(fixing)?;
                    let end = index.maturity_date(start)?;
                    FloatingRate::Forecast {
                        from: forecast.time(start),
                        to: forecast.time(end),
                        years: index.day_count().year_fraction(start, end),
                    }
                }
            };
            floating.push((payment(period, index.day_count()), rate));
        }
        Ok(Self { fixed, floating })
    }

    /// Latest time at which a floating rate reads the forecast curve.
    pub(crate) fn last_forecast(&self) -> f64 {
        let ends = self.floating.iter().map(|(_, rate)| match *rate {
            FloatingRate::Known(_) => 0.0,
            FloatingRate::Forecast { to, .. } => to,
        });
        ends.fold(0.0, f64::max)
    }

    pub(crate) fn legs<T: Real>(
        &self,
        forecast: &View<T>,
        discount: &View<T>,
    ) -> Result<TermLegs<T>> {
        let mut legs = TermLegs {
            fixed_annuity: T::from(0.0),
            floating_annuity: T::from(0.0),
            floating: T::from(0.0),
        };
        for p in &self.fixed {
            legs.fixed_annuity += discount.discount(p.pay)? * p.accrual;
        }
        for (p, rate) in &self.floating {
            let weight = discount.discount(p.pay)? * p.accrual;
            legs.floating_annuity += weight;
            legs.floating += match *rate {
                FloatingRate::Known(rate) => weight * rate,
                FloatingRate::Forecast { from, to, years } => {
                    let growth = forecast.discount(from)? / forecast.discount(to)?;
                    weight * ((growth - 1.0) / years)
                }
            };
        }
        Ok(legs)
    }
}
