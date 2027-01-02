// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/instruments/bond.cpp,
// ql/instruments/bonds/fixedratebond.cpp, ql/instruments/bonds/zerocouponbond.cpp,
// ql/instruments/bonds/floatingratebond.cpp,
// ql/pricingengines/bond/bondfunctions.cpp,
// ql/pricingengines/bond/discountingbondengine.cpp, ql/cashflows/cashflows.cpp,
// ql/cashflows/fixedratecoupon.cpp, ql/cashflows/floatingratecoupon.cpp,
// ql/interestrate.cpp, ql/termstructures/yield/zerospreadedtermstructure.hpp
// Copyright (C) 2004 Jeff Yu
// Copyright (C) 2004 M-Dimension Consulting Inc.
// Copyright (C) 2005, 2006, 2007, 2008, 2010 StatPro Italia srl
// Copyright (C) 2007, 2008, 2009 Ferdinando Ametrano
// Copyright (C) 2007 Chiara Fornarola
// Copyright (C) 2008 Simon Ibbotson
// Copyright (C) 2022 Oleg Kulkov
// Copyright (C) 2005, 2006, 2007 StatPro Italia srl
// Copyright (C) 2007, 2008, 2010 Ferdinando Ametrano
// Copyright (C) 2009 Piter Dias
// Copyright (C) 2005, 2008 StatPro Italia srl
// Copyright (C) 2007 Ferdinando Ametrano
// Copyright (C) 2009 Nathan Abbott
// Copyright (C) 2007, 2008, 2009, 2010 Ferdinando Ametrano
// Copyright (C) 2005, 2006, 2007, 2008, 2009 StatPro Italia srl
// Copyright (C) 2007 Giorgio Facchinetti
// Copyright (C) 2009 StatPro Italia srl
// Copyright (C) 2005, 2006 StatPro Italia srl
// Copyright (C) 2005 Charles Whitmore
// Copyright (C) 2007, 2008, 2009, 2010, 2011, 2012 Ferdinando Ametrano
// Copyright (C) 2008 Toyin Akin
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2003, 2004, 2007 StatPro Italia srl
// Copyright (C) 2007 Piter Dias
// Copyright (C) 2010 Ferdinando Ametrano
// Copyright (C) 2017 Joseph Jeisman
// Copyright (C) 2017 Fabrice Lecuyer
// Copyright (C) 2006, 2007 Cristina Duminuco
// Copyright (C) 2006 Ferdinando Ametrano
// Copyright (C) 2003, 2004 StatPro Italia srl
// Copyright (C) 2003 Nicolas Di Césaré
// Copyright (C) 2004 Ferdinando Ametrano
// Copyright (C) 2007, 2008 StatPro Italia srl
// The search for a yield or spread is an independent implementation.

use oxi_ito_math::{Real, SolverError, brent};
use oxi_ito_math::{exp, ln, powf};
use oxi_ito_time::{Calendar, Convention, Date, DayCount, Schedule, Tenor, TimeUnit};

use crate::curve::View;
use crate::engine::{DiscountingEngine, PricingEngine, clock, gradient};
use crate::error::finite;
use crate::plan::{Clock, FloatingRate, Interest};
use crate::swap::check_days;
use crate::{Error, Market, OvernightAccrual, RateIndex, Result};

/// How a yield turns into discount factors.
///
/// Numbers are compounding periods per year. Only [`Simple`](Self::Simple) and
/// the two mixed kinds use simple interest.
///
/// ```
/// use oxi_ito::{Bond, Compounding, Date, Schedule};
///
/// // A US Treasury between two coupons: simple interest up to the next one
/// let (start, end) = (Date::new(2024, 11, 15)?, Date::new(2034, 11, 15)?);
/// let schedule = Schedule::builder(start, end, "6M".parse()?).build()?;
/// let bond = Bond::fixed_rate(0.0425, schedule)?
///     .with_compounding(Compounding::SimpleThenPeriodic(2))?;
/// let price = bond.clean_price_at(0.041, Date::new(2026, 3, 17)?)?;
/// assert!((price - 101.075116).abs() < 1e-6);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Compounding {
    /// Simple interest in every coupon period.
    Simple,
    /// Compounding at every instant.
    Continuous,
    /// Compounding so many times a year.
    Periodic(u32),
    /// Simple interest up to the next coupon, then compounding, as the US
    /// Treasury prices its auctions. If the next payment is more than a period
    /// away, only the part beyond whole periods earns simple interest.
    SimpleThenPeriodic(u32),
    /// Compounding, then simple interest in the last coupon period.
    PeriodicThenSimple(u32),
}

impl Compounding {
    fn check(self) -> Result<Self> {
        match self {
            Self::Periodic(n) | Self::SimpleThenPeriodic(n) | Self::PeriodicThenSimple(n) => {
                check_frequency(n)?;
                Ok(self)
            }
            Self::Simple | Self::Continuous => Ok(self),
        }
    }
}

fn check_frequency(n: u32) -> Result<u32> {
    if (1..=365).contains(&n) {
        Ok(n)
    } else {
        Err(Error::invalid(format!(
            "compounding needs between 1 and 365 periods a year, got {n}"
        )))
    }
}

/// Compounding within one coupon period.
#[derive(Debug, Clone, Copy)]
enum Rule {
    Simple,
    Continuous,
    Periodic(f64),
    /// Simple interest for part of a period, then compounding for whole ones.
    SimpleStart(f64),
}

impl Rule {
    /// The rule for a period that may be the first or last one left.
    fn choose(compounding: Compounding, first: bool, last: bool) -> Self {
        match compounding {
            Compounding::Simple => Self::Simple,
            Compounding::Continuous => Self::Continuous,
            Compounding::SimpleThenPeriodic(n) if first => Self::SimpleStart(n.into()),
            Compounding::PeriodicThenSimple(_) if last => Self::Simple,
            Compounding::Periodic(n)
            | Compounding::SimpleThenPeriodic(n)
            | Compounding::PeriodicThenSimple(n) => Self::Periodic(n.into()),
        }
    }

    /// Discount factor over `t` years, with its first two derivatives.
    fn discount(self, rate: f64, t: f64) -> [f64; 3] {
        match self {
            Self::Simple => {
                let df = 1.0 / (1.0 + rate * t);
                [df, -t * df * df, 2.0 * t * t * df * df * df]
            }
            Self::Continuous => {
                let df = exp(-rate * t);
                [df, -t * df, t * t * df]
            }
            Self::Periodic(n) => {
                let growth = 1.0 + rate / n;
                let df = powf(growth, -n * t);
                let second = df * t * (n * t + 1.0) / (n * growth * growth);
                [df, -t * df / growth, second]
            }
            Self::SimpleStart(n) => {
                // Day counts can make a whole period slightly longer than its
                // share of a year, which is not a period more.
                let whole = (n * t - 0.05).floor().max(0.0) / n;
                let start = Self::Simple.discount(rate, t - whole);
                then(start, Self::Periodic(n).discount(rate, whole))
            }
        }
    }

    /// Yields must stay above this for discount factors to exist.
    fn floor(self, t: f64) -> f64 {
        match self {
            Self::Simple if t > 0.0 => -1.0 / t,
            // Simple interest runs for little more than one period at most.
            Self::SimpleStart(n) => -n / 1.05,
            Self::Periodic(n) => -n,
            _ => -10.0,
        }
    }
}

/// Multiplies discount factors given with their first two derivatives.
fn then([a0, a1, a2]: [f64; 3], [b0, b1, b2]: [f64; 3]) -> [f64; 3] {
    [
        a0 * b0,
        a1 * b0 + a0 * b1,
        a2 * b0 + 2.0 * a1 * b1 + a0 * b2,
    ]
}

/// Settings that every bond has.
#[derive(Debug, Clone, PartialEq)]
struct Terms {
    face: f64,
    redemption: f64,
    calendar: Calendar,
    convention: Convention,
    settlement_days: i32,
    issue_date: Option<Date>,
    ex_coupon: Option<(i32, Calendar)>,
    discount_curve: Option<String>,
    z_spread: ZSpread,
}

impl Default for Terms {
    fn default() -> Self {
        Self {
            face: 100.0,
            redemption: 100.0,
            calendar: Calendar::None,
            convention: Convention::Following,
            settlement_days: 1,
            issue_date: None,
            ex_coupon: None,
            discount_curve: None,
            z_spread: ZSpread::default(),
        }
    }
}

impl Terms {
    fn settlement_date(&self, trade_date: Date) -> Result<Date> {
        let usual = self
            .calendar
            .add_business_days(trade_date, self.settlement_days)?;
        Ok(self.issue_date.map_or(usual, |issue| usual.max(issue)))
    }

    fn coupons(&self, schedule: &Schedule) -> Result<Vec<Coupon>> {
        let periods = schedule.periods().zip(schedule.reference_periods()?);
        periods
            .map(|((start, end), reference)| {
                let pay = self.calendar.adjust(end, self.convention)?;
                let ex = match self.ex_coupon {
                    Some((days, calendar)) => Some(calendar.add_business_days(pay, -days)?),
                    None => None,
                };
                Ok(Coupon {
                    start,
                    end,
                    reference,
                    pay,
                    ex,
                })
            })
            .collect()
    }
}

/// The dates of one coupon.
#[derive(Debug, Clone, Copy)]
struct Coupon {
    start: Date,
    end: Date,
    /// The full coupon period it belongs to.
    reference: (Date, Date),
    pay: Date,
    /// First settlement date on which a buyer does not receive it.
    ex: Option<Date>,
}

impl Coupon {
    /// Whether whoever holds the bond on `date` receives this coupon.
    fn goes_to_holder(&self, date: Date) -> bool {
        self.pay > date && self.ex.is_none_or(|ex| ex > date)
    }

    fn years(&self, day_count: DayCount) -> Result<f64> {
        Ok(day_count.year_fraction_in(self.start, self.end, self.reference)?)
    }

    /// Years of interest that a buyer pays the seller for. Negative once the
    /// coupon goes to the seller.
    fn accrued(&self, settlement: Date, day_count: DayCount) -> Result<f64> {
        if settlement <= self.start || settlement > self.pay {
            return Ok(0.0);
        }
        let (from, to, sign) = if self.goes_to_holder(settlement) {
            (self.start, settlement.min(self.end), 1.0)
        } else {
            (settlement, settlement.max(self.end), -1.0)
        };
        Ok(sign * day_count.year_fraction_in(from, to, self.reference)?)
    }
}

/// A constant added to a curve's zero rates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct ZSpread {
    spread: f64,
    /// Compounding periods per year of the rates; `None` for continuous.
    frequency: Option<u32>,
}

impl ZSpread {
    fn new(spread: f64, frequency: Option<u32>) -> Result<Self> {
        Ok(Self {
            spread: finite("z_spread", spread)?,
            frequency: frequency.map(check_frequency).transpose()?,
        })
    }

    /// A curve's discount factor for time `t`, moved by the spread.
    fn apply<T: Real>(self, discount: T, t: f64) -> Result<T> {
        if self.spread == 0.0 || t <= 0.0 {
            return Ok(discount);
        }
        let Some(n) = self.frequency.map(f64::from) else {
            return Ok(discount * exp(-self.spread * t));
        };
        let growth = (-discount.ln() / (n * t)).exp() + self.spread / n;
        if growth.value() > 0.0 {
            Ok((growth.ln() * (-n * t)).exp())
        } else {
            Err(Error::invalid(format!(
                "a z-spread of {} is too low for this curve",
                self.spread
            )))
        }
    }
}

/// What a bond pays, per 100 of face value.
#[derive(Debug, Clone)]
enum Amount {
    Fixed(f64),
    /// A term rate plus a spread, for so many years.
    Term {
        rate: FloatingRate,
        spread: f64,
        years: f64,
    },
    /// Overnight interest scaled to the coupon's day count, plus a fixed amount.
    Overnight {
        interest: Interest,
        scale: f64,
        fixed: f64,
    },
}

impl Amount {
    fn value<T: Real>(&self, forecast: &View<T>) -> Result<T> {
        Ok(match self {
            Self::Fixed(amount) => T::from(*amount),
            Self::Term {
                rate,
                spread,
                years,
            } => (rate.value(forecast)? + *spread) * (100.0 * years),
            Self::Overnight {
                interest,
                scale,
                fixed,
            } => interest.value(forecast)? * (100.0 * scale) + *fixed,
        })
    }
}

#[derive(Debug, Clone)]
struct Payment {
    pay: f64,
    amount: Amount,
    /// Received by whoever holds the bond on the curve's reference date.
    held: bool,
    /// Received by a buyer on the settlement date.
    bought: bool,
}

/// A bond with all date arithmetic done, for one market.
#[derive(Debug, Clone)]
struct BondPlan {
    settlement: Date,
    settle: f64,
    payments: Vec<Payment>,
    accrued: Amount,
    z_spread: ZSpread,
}

impl BondPlan {
    /// `coupon` gives the amount of a coupon, and `accrued` the part accrued on
    /// the settlement date.
    fn new(
        terms: &Terms,
        coupons: &[Coupon],
        redemption_date: Date,
        as_of: Date,
        clock: Clock,
        coupon: impl Fn(usize) -> Result<Amount>,
        accrued: impl Fn(usize, Date) -> Result<Amount>,
    ) -> Result<Self> {
        let settlement = terms.settlement_date(as_of)?;
        let mut payments = Vec::with_capacity(coupons.len() + 1);
        for (i, c) in coupons.iter().enumerate() {
            let held = c.goes_to_holder(clock.reference);
            let bought = c.goes_to_holder(settlement);
            if held || bought {
                payments.push(Payment {
                    pay: clock.time(c.pay),
                    amount: coupon(i)?,
                    held,
                    bought,
                });
            }
        }
        if redemption_date > clock.reference {
            payments.push(Payment {
                pay: clock.time(redemption_date),
                amount: Amount::Fixed(terms.redemption),
                held: true,
                bought: redemption_date > settlement,
            });
        }
        let accrued = match coupons.iter().position(|c| c.pay > settlement) {
            Some(i) => accrued(i, settlement)?,
            None => Amount::Fixed(0.0),
        };
        Ok(Self {
            settlement,
            settle: clock.time(settlement),
            payments,
            accrued,
            z_spread: terms.z_spread,
        })
    }

    /// Value today of a face value of 100.
    fn npv<T: Real>(&self, forecast: &View<T>, discount: &View<T>) -> Result<T> {
        let mut npv = T::from(0.0);
        for p in self.payments.iter().filter(|p| p.held) {
            let factor = self.z_spread.apply(discount.discount(p.pay)?, p.pay)?;
            npv += p.amount.value(forecast)? * factor;
        }
        Ok(npv)
    }

    /// Payments to a buyer as (time, curve discount factor, amount).
    fn bought(&self, forecast: &View<f64>, discount: &View<f64>) -> Result<Vec<[f64; 3]>> {
        let payments = self.payments.iter().filter(|p| p.bought);
        payments
            .map(|p| Ok([p.pay, discount.discount(p.pay)?, p.amount.value(forecast)?]))
            .collect()
    }

    /// Value on the settlement date of the given payments.
    fn dirty_price(
        &self,
        payments: &[[f64; 3]],
        discount: &View<f64>,
        z_spread: ZSpread,
    ) -> Result<f64> {
        if payments.is_empty() {
            return Ok(0.0);
        }
        let mut sum = 0.0;
        for &[time, factor, amount] in payments {
            sum += amount * z_spread.apply(factor, time)?;
        }
        Ok(sum / z_spread.apply(discount.discount(self.settle)?, self.settle)?)
    }

    fn value(&self, face: f64, forecast: &View<f64>, discount: &View<f64>) -> Result<BondValue> {
        let payments = self.bought(forecast, discount)?;
        let dirty_price = self.dirty_price(&payments, discount, self.z_spread)?;
        let accrued = self.accrued.value(forecast)?;
        Ok(BondValue {
            settlement: self.settlement,
            npv: self.npv(forecast, discount)? * face / 100.0,
            clean_price: dirty_price - accrued,
            dirty_price,
            accrued,
        })
    }

    fn z_spread(
        &self,
        clean_price: f64,
        frequency: Option<u32>,
        forecast: &View<f64>,
        discount: &View<f64>,
    ) -> Result<f64> {
        let dirty = check_price(clean_price + self.accrued.value(forecast)?)?;
        let payments = self.bought(forecast, discount)?;
        if payments.is_empty() {
            return Err(matured(self.settlement));
        }
        let Some(n) = ZSpread::new(0.0, frequency)?.frequency.map(f64::from) else {
            let price = |spread| {
                let z_spread = ZSpread { spread, frequency };
                self.dirty_price(&payments, discount, z_spread)
            };
            return solve_decreasing("z-spread", price, dirty, -10.0);
        };
        // Growth in one compounding period, which spreads are added to.
        let growth = |t: f64, factor: f64| {
            if t > 0.0 {
                exp(-ln(factor) / (n * t))
            } else {
                f64::INFINITY
            }
        };
        let settled = discount.discount(self.settle)?;
        let start = growth(self.settle, settled);
        let growths: Vec<f64> = payments.iter().map(|p| growth(p[0], p[1])).collect();
        // Below the lowest zero rate less the compounding frequency, discount
        // factors do not exist.
        let lowest = growths.iter().fold(start, |low, &x| low.min(x));
        let floor = -n * lowest;
        let price = |spread: f64| {
            let moved = |t: f64, factor: f64, growth: f64| {
                if spread == 0.0 || t <= 0.0 {
                    factor
                } else {
                    powf(growth + spread / n, -n * t)
                }
            };
            let paid = payments.iter().zip(&growths);
            let sum: f64 = paid.map(|(p, &g)| p[2] * moved(p[0], p[1], g)).sum();
            Ok(sum / moved(self.settle, settled, start))
        };
        solve_decreasing("z-spread", price, dirty, floor)
    }
}

pub(crate) fn matured(settlement: Date) -> Error {
    Error::OutOfRange(format!("the bond makes no payments after {settlement}"))
}

pub(crate) fn check_price(dirty: f64) -> Result<f64> {
    if dirty.is_finite() && dirty > 0.0 {
        Ok(dirty)
    } else {
        Err(Error::invalid(format!(
            "a price including accrued interest must be positive, got {dirty}"
        )))
    }
}

/// Finds where a decreasing function takes a value, staying above `floor`.
pub(crate) fn solve_decreasing(
    what: &str,
    f: impl Fn(f64) -> Result<f64>,
    target: f64,
    floor: f64,
) -> Result<f64> {
    let fail =
        |e: String| Error::NoConvergence(format!("no {what} gives a price of {target}: {e}"));
    let (mut low, mut high) = (0.0, 0.1);
    for _ in 0..200 {
        if f(low)? >= target {
            break;
        }
        // Step down faster and faster, then ever closer to the floor.
        let next = if low == 0.0 { -0.05 } else { 2.0 * low };
        low = if next > floor {
            next
        } else {
            0.5 * (low + floor)
        };
    }
    for _ in 0..40 {
        if f(high)? <= target {
            break;
        }
        high *= 2.0;
    }
    brent(|x| Ok(f(x)? - target), low, high, 1e-14).map_err(|e| match e {
        SolverError::Function(e) => e,
        other => fail(other.to_string()),
    })
}

/// Builder methods shared by all bonds.
macro_rules! common_settings {
    () => {
        /// Sets the face value held. Prices are per 100 of face value, and the
        /// NPV is for all of it. 100 by default.
        pub fn with_face(mut self, face: f64) -> Result<Self> {
            self.terms.face = finite("face", face)?;
            Ok(self)
        }

        /// Sets what is repaid at maturity per 100 of face value.
        pub fn with_redemption(mut self, redemption: f64) -> Result<Self> {
            self.terms.redemption = finite("redemption", redemption)?;
            Ok(self)
        }

        /// Sets the business days for settlement and payments, and how a payment
        /// due on another day moves. By default every day is a business day.
        /// Interest does not change with the payment date.
        pub fn with_calendar(mut self, calendar: Calendar, convention: Convention) -> Self {
            self.terms.calendar = calendar;
            self.terms.convention = convention;
            self
        }

        /// Sets the business days from trade to settlement. One by default, as for
        /// US, UK, Canadian and Japanese government bonds.
        pub fn with_settlement_days(mut self, days: i32) -> Result<Self> {
            self.terms.settlement_days = check_days("settlement_days", days)?;
            Ok(self)
        }

        /// Sets the first possible settlement date.
        pub fn with_issue_date(mut self, date: Date) -> Self {
            self.terms.issue_date = Some(date);
            self
        }

        /// Pays a coupon to the seller if the bond settles within this many
        /// business days before the payment date: 6 for UK gilts. With [`Calendar::None`] the
        /// days are calendar days.
        ///
        /// Accrued interest is negative in that time.
        pub fn with_ex_coupon(mut self, days: i32, calendar: Calendar) -> Result<Self> {
            let days = check_days("ex-coupon days", days)?;
            self.terms.ex_coupon = (days > 0).then_some((days, calendar));
            Ok(self)
        }

        /// Discounts on a named curve of the market.
        pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
            self.terms.discount_curve = Some(name.into());
            self
        }

        /// Adds a constant to the zero rates of the discount curve. They are
        /// compounded `frequency` times a year, or continuously if `None`.
        pub fn with_z_spread(mut self, spread: f64, frequency: Option<u32>) -> Result<Self> {
            self.terms.z_spread = ZSpread::new(spread, frequency)?;
            Ok(self)
        }

        /// The face value held.
        pub fn face(&self) -> f64 {
            self.terms.face
        }

        /// The date on which a trade settles.
        pub fn settlement_date(&self, trade_date: Date) -> Result<Date> {
            self.terms.settlement_date(trade_date)
        }

        /// Values the bond on its discount curve, with the [`DiscountingEngine`].
        pub fn price(&self, market: &Market) -> Result<BondValue> {
            DiscountingEngine.price(self, market)
        }

        /// The constant to add to the discount curve's zero rates to reach a
        /// clean price.
        ///
        /// `frequency` is as in [`with_z_spread`](Self::with_z_spread). A spread
        /// already set there is ignored.
        pub fn z_spread(
            &self,
            market: &Market,
            clean_price: f64,
            frequency: Option<u32>,
        ) -> Result<f64> {
            let [forecast, discount] = self.curves()?;
            let forecast = View::Constant(market.curve(forecast)?);
            let discount = View::Constant(market.curve(discount)?);
            let plan = self.plan(market)?;
            plan.z_spread(clean_price, frequency, &forecast, &discount)
        }

        /// Exact derivatives of the NPV with respect to each quote of a curve,
        /// per unit of quote and in quote order. Any z-spread stays as it is.
        pub fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
            let plan = self.plan(market)?;
            gradient(market, curve, self.curves()?, |[forecast, discount]| {
                Ok(plan.npv(forecast, discount)? * (self.terms.face / 100.0))
            })
        }
    };
}

/// A bond with fixed coupons, or none.
///
/// Prices are per 100 of face value. Methods ending in `_at` convert between
/// price and yield, and need no market. [`price`](Self::price) discounts on a
/// curve of a [`Market`].
///
/// ```
/// use oxi_ito::{Bond, Calendar, Convention, Date, Schedule};
///
/// // A gilt. Trades that settle in the six business days before a coupon is
/// // paid do not include it.
/// let (start, end) = (Date::new(2025, 6, 7)?, Date::new(2035, 12, 7)?);
/// let schedule = Schedule::builder(start, end, "6M".parse()?).build()?;
/// let gilt = Bond::fixed_rate(0.0475, schedule)?
///     .with_calendar(Calendar::Uk, Convention::Following)
///     .with_ex_coupon(6, Calendar::Uk)?;
///
/// let settlement = gilt.settlement_date(Date::new(2026, 3, 16)?)?;
/// let gilt_yield = gilt.yield_at(101.5, settlement)?;
/// assert!((gilt.clean_price_at(gilt_yield, settlement)? - 101.5).abs() < 1e-10);
/// println!("{}", gilt.risk_at(gilt_yield, settlement)?.modified_duration);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Bond {
    /// `None` for a zero-coupon bond.
    schedule: Option<Schedule>,
    maturity: Date,
    /// Rate of each period. The last one also applies to the periods after it.
    rates: Vec<f64>,
    day_count: DayCount,
    compounding: Option<Compounding>,
    yield_day_count: Option<DayCount>,
    yield_to_payment_dates: bool,
    terms: Terms,
}

impl Bond {
    /// A bond paying a fixed rate over the periods of a schedule.
    ///
    /// Interest accrues on `ACT/ACT ISMA`, under which every full period pays the
    /// same.
    pub fn fixed_rate(rate: f64, schedule: Schedule) -> Result<Self> {
        Self::step_up(vec![rate], schedule)
    }

    /// A bond with a rate for each period. The last rate also applies to any
    /// periods left over.
    pub fn step_up(rates: Vec<f64>, schedule: Schedule) -> Result<Self> {
        let periods = schedule.regular().len();
        if rates.is_empty() || rates.len() > periods {
            return Err(Error::invalid(format!(
                "a bond with {periods} periods needs between 1 and {periods} rates, got {}",
                rates.len()
            )));
        }
        for &rate in &rates {
            finite("coupon rate", rate)?;
        }
        let maturity = schedule.dates()[periods];
        Ok(Self::new(Some(schedule), maturity, rates))
    }

    /// A bond that pays only at maturity.
    pub fn zero_coupon(maturity: Date) -> Self {
        Self::new(None, maturity, vec![0.0])
    }

    fn new(schedule: Option<Schedule>, maturity: Date, rates: Vec<f64>) -> Self {
        Self {
            schedule,
            maturity,
            rates,
            day_count: DayCount::ActualActualIsma,
            compounding: None,
            yield_day_count: None,
            yield_to_payment_dates: false,
            terms: Terms::default(),
        }
    }

    common_settings!();

    /// Sets the day count of the coupons, and of yields unless
    /// [`with_yield_day_count`](Self::with_yield_day_count) sets another.
    pub fn with_day_count(mut self, day_count: DayCount) -> Self {
        self.day_count = day_count;
        self
    }

    /// Sets how yields compound. By default they compound with each coupon, or
    /// once a year without coupons.
    pub fn with_compounding(mut self, compounding: Compounding) -> Result<Self> {
        self.compounding = Some(compounding.check()?);
        Ok(self)
    }

    /// Sets the day count used to discount at a yield.
    pub fn with_yield_day_count(mut self, day_count: DayCount) -> Self {
        self.yield_day_count = Some(day_count);
        self
    }

    /// Counts the time in yields to the days on which payments are made. The
    /// default is the scheduled dates, as in market quotes, even if they are
    /// holidays.
    pub fn with_yield_to_payment_dates(mut self) -> Self {
        self.yield_to_payment_dates = true;
        self
    }

    /// The coupon periods, or `None` for a zero-coupon bond.
    pub fn schedule(&self) -> Option<&Schedule> {
        self.schedule.as_ref()
    }

    /// Scheduled date of the last payment.
    pub fn maturity(&self) -> Date {
        self.maturity
    }

    /// Rates as given, one per period from the first. The last one also applies
    /// to the periods after it. Zero for a zero-coupon bond.
    pub fn rates(&self) -> &[f64] {
        &self.rates
    }

    /// Day count of the coupons.
    pub fn day_count(&self) -> DayCount {
        self.day_count
    }

    /// Name of the curve used for discounting, if set.
    pub fn discount_curve(&self) -> Option<&str> {
        self.terms.discount_curve.as_deref()
    }

    /// Coupons per year, or 1 without coupons. `None` if periods are not a
    /// regular part of a year.
    pub fn frequency(&self) -> Option<u32> {
        let Some(schedule) = &self.schedule else {
            return Some(1);
        };
        let step = schedule.step()?;
        let months = match step.unit() {
            TimeUnit::Months => u32::try_from(step.count()).ok()?,
            TimeUnit::Years if step.count() == 1 => 12,
            _ => return None,
        };
        (12 % months == 0).then(|| 12 / months)
    }

    /// Interest accrued on a settlement date, per 100 of face value. A buyer pays
    /// it on top of the clean price. It is negative if the seller keeps the next
    /// coupon, and zero after maturity.
    pub fn accrued(&self, settlement: Date) -> Result<f64> {
        let coupons = self.coupons()?;
        match coupons.iter().position(|c| c.pay > settlement) {
            Some(i) => self.accrued_on(&coupons, i, settlement),
            None => Ok(0.0),
        }
    }

    /// Clean price at a yield.
    pub fn clean_price_at(&self, bond_yield: f64, settlement: Date) -> Result<f64> {
        let flows = self.flows(settlement)?;
        let sums = flows.discounted(finite("yield", bond_yield)?)?;
        Ok(sums.price - self.accrued(settlement)?)
    }

    /// Yield at a clean price.
    pub fn yield_at(&self, clean_price: f64, settlement: Date) -> Result<f64> {
        let flows = self.flows(settlement)?;
        let dirty = check_price(clean_price + self.accrued(settlement)?)?;
        let price = |y| Ok(flows.discounted(y)?.price);
        solve_decreasing("yield", price, dirty, flows.floor())
    }

    /// Durations and convexity at a yield.
    pub fn risk_at(&self, bond_yield: f64, settlement: Date) -> Result<BondRisk> {
        let flows = self.flows(settlement)?;
        let sums = flows.discounted(finite("yield", bond_yield)?)?;
        let shift = 1e-4;
        let change = shift * sums.slope + 0.5 * shift * shift * sums.curvature;
        Ok(BondRisk {
            modified_duration: -sums.slope / sums.price,
            macaulay_duration: sums.weighted_time / sums.price,
            convexity: sums.curvature / sums.price,
            basis_point_value: change * self.terms.face / 100.0,
        })
    }

    fn coupons(&self) -> Result<Vec<Coupon>> {
        match &self.schedule {
            Some(schedule) => self.terms.coupons(schedule),
            None => Ok(Vec::new()),
        }
    }

    fn redemption_date(&self) -> Result<Date> {
        Ok(self
            .terms
            .calendar
            .adjust(self.maturity, self.terms.convention)?)
    }

    fn rate(&self, period: usize) -> f64 {
        self.rates[period.min(self.rates.len() - 1)]
    }

    fn accrued_on(&self, coupons: &[Coupon], i: usize, settlement: Date) -> Result<f64> {
        let years = coupons[i].accrued(settlement, self.day_count)?;
        Ok(100.0 * self.rate(i) * years)
    }

    /// Payments left on a settlement date, and the time from each to the next.
    fn flows(&self, settlement: Date) -> Result<Flows> {
        let compounding = self
            .compounding
            .or(self.frequency().map(Compounding::Periodic));
        let compounding = compounding.ok_or_else(|| {
            Error::invalid(
                "coupon periods are not a regular part of a year; choose how the yield compounds",
            )
        })?;
        let day_count = self.yield_day_count.unwrap_or(self.day_count);
        let redemption_date = self.redemption_date()?;
        if redemption_date <= settlement {
            return Err(matured(settlement));
        }
        let mut last = settlement;
        let mut flows = Vec::new();
        for (i, c) in self.coupons()?.iter().enumerate() {
            if c.pay <= settlement {
                continue;
            }
            // A scheduled date can have passed when the payment has not.
            let scheduled = if self.yield_to_payment_dates {
                c.pay
            } else {
                c.end
            };
            let date = scheduled.max(last);
            let years = |to| day_count.year_fraction_in(c.start, to, c.reference);
            let mut amount = 0.0;
            if c.goes_to_holder(settlement) {
                amount = 100.0 * self.rate(i) * c.years(self.day_count)?;
            }
            flows.push((years(date)? - years(last)?, amount));
            last = date;
        }
        match flows.last_mut() {
            Some((_, amount)) => *amount += self.terms.redemption,
            None => {
                let date = if self.yield_to_payment_dates {
                    redemption_date
                } else {
                    self.maturity.max(last)
                };
                // Without coupons, periods are counted back from maturity.
                let months = match compounding {
                    Compounding::Periodic(n)
                    | Compounding::SimpleThenPeriodic(n)
                    | Compounding::PeriodicThenSimple(n)
                        if 12 % n == 0 =>
                    {
                        12 / n as i32
                    }
                    _ => 12,
                };
                let start = date.add_tenor(Tenor::new(-months, TimeUnit::Months))?;
                let years = day_count.year_fraction_in(settlement, date, (start, date))?;
                flows.push((years, self.terms.redemption));
            }
        }
        Ok(Flows { compounding, flows })
    }

    /// What whoever holds the bond on a date will still receive, per 100 of face value.
    pub(crate) fn held_on(&self, date: Date) -> Result<Vec<(Date, f64)>> {
        let mut paid = Vec::new();
        for (i, c) in self.coupons()?.iter().enumerate() {
            if c.goes_to_holder(date) {
                paid.push((c.pay, 100.0 * self.rate(i) * c.years(self.day_count)?));
            }
        }
        let redemption_date = self.redemption_date()?;
        if redemption_date > date {
            paid.push((redemption_date, self.terms.redemption));
        }
        Ok(paid)
    }

    /// The business day on which something due on a date is paid.
    pub(crate) fn payment_date(&self, date: Date) -> Result<Date> {
        Ok(self.terms.calendar.adjust(date, self.terms.convention)?)
    }

    /// A discount factor of a curve for time `t`, with the spread of the bond.
    pub(crate) fn spread_over<T: Real>(&self, discount: T, t: f64) -> Result<T> {
        self.terms.z_spread.apply(discount, t)
    }

    /// Spreads must stay above this for discount factors to exist.
    pub(crate) fn lowest_spread(&self, market: &Market, frequency: Option<u32>) -> Result<f64> {
        let Some(n) = frequency.map(f64::from) else {
            return Ok(-10.0);
        };
        let curve = market.curve(self.curves()?[1])?;
        let mut lowest = f64::INFINITY;
        for (date, _) in self.held_on(curve.reference())? {
            let time = curve.time(date);
            lowest = lowest.min(exp(-ln(curve.discount_at(time)?) / (n * time)));
        }
        Ok(-n * lowest)
    }

    pub(crate) fn curves(&self) -> Result<[&str; 2]> {
        let name = self.discount_curve().ok_or_else(|| {
            Error::invalid("the bond has no discount curve; name one with with_discount_curve")
        })?;
        Ok([name, name])
    }

    fn plan(&self, market: &Market) -> Result<BondPlan> {
        let clock = clock(market.curve(self.curves()?[1])?);
        let coupons = self.coupons()?;
        let amount = |i: usize| {
            let years = coupons[i].years(self.day_count)?;
            Ok(Amount::Fixed(100.0 * self.rate(i) * years))
        };
        let accrued = |i, date| Ok(Amount::Fixed(self.accrued_on(&coupons, i, date)?));
        let redemption = self.redemption_date()?;
        let as_of = market.as_of();
        BondPlan::new(
            &self.terms,
            &coupons,
            redemption,
            as_of,
            clock,
            amount,
            accrued,
        )
    }
}

/// Payments per 100 of face value, each with the years since the one before.
struct Flows {
    compounding: Compounding,
    flows: Vec<(f64, f64)>,
}

/// Sums over discounted payments.
struct Sums {
    price: f64,
    /// First and second derivatives of the price by the yield.
    slope: f64,
    curvature: f64,
    /// Payment times weighted by value.
    weighted_time: f64,
}

impl Flows {
    fn rules(&self) -> impl Iterator<Item = (Rule, f64, f64)> {
        let last = self.flows.len() - 1;
        let flows = self.flows.iter().enumerate();
        flows.map(move |(i, &(years, amount))| {
            let rule = Rule::choose(self.compounding, i == 0, i == last);
            (rule, years, amount)
        })
    }

    fn floor(&self) -> f64 {
        let floors = self.rules().map(|(rule, years, _)| rule.floor(years));
        floors.fold(f64::NEG_INFINITY, f64::max)
    }

    fn discounted(&self, bond_yield: f64) -> Result<Sums> {
        let floor = self.floor();
        if bond_yield <= floor {
            return Err(Error::invalid(format!(
                "a yield of {bond_yield} is too low; it must be above {floor}"
            )));
        }
        let mut sums = Sums {
            price: 0.0,
            slope: 0.0,
            curvature: 0.0,
            weighted_time: 0.0,
        };
        let mut discount = [1.0, 0.0, 0.0];
        let mut time = 0.0;
        for (rule, years, amount) in self.rules() {
            discount = then(discount, rule.discount(bond_yield, years));
            let [d0, d1, d2] = discount;
            time += years;
            sums.price += amount * d0;
            sums.slope += amount * d1;
            sums.curvature += amount * d2;
            sums.weighted_time += amount * d0 * time;
        }
        Ok(sums)
    }
}

/// How a bond's price reacts to its yield.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct BondRisk {
    /// Relative fall in the dirty price per unit of yield.
    pub modified_duration: f64,
    /// Average time to payment, weighted by present value.
    pub macaulay_duration: f64,
    /// Second derivative of the dirty price by the yield, over the price.
    pub convexity: f64,
    /// Change in the value of the face held for a yield one basis point higher.
    pub basis_point_value: f64,
}

/// The value of a bond. Prices are per 100 of face value.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct BondValue {
    /// When a trade made on the market date settles. Prices are for that day.
    pub settlement: Date,
    /// Value on the curve's reference date of all payments to today's holder of
    /// the bond, for the face value held.
    pub npv: f64,
    /// Price without accrued interest, as quoted.
    pub clean_price: f64,
    /// Price including accrued interest, as paid.
    pub dirty_price: f64,
    /// Interest accrued on the settlement date.
    pub accrued: f64,
}

/// Prices are zero once the last payment is made.
///
/// QuantLib counterpart: `DiscountingBondEngine`.
impl PricingEngine<Bond> for DiscountingEngine {
    type Output = BondValue;

    fn price(&self, bond: &Bond, market: &Market) -> Result<BondValue> {
        let curve = View::Constant(market.curve(bond.curves()?[1])?);
        bond.plan(market)?.value(bond.terms.face, &curve, &curve)
    }
}

/// A bond whose coupons follow a published rate.
///
/// Term rates are fixed before each period. Overnight rates are averaged over it,
/// as [`OvernightAccrual`] describes. Coupons have no floor, so they can be
/// negative.
///
/// ```
/// use oxi_ito::{Date, FloatingRateBond, Market, OvernightAccrual, OvernightIndex::Sofr, Schedule};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today).with_ois_curve(Sofr, &[("1Y", 0.0365), ("5Y", 0.0358)])?;
/// let (start, end) = (Date::new(2026, 4, 1)?, Date::new(2029, 4, 1)?);
/// let schedule = Schedule::builder(start, end, "3M".parse()?).build()?;
/// let bond = FloatingRateBond::new(Sofr, schedule)?
///     .with_spread(0.005)?
///     .with_accrual(OvernightAccrual::compounded().with_lookback(5)?)?
///     .with_issue_date(start);
///
/// let price = bond.price(&market)?.clean_price;
/// assert!(price > 101.0); // the spread is worth something without credit risk
/// let spread = bond.z_spread(&market, 100.0, None)?;
/// assert!((spread - 0.005).abs() < 1e-4);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct FloatingRateBond {
    index: RateIndex,
    schedule: Schedule,
    spread: f64,
    day_count: DayCount,
    accrual: OvernightAccrual,
    terms: Terms,
}

impl FloatingRateBond {
    /// A bond paying an index over the periods of a schedule.
    ///
    /// Defaults: no spread, the index's own day count and curve, and daily
    /// compounding of overnight rates.
    pub fn new(index: impl Into<RateIndex>, schedule: Schedule) -> Result<Self> {
        let index = index.into();
        Ok(Self {
            index,
            schedule,
            spread: 0.0,
            day_count: index.day_count(),
            accrual: OvernightAccrual::default(),
            terms: Terms::default(),
        })
    }

    common_settings!();

    /// Adds a spread to the index.
    pub fn with_spread(mut self, spread: f64) -> Result<Self> {
        self.spread = finite("spread", spread)?;
        Ok(self)
    }

    /// Sets the day count of the coupons.
    pub fn with_day_count(mut self, day_count: DayCount) -> Self {
        self.day_count = day_count;
        self
    }

    /// Sets how overnight rates are averaged.
    pub fn with_accrual(mut self, accrual: OvernightAccrual) -> Result<Self> {
        if let RateIndex::Term(index) = self.index {
            return Err(Error::invalid(format!(
                "{index} is fixed once per period, so there is nothing to average"
            )));
        }
        self.accrual = accrual;
        Ok(self)
    }

    /// The index.
    pub fn index(&self) -> RateIndex {
        self.index
    }

    /// The coupon periods.
    pub fn schedule(&self) -> &Schedule {
        &self.schedule
    }

    /// The spread over the index.
    pub fn spread(&self) -> f64 {
        self.spread
    }

    /// Day count of the coupons.
    pub fn day_count(&self) -> DayCount {
        self.day_count
    }

    /// How overnight rates are averaged.
    pub fn accrual(&self) -> OvernightAccrual {
        self.accrual
    }

    /// Name of the curve used for discounting: the index's own by default.
    pub fn discount_curve(&self) -> &str {
        let name = self.terms.discount_curve.as_deref();
        name.unwrap_or(self.index.name())
    }

    fn curves(&self) -> Result<[&str; 2]> {
        Ok([self.index.name(), self.discount_curve()])
    }

    fn plan(&self, market: &Market) -> Result<BondPlan> {
        let forecast = clock(market.curve(self.index.name())?);
        let discount = clock(market.curve(self.discount_curve())?);
        let (as_of, fixings) = (market.as_of(), market.fixings(self.index));
        let coupons = self.terms.coupons(&self.schedule)?;
        // Interest of a period for the years given, at the average rate of the
        // days before `until`.
        let amount = |c: &Coupon, until: Date, years: f64| {
            Ok(match self.index {
                RateIndex::Term(_) => Amount::Term {
                    rate: FloatingRate::new(self.index, c.start, as_of, fixings, forecast)?,
                    spread: self.spread,
                    years,
                },
                RateIndex::Overnight(index) => {
                    let dates = (c.start, c.end, until);
                    let (interest, observed) =
                        Interest::single(index, dates, self.accrual, as_of, fixings, forecast)?;
                    Amount::Overnight {
                        interest,
                        scale: years / observed,
                        fixed: 100.0 * self.spread * years,
                    }
                }
            })
        };
        let coupon = |i: usize| {
            amount(
                &coupons[i],
                coupons[i].end,
                coupons[i].years(self.day_count)?,
            )
        };
        let accrued = |i: usize, date: Date| {
            let c = &coupons[i];
            if date <= c.start {
                return Ok(Amount::Fixed(0.0));
            }
            amount(c, date.min(c.end), c.accrued(date, self.day_count)?)
        };
        let redemption = match coupons.last() {
            Some(c) => c.pay,
            None => return Err(Error::invalid("empty schedule")),
        };
        BondPlan::new(
            &self.terms,
            &coupons,
            redemption,
            as_of,
            discount,
            coupon,
            accrued,
        )
    }
}

/// QuantLib counterpart: `DiscountingBondEngine` on a `FloatingRateBond` with
/// indexed coupons, or on a `Bond` made from an `OvernightLeg`.
impl PricingEngine<FloatingRateBond> for DiscountingEngine {
    type Output = BondValue;

    fn price(&self, bond: &FloatingRateBond, market: &Market) -> Result<BondValue> {
        let forecast = View::Constant(market.curve(bond.index.name())?);
        let discount = View::Constant(market.curve(bond.discount_curve())?);
        bond.plan(market)?
            .value(bond.terms.face, &forecast, &discount)
    }
}
