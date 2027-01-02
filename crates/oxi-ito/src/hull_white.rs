// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/models/shortrate/onefactormodels/hullwhite.cpp,
// ql/pricingengines/swaption/gaussian1djamshidianswaptionengine.cpp
// Copyright (C) 2001, 2002, 2003 Sadruddin Rejeb
// Copyright (C) 2006 Chiara Fornarola
// Copyright (C) 2007 StatPro Italia srl
// Copyright (C) 2013 Peter Caspers
// Copyright (C) 2026 Kyrylo Protsenko
// Swaptions, overnight rates, futures and volatilities that change over time follow M. Henrard:
// "Explicit bond option and swaption formula in Heath-Jarrow-Morton one factor model" (2003),
// "Overnight indexed swaps and floored compounded instrument in HJM one-factor model" (2004) and
// "Eurodollar futures and options: convexity adjustment in HJM one-factor model" (2005).

//! The Hull-White model of interest rates, with closed forms.

use oxi_ito_math::{Dual, Real, exp, exp_m1};
use oxi_ito_time::{Date, DayCount};

use crate::bootstrap::WIDTH;
use crate::cap_floor::{Caplet, Plan, Rate};
use crate::curve::View;
use crate::engine::{PricingEngine, clock, gradient};
use crate::error::finite;
use crate::exponentials::{Claim, Flow};
use crate::heston::fading;
use crate::hull_white_early::Early;
use crate::money_market::FutureRate;
use crate::plan::{Clock, FloatingRate, SwapPlan};
use crate::term_swap::TermPlan;
use crate::{
    Averaging, BermudanSwaption, CallableBond, CallableBondValue, CapFloor, Error, Market,
    OptionKind, RateFuture, RateSwap, Result, Side, Swaption, SwaptionSettlement,
};

/// The clock of the model, which no curve changes.
const YEARS: DayCount = DayCount::Actual365Fixed;

/// The Hull-White model with one factor, which moves all interest rates together.
///
/// # Model
///
/// The short rate $r$, at which money grows overnight, returns to where the curve expects it:
///
/// $$ r_t = f(t) + x_t + \ldots, \quad dx_t = -a\\,x_t\\,dt + \sigma(t)\\,dW_t $$
///
/// where $f$ is the forward rate of the curve, $a$ the speed of reversion and $\sigma$ the
/// volatility, which can change on given dates. The dots stand for a small term without randomness, which
/// makes the model return every discount factor of the curve exactly. Rates are normally
/// distributed, so they can be negative.
///
/// A higher reversion makes rates far ahead move less than those close by. Zero moves all by the
/// same amount, and a negative one moves those far ahead more.
///
/// The model moves the curve on which an option is discounted. If rates are forecast on another
/// curve, the spread between both does not change.
///
/// # Assumptions
///
/// - One number moves all rates, so the model cannot fit every swaption at once. Fit it to those
///   that matter for a trade, with a [`HullWhiteCalibration`](crate::HullWhiteCalibration).
/// - The model has no smile of its own: its normal volatilities hardly change with the strike.
/// - Time is measured in ACT/365F from the date of the market.
/// - A payment that is made some days after its period keeps the value that it has on the curves,
///   as for swaps. The adjustment that the model implies is left out. For two days and a volatility of
///   0.01, it is below 0.06 basis points of a rate ten years ahead.
/// - Averages without compounding, and overnight rates that are not observed on their own days,
///   are treated as if time passed evenly. That changes values by about one part in 10,000.
///
/// # Method
///
/// Closed form. What a swaption pays is a sum of payments that all depend on one normal variable.
/// The rate at which it is at the money is found first, and each payment then has a formula like
/// that of Black. An option on the rate of one period is the case with two payments.
///
/// A [`BermudanSwaption`] and a [`CallableBond`] have no closed form. They are valued from the last
/// date backwards: what is best is found for each value of the normal variable, and its average on
/// the date before is an integral by Gauss-Legendre quadrature, split where the best choice changes.
/// Its error is about 1e-14 of the notional, so Greeks are smooth. Time rises with the number of
/// dates, and faster if they are close together: nine dates take a few milliseconds, a hundred
/// less than 0.1 seconds, and every business day of eight years a few seconds.
///
/// # References
///
/// Hull and White (1990), "Pricing interest-rate-derivative securities". Jamshidian (1989), "An
/// exact bond option formula". Henrard (2003), "Explicit bond option and swaption formula in
/// Heath-Jarrow-Morton one factor model". Andricopoulos, Widdicks, Duck and Newton (2003),
/// "Universal option valuation using quadrature methods".
///
/// # QuantLib counterpart
///
/// `HullWhite` with `JamshidianSwaptionEngine` and `AnalyticCapFloorEngine`, which need one curve
/// and payments without delay, and `Gsr` with `Gaussian1dSwaptionEngine` for volatilities that change over
/// time. For several dates also `FdHullWhiteSwaptionEngine` and `TreeCallableFixedRateBondEngine`.
///
/// # Tolerance
///
/// Options on bonds match QuantLib 1.44.1 within 1e-14. Swaptions match Jamshidian's formula within
/// 1e-12 of the notional, and `JamshidianSwaptionEngine` within 1e-8, because its solver stops early.
/// Bermudan swaptions match `Gaussian1dSwaptionEngine` within 4e-6, and callable bonds the tree
/// within 0.0035 per 100, which are the errors of those.
///
/// # Example
///
/// ```
/// use oxi_ito::{Date, HullWhite, Market, OvernightIndex::Estr, Swaption};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today).with_ois_curve(Estr, &[("1Y", 0.0201), ("20Y", 0.0262)])?;
/// let model = HullWhite::new(0.03, 0.009)?;
///
/// // The right to pay 2.5% for ten years, starting in five.
/// let swaption = Swaption::from_tenors(Estr, today, "5Y".parse()?, "10Y".parse()?)?
///     .with_fixed_rate(0.025)?
///     .with_notional(1e6)?;
/// let value = model.price(&swaption, &market)?;
/// assert!(value.npv > 0.0 && value.vega > 0.0);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct HullWhite {
    reversion: f64,
    /// Dates on which volatility changes, one fewer than volatilities.
    changes: Vec<Date>,
    volatilities: Vec<f64>,
}

impl HullWhite {
    /// A model whose volatility never changes. 0.01 is 100 basis points in a year.
    pub fn new(reversion: f64, volatility: f64) -> Result<Self> {
        Self::checked(reversion, Vec::new(), vec![volatility])
    }

    /// A model whose volatility changes over time. Each applies until its date, and the last one
    /// also after it.
    ///
    /// ```
    /// use oxi_ito::{Date, HullWhite};
    ///
    /// let (soon, later) = (Date::new(2027, 3, 16)?, Date::new(2031, 3, 17)?);
    /// let model = HullWhite::by_date(0.03, &[(soon, 0.011), (later, 0.008)])?;
    /// assert_eq!(model.volatility(Date::new(2040, 1, 2)?), 0.008);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn by_date(reversion: f64, volatilities: &[(Date, f64)]) -> Result<Self> {
        let Some((_, before)) = volatilities.split_last() else {
            return Err(Error::invalid("a model needs at least one volatility"));
        };
        if let Some(w) = volatilities.windows(2).find(|w| w[0].0 >= w[1].0) {
            return Err(Error::invalid(format!(
                "dates of volatilities must rise, got {} and then {}",
                w[0].0, w[1].0
            )));
        }
        let changes = before.iter().map(|v| v.0).collect();
        Self::checked(
            reversion,
            changes,
            volatilities.iter().map(|v| v.1).collect(),
        )
    }

    pub(crate) fn checked(
        reversion: f64,
        changes: Vec<Date>,
        volatilities: Vec<f64>,
    ) -> Result<Self> {
        finite("reversion", reversion)?;
        for &v in &volatilities {
            if finite("volatility", v)? < 0.0 {
                return Err(Error::invalid(format!(
                    "a volatility cannot be negative, got {v}"
                )));
            }
        }
        Ok(Self {
            reversion,
            changes,
            volatilities,
        })
    }

    /// Speed at which rates return to where the curve expects them. 0.03 halves a move in about
    /// 23 years.
    pub fn reversion(&self) -> f64 {
        self.reversion
    }

    /// The volatilities, one after another.
    pub fn volatilities(&self) -> &[f64] {
        &self.volatilities
    }

    /// Dates on which one volatility ends and the next one starts.
    pub fn changes(&self) -> &[Date] {
        &self.changes
    }

    /// The volatility of the short rate on a date.
    pub fn volatility(&self, date: Date) -> f64 {
        self.volatilities[self.changes.partition_point(|&change| change <= date)]
    }

    /// Standard deviation of the short rate on a date, seen from an earlier one.
    pub fn rate_deviation(&self, from: Date, date: Date) -> f64 {
        let clock = self.clock(from, 0.0, self.reversion);
        self.variance(&clock.decays(YEARS.year_fraction(from, date)))
            .sqrt()
    }

    /// The discount factor from `date` to `maturity` that a market will have on `date`, if the short
    /// rate is then `above` its forward rate of today.
    pub fn future_discount(
        &self,
        market: &Market,
        curve: &str,
        (date, maturity): (Date, Date),
        above: f64,
    ) -> Result<f64> {
        self.check_order(market, date, maturity)?;
        let curve = market.curve(curve)?;
        let clock = self.clock(market.as_of(), 0.0, self.reversion);
        let (from, to) = (clock.date(date), clock.date(maturity));
        let reach = clock.reach(to - from);
        let variance = self.variance(&clock.decays(from));
        let forward = curve.discount(maturity)? / curve.discount(date)?;
        Ok(forward * exp(-reach * (finite("above", above)? + 0.5 * reach * variance)))
    }

    /// The value of an option on a bond that pays 1 on `maturity` and nothing before. It can be bought
    /// or sold for `strike` on `expiry`.
    ///
    /// ```
    /// use oxi_ito::{Date, DayCount, DiscountCurve, HullWhite, Market, OptionKind::Call};
    ///
    /// let today = Date::new(2026, 3, 16)?;
    /// let curve = DiscountCurve::flat(today, 0.03, DayCount::Actual365Fixed)?;
    /// let market = Market::new(today).with_curve("USD", curve);
    /// let dates = (Date::new(2028, 3, 16)?, Date::new(2033, 3, 16)?);
    /// let value = HullWhite::new(0.03, 0.01)?.bond_option(&market, "USD", Call, 0.86, dates)?;
    /// assert!(value > 0.02 && value < 0.03);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn bond_option(
        &self,
        market: &Market,
        curve: &str,
        kind: OptionKind,
        strike: f64,
        (expiry, maturity): (Date, Date),
    ) -> Result<f64> {
        self.check_order(market, expiry, maturity)?;
        finite("strike", strike)?;
        let curve = market.curve(curve)?;
        let clock = self.clock(market.as_of(), 0.0, self.reversion);
        let (from, to) = (clock.date(expiry), clock.date(maturity));
        let sign = match kind {
            OptionKind::Call => 1.0,
            OptionKind::Put => -1.0,
        };
        let bond = sign * curve.discount(maturity)?;
        let price = -sign * strike * curve.discount(expiry)?;
        Claim {
            flows: vec![
                Flow::new(bond, clock.reach(to - from), to),
                Flow::new(price, 0.0, from),
            ],
            variance: self.variance(&clock.decays(from)),
            count: 1.0,
        }
        .value()
    }

    fn check_order(&self, market: &Market, date: Date, maturity: Date) -> Result<()> {
        if market.as_of() <= date && date <= maturity {
            return Ok(());
        }
        Err(Error::invalid(format!(
            "dates must follow each other: {} for the market, then {date} and {maturity}",
            market.as_of()
        )))
    }

    /// How far the rate of a future lies above the forward rate for the same three months, because
    /// gains are paid every day. Zero once the rate is known.
    ///
    /// Use it in [`RateFuture::with_convexity`], or for the quotes from which a curve is solved.
    ///
    /// ```
    /// use oxi_ito::{Date, HullWhite, Market, OvernightIndex::Sofr, RateFuture};
    ///
    /// let today = Date::new(2026, 3, 16)?;
    /// let market = Market::new(today).with_ois_curve(Sofr, &[("1Y", 0.036), ("5Y", 0.034)])?;
    /// let future = RateFuture::new(Sofr, 2029, 3)?;
    /// let convexity = HullWhite::new(0.03, 0.01)?.futures_convexity(&future, &market)?;
    /// assert!(convexity > 0.0004 && convexity < 0.0006); // about 5 basis points
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn futures_convexity(&self, future: &RateFuture, market: &Market) -> Result<f64> {
        let index = future.index();
        let rate = future.rate(market)?;
        let forecast = View::<f64>::Constant(market.curve(index.name())?);
        let clock = self.clock(market.as_of(), 0.0, self.reversion);
        let (start, end) = (clock.date(future.start()), clock.date(future.end()));
        let (years, weights) = match &rate {
            FutureRate::Term(FloatingRate::Known(_)) => return Ok(0.0),
            FutureRate::Term(_) => {
                let years = index.day_count();
                let fixing = index.fixing_date(future.start())?;
                let weights = clock.futures(clock.date(fixing), start, end);
                (years.year_fraction(future.start(), future.end()), weights)
            }
            FutureRate::Overnight(_, years) => {
                let start = start.max(0.0);
                let mut weights = clock.futures(start, start, end);
                for (all, own) in weights.iter_mut().zip(clock.squares(start, end)) {
                    *all += own;
                }
                (*years, weights)
            }
        };
        let growth = rate.value(&forecast)? * years + 1.0;
        Ok(growth * exp_m1(self.variance(&weights)) / years)
    }

    /// Values an option under the model, or a bond that can end early.
    pub fn price<I: HullWhiteOption>(&self, option: &I, market: &Market) -> Result<I::Value> {
        option.value_under(self, market)
    }

    fn value<I: HullWhiteOption>(&self, option: &I, market: &Market) -> Result<HullWhiteValue> {
        let Some(plan) = option.prepare(market)? else {
            return Ok(HullWhiteValue::default());
        };
        if let PreparedKind::Early(early) = &plan.kind {
            let clock = plan.clock(self, self.reversion);
            let (_, policy) = self.policy(early, &clock, option, market)?;
            return self.early_value(early, &clock, &policy, option, market);
        }
        let views = option.constants::<f64>(market)?;
        let mut total = HullWhiteValue::default();
        for claim in plan.claims(self, self.reversion, &views)? {
            let worth = claim.worth()?;
            total.npv += worth.npv;
            total.delta += worth.delta;
            total.gamma += worth.gamma;
        }
        let (_, slopes) = self.slopes(&plan, &option.constants(market)?)?;
        total.by_reversion = slopes[0];
        total.vega = slopes[1..].iter().sum();
        Ok(total)
    }

    /// Exact derivatives of an option's value with respect to each quote of a curve, for the same
    /// model.
    ///
    /// Entries are per unit of quote, in quote order; multiply by 1e-4 for a rate one basis point
    /// higher. The model is not fitted again to market volatilities.
    pub fn quote_sensitivities<I: HullWhiteOption>(
        &self,
        option: &I,
        market: &Market,
        curve: &str,
    ) -> Result<Vec<f64>> {
        let Some(plan) = option.prepare(market)? else {
            return Ok(vec![0.0; market.quote_count(curve)?]);
        };
        if let PreparedKind::Early(early) = &plan.kind {
            let clocks = (
                plan.clock(self, self.reversion),
                plan.clock(self, self.reversion.into()),
            );
            return self.early_slopes(early, clocks, option, market, curve);
        }
        gradient(market, curve, option.names(), |views| {
            self.total::<Dual<WIDTH>>(&plan, self.reversion.into(), views)
        })
    }

    /// Exact derivatives of an option's value with respect to each of the
    /// [`volatilities`](Self::volatilities). Multiply by 1e-4 for one basis point.
    pub fn volatility_sensitivities<I: HullWhiteOption>(
        &self,
        option: &I,
        market: &Market,
    ) -> Result<Vec<f64>> {
        let Some(plan) = option.prepare(market)? else {
            return Ok(vec![0.0; self.volatilities.len()]);
        };
        if let PreparedKind::Early(early) = &plan.kind {
            let clocks = (
                plan.clock(self, self.reversion),
                plan.clock(self, self.reversion.into()),
            );
            return self.early_vegas(early, clocks, option, market);
        }
        let (_, slopes) = self.slopes(&plan, &option.constants(market)?)?;
        Ok(slopes[1..].to_vec())
    }

    /// Value, and its derivatives by the reversion and every volatility.
    pub(crate) fn slopes(
        &self,
        plan: &Prepared,
        views: &[View<Dual<2>>; 2],
    ) -> Result<(f64, Vec<f64>)> {
        let mut npv = 0.0;
        let mut slopes = vec![0.0; self.volatilities.len() + 1];
        // One direction for the reversion and one for the variance.
        let reversion = Dual::variable(self.reversion, 0);
        for (mut claim, weights) in plan.weighted(self, reversion, views)? {
            claim.variance += Dual::variable(0.0, 1);
            let value = claim.value()?;
            npv += value.value();
            slopes[0] += value.derivative(0);
            let each = slopes[1..].iter_mut().zip(&self.volatilities).zip(&weights);
            for ((slope, volatility), weight) in each {
                *slope += value.derivative(1) * 2.0 * volatility * weight.value();
            }
        }
        Ok((npv, slopes))
    }

    fn total<T: Real>(&self, plan: &Prepared, reversion: T, views: &[View<T>; 2]) -> Result<T> {
        let mut total = T::from(0.0);
        for claim in plan.claims(self, reversion, views)? {
            total += claim.value()?;
        }
        Ok(total)
    }

    fn clock<T: Real>(&self, as_of: Date, offset: f64, reversion: T) -> ModelClock<T> {
        let time = |&date: &Date| YEARS.year_fraction(as_of, date);
        ModelClock {
            as_of,
            offset,
            reversion,
            changes: self.changes.iter().map(time).collect(),
        }
    }

    /// The sum of squared volatilities with their weights.
    pub(crate) fn variance<T: Real>(&self, weights: &[T]) -> T {
        let mut total = T::from(0.0);
        for (&volatility, &weight) in self.volatilities.iter().zip(weights) {
            total += weight * (volatility * volatility);
        }
        total
    }
}

/// Integrals over time for one speed of reversion.
pub(crate) struct ModelClock<T> {
    as_of: Date,
    /// What the market date is in the times that plans were made with.
    pub(crate) offset: f64,
    pub(crate) reversion: T,
    /// Times at which volatility changes.
    changes: Vec<f64>,
}

impl<T: Real> ModelClock<T> {
    /// The same clock for a reversion with derivatives.
    pub(crate) fn with_reversion<U>(&self, reversion: U) -> ModelClock<U> {
        ModelClock {
            as_of: self.as_of,
            offset: self.offset,
            reversion,
            changes: self.changes.clone(),
        }
    }

    fn date(&self, date: Date) -> f64 {
        YEARS.year_fraction(self.as_of, date)
    }

    /// `(1 - exp(-a t)) / a`: how far a move of the short rate moves the logarithm of a discount
    /// factor over this time.
    pub(crate) fn reach(&self, time: f64) -> T {
        fading(self.reversion * time) * time
    }

    /// The integral of the square of [`reach`](Self::reach) up to a time.
    fn reach_squared(&self, time: f64) -> T {
        let x = self.reversion * time;
        if x.value().abs() > 1.0 {
            let twice = fading(x * 2.0) * time;
            return (twice - self.reach(time) * 2.0 + time) / (self.reversion * self.reversion);
        }
        // Powers of `-x`, whose factors are `(2^k - 2) / k! / (k + 1)`.
        let mut sum = T::from(0.0);
        let (mut term, mut power) = (T::from(0.5 * time * time * time), 2.0);
        for k in 2..26 {
            let k = f64::from(k);
            power *= 2.0;
            sum += term * ((power - 2.0) / (k + 1.0));
            term = term * x * (-1.0 / (k + 1.0));
        }
        sum
    }

    /// `f(from, to)` for the part before `end` during which each volatility applies.
    fn each(&self, start: f64, end: f64, f: impl Fn(f64, f64) -> T) -> Vec<T> {
        let mut from = start;
        let ends = self.changes.iter().copied().chain([f64::INFINITY]);
        ends.map(|change| {
            let to = change.min(end);
            if to <= from {
                return T::from(0.0);
            }
            let found = f(from, to);
            from = to;
            found
        })
        .collect()
    }

    /// `exp(-rate r)` integrated from `low` to `high`, for `rate` times the reversion.
    fn decay(&self, rate: f64, low: f64, high: f64) -> T {
        let length = high - low;
        let speed = self.reversion * rate;
        (speed * -low).exp() * fading(speed * length) * length
    }

    /// Weights of squared volatilities in the variance of the short rate.
    fn decays(&self, time: f64) -> Vec<T> {
        self.added(0.0, time)
    }

    /// The part of them that is added between two times.
    pub(crate) fn added(&self, start: f64, end: f64) -> Vec<T> {
        self.each(start, end, |u, v| self.decay(2.0, end - v, end - u))
    }

    /// Weights in the variance of the logarithm of growth from `start` to `end`, up to `fixing`, which
    /// is not after the start.
    fn growth(&self, fixing: f64, start: f64, end: f64) -> Vec<T> {
        let reach = self.reach(end - start);
        self.each(0.0, fixing, |u, v| {
            self.decay(2.0, start - v, start - u) * reach * reach
        })
    }

    /// What the time from `start` to `end` adds to it.
    fn squares(&self, start: f64, end: f64) -> Vec<T> {
        self.each(start, end, |u, v| {
            self.reach_squared(end - u) - self.reach_squared(end - v)
        })
    }

    /// Weights in the logarithm of what daily payment of gains changes until `fixing`, for growth
    /// from `start` to `end`.
    fn futures(&self, fixing: f64, start: f64, end: f64) -> Vec<T> {
        let whole = self.reach(end - start);
        self.each(0.0, fixing, |u, v| {
            let (near, far) = (self.reach(start - v), self.reach(start - u));
            let own = self.decay(2.0, start - v, start - u) * whole;
            whole * ((far * far - near * near) * 0.5 + own)
        })
    }
}

/// What a [`HullWhite`] model can value: a [`Swaption`], a [`CapFloor`], a [`BermudanSwaption`] or
/// a [`CallableBond`].
pub trait HullWhiteOption: sealed::Prepare {
    /// The value and its Greeks.
    type Value;

    /// See [`HullWhite::price`].
    #[doc(hidden)]
    fn value_under(&self, model: &HullWhite, market: &Market) -> Result<Self::Value>;
}

macro_rules! plain_values {
    ($($option:ty)*) => {$(
        impl HullWhiteOption for $option {
            type Value = HullWhiteValue;

            fn value_under(&self, model: &HullWhite, market: &Market) -> Result<HullWhiteValue> {
                model.value(self, market)
            }
        }
    )*};
}
plain_values!(Swaption CapFloor BermudanSwaption);

impl HullWhiteOption for CallableBond {
    type Value = CallableBondValue;

    fn value_under(&self, model: &HullWhite, market: &Market) -> Result<CallableBondValue> {
        model.callable(self, market, true)
    }
}

pub(crate) mod sealed {
    use super::{Market, Prepared, Result, View};
    use oxi_ito_math::Real;

    /// Keeps the trait above to this crate.
    pub trait Prepare {
        /// Names of the forecast and discount curves.
        #[doc(hidden)]
        fn names(&self) -> [&str; 2];

        /// All date arithmetic. None for an option that has expired.
        #[doc(hidden)]
        #[allow(private_interfaces)]
        fn prepare(&self, market: &Market) -> Result<Option<Prepared>>;

        /// The curves without derivatives.
        #[doc(hidden)]
        #[allow(private_interfaces)]
        fn constants<'a, T: Real>(&self, market: &'a Market) -> Result<[View<'a, T>; 2]> {
            let [forecast, discount] = self.names();
            Ok([
                View::Constant(market.curve(forecast)?),
                View::Constant(market.curve(discount)?),
            ])
        }
    }
}

/// An option with its date arithmetic done.
pub(crate) struct Prepared {
    as_of: Date,
    /// The market date in the times of the model's plans.
    offset: f64,
    kind: PreparedKind,
}

enum PreparedKind {
    Swaption(PreparedSwap),
    /// Can be exercised on several dates.
    Early(Early),
    Caps {
        plans: Twins<Plan>,
        notional: f64,
    },
}

/// What an option on a swap pays.
pub(crate) struct PreparedSwap {
    legs: PreparedLegs,
    fixed_rate: f64,
    spread: f64,
    /// 1 if the floating leg is received.
    sign: f64,
    pub(crate) notional: f64,
    /// Years to expiry.
    pub(crate) expiry: f64,
}

/// The same dates in the times of the curves, and in those of the model if they differ.
struct Twins<P> {
    own: P,
    model: Option<P>,
}

impl<P> Twins<P> {
    fn new(
        plan: impl Fn(Clock, Clock) -> Result<P>,
        (forecast, discount): (Clock, Clock),
    ) -> Result<Self> {
        let model = model_clock(discount);
        Ok(Self {
            own: plan(forecast, discount)?,
            model: match (forecast, discount) == (model, model) {
                true => None,
                false => Some(plan(model, model)?),
            },
        })
    }

    fn model(&self) -> &P {
        self.model.as_ref().unwrap_or(&self.own)
    }
}

enum PreparedLegs {
    Overnight(Twins<SwapPlan>),
    Term(Twins<TermPlan>),
}

impl sealed::Prepare for Swaption {
    fn names(&self) -> [&str; 2] {
        [self.swap().index().name(), self.swap().discount_curve()]
    }

    #[allow(private_interfaces)]
    fn prepare(&self, market: &Market) -> Result<Option<Prepared>> {
        let as_of = market.as_of();
        if self.expiry() < as_of {
            return Ok(None);
        }
        if self.settlement() == SwaptionSettlement::ParYieldCash {
            return Err(Error::Unsupported(
                "a Hull-White model has no closed form for settlement by the par yield".to_owned(),
            ));
        }
        let clocks = clocks(self.names(), market)?;
        let swap = self.swap();
        let fixings = market.fixings(swap.index());
        let legs = match swap {
            RateSwap::Overnight(s) => PreparedLegs::Overnight(Twins::new(
                |forecast, discount| SwapPlan::new(s, as_of, fixings, forecast, discount),
                clocks,
            )?),
            RateSwap::Term(s) => PreparedLegs::Term(Twins::new(
                |forecast, discount| TermPlan::new(s, as_of, fixings, forecast, discount),
                clocks,
            )?),
        };
        Ok(Some(Prepared {
            as_of,
            offset: model_clock(clocks.1).time(as_of),
            kind: PreparedKind::Swaption(PreparedSwap {
                legs,
                fixed_rate: swap.fixed_rate(),
                spread: swap.spread(),
                sign: match swap.side() {
                    Side::PayFixed => 1.0,
                    Side::ReceiveFixed => -1.0,
                },
                notional: swap.notional(),
                expiry: YEARS.year_fraction(as_of, self.expiry()),
            }),
        }))
    }
}

impl sealed::Prepare for CapFloor {
    fn names(&self) -> [&str; 2] {
        [self.index().name(), self.discount_curve()]
    }

    #[allow(private_interfaces)]
    fn prepare(&self, market: &Market) -> Result<Option<Prepared>> {
        let as_of = market.as_of();
        let clocks = clocks(self.names(), market)?;
        let plans = Twins::new(
            |forecast, discount| self.plan_by(market, forecast, discount),
            clocks,
        )?;
        Ok(Some(Prepared {
            as_of,
            offset: model_clock(clocks.1).time(as_of),
            kind: PreparedKind::Caps {
                plans,
                notional: self.notional(),
            },
        }))
    }
}

fn clocks([forecast, discount]: [&str; 2], market: &Market) -> Result<(Clock, Clock)> {
    Ok((
        clock(market.curve(forecast)?),
        clock(market.curve(discount)?),
    ))
}

/// Counts days of 1/365 years from the same date as a curve.
pub(crate) fn model_clock(curve: Clock) -> Clock {
    Clock {
        reference: curve.reference,
        day_count: YEARS,
    }
}

/// Half the distance of two exponentials that stand for a straight line.
const NARROW: f64 = 0.01;

/// What a period earns, to be split into flows.
struct Earned<T> {
    averaging: Averaging,
    /// Discount factor and everything else that multiplies the interest.
    weight: T,
    interest: T,
    /// Interest that is taken off.
    less: f64,
    /// Loading of the payment.
    loading: T,
    /// How the logarithm of growth, or for simple averages the interest, moves with the normal
    /// variable.
    reach: T,
    pay: f64,
    /// How it moves with all rates at once.
    length: f64,
}

impl<T: Real> Earned<T> {
    fn push(self, flows: &mut Vec<Flow<T>>) {
        let Self {
            weight,
            loading,
            pay,
            length,
            ..
        } = self;
        match self.averaging {
            Averaging::Compounded => {
                let growth = weight * (self.interest + 1.0);
                flows.push(Flow::new(growth, loading - self.reach, pay - length));
                flows.push(Flow::new(weight * -(1.0 + self.less), loading, pay));
            }
            Averaging::Simple => {
                // The sum of many small rates is a straight line in the normal variable, which the
                // difference of two exponentials follows.
                let amount = weight * (self.interest - self.less);
                let (value, scale) = (amount.value(), weight.value());
                flows.push(Flow {
                    amount,
                    loading,
                    moves: [
                        length * scale - pay * value,
                        pay * (pay * value - 2.0 * length * scale),
                    ],
                });
                let half = weight * self.reach / (2.0 * NARROW);
                flows.push(Flow::new(half, loading - NARROW, pay));
                flows.push(Flow::new(-half, loading + NARROW, pay));
            }
        }
    }
}

impl Prepared {
    /// For an option with several dates, on a curve that measures time like this.
    pub(crate) fn early(as_of: Date, curve: Clock, early: Early) -> Self {
        Self {
            as_of,
            offset: model_clock(curve).time(as_of),
            kind: PreparedKind::Early(early),
        }
    }

    pub(crate) fn into_swap(self) -> Option<PreparedSwap> {
        match self.kind {
            PreparedKind::Swaption(swap) => Some(swap),
            _ => None,
        }
    }

    pub(crate) fn as_early(&self, model: &HullWhite) -> Option<(&Early, ModelClock<f64>)> {
        match &self.kind {
            PreparedKind::Early(early) => Some((early, self.clock(model, model.reversion))),
            _ => None,
        }
    }

    fn clock<T: Real>(&self, model: &HullWhite, reversion: T) -> ModelClock<T> {
        model.clock(self.as_of, self.offset, reversion)
    }

    fn claims<T: Real>(
        &self,
        model: &HullWhite,
        reversion: T,
        views: &[View<T>; 2],
    ) -> Result<impl Iterator<Item = Claim<T>> + use<T>> {
        let all = self.weighted(model, reversion, views)?;
        Ok(all.into_iter().map(|c| c.0))
    }

    /// Claims, with the weights of squared volatilities in their variances.
    fn weighted<T: Real>(
        &self,
        model: &HullWhite,
        reversion: T,
        views: &[View<T>; 2],
    ) -> Result<Vec<(Claim<T>, Vec<T>)>> {
        let clock = self.clock(model, reversion);
        match &self.kind {
            // These are valued in another way.
            PreparedKind::Early(_) => Ok(Vec::new()),
            PreparedKind::Swaption(swap) => {
                let weights = clock.decays(swap.expiry);
                let claim = Claim {
                    flows: swap.flows(&clock, views)?,
                    variance: model.variance(&weights),
                    count: swap.notional,
                };
                Ok(vec![(claim, weights)])
            }
            PreparedKind::Caps { plans, notional } => {
                let caplets = plans.own.caplets.iter().zip(&plans.model().caplets);
                let mut all = Vec::with_capacity(caplets.len());
                for (caplet, twin) in caplets {
                    let moves = Moves::new(caplet, twin, &clock, &views[0])?;
                    for (kind, strike, count) in caplet.limits.options() {
                        let sign = match kind {
                            OptionKind::Call => 1.0,
                            OptionKind::Put => -1.0,
                        };
                        let pay = twin.pay - clock.offset;
                        let claim = Claim {
                            flows: caplet_flows(caplet, &moves, pay, (sign, strike), views)?,
                            variance: model.variance(&moves.weights),
                            count: count * notional,
                        };
                        all.push((claim, moves.weights.clone()));
                    }
                }
                Ok(all)
            }
        }
    }
}

impl PreparedSwap {
    /// Payments of the swap, with loadings as seen on expiry.
    pub(crate) fn flows<T: Real>(
        &self,
        clock: &ModelClock<T>,
        [forecast, discount]: &[View<T>; 2],
    ) -> Result<Vec<Flow<T>>> {
        let &Self {
            ref legs,
            fixed_rate,
            spread,
            sign,
            expiry,
            ..
        } = self;
        let reach = |time: f64| clock.reach((time - clock.offset - expiry).max(0.0));
        let mut flows = Vec::new();
        match legs {
            PreparedLegs::Overnight(plans) => {
                let interests = plans.own.interests().zip(plans.model().interests());
                for (coupon, (own, twin)) in plans.own.coupons(forecast, discount).zip(interests) {
                    let coupon = coupon?;
                    let (pay, loading) = (twin.0 - clock.offset, reach(twin.0));
                    let fixed = coupon.discount * (coupon.accrual * sign * (spread - fixed_rate));
                    flows.push(Flow::new(fixed, loading, pay));
                    let mut moved = T::from(0.0);
                    let mut length = 0.0;
                    for span in own.1.spans(twin.1, forecast) {
                        let span = span?;
                        moved += (reach(span.to) - reach(span.from)) * span.weight;
                        length += (span.to - span.from) * span.weight.value();
                    }
                    let earned = Earned {
                        averaging: own.1.averaging(),
                        weight: coupon.discount * (coupon.scale * sign),
                        interest: coupon.interest,
                        less: 0.0,
                        loading,
                        reach: moved,
                        pay,
                        length,
                    };
                    earned.push(&mut flows);
                }
            }
            PreparedLegs::Term(plans) => {
                let (plan, twin) = (&plans.own, plans.model());
                for (own, times) in plan.fixed.iter().zip(&twin.fixed) {
                    let amount = discount.discount(own.pay)? * (own.accrual * -sign * fixed_rate);
                    flows.push(Flow::new(
                        amount,
                        reach(times.pay),
                        times.pay - clock.offset,
                    ));
                }
                for ((own, rate), (times, twin)) in plan.floating.iter().zip(&twin.floating) {
                    let (pay, loading) = (times.pay - clock.offset, reach(times.pay));
                    let weight = discount.discount(own.pay)? * (own.accrual * sign);
                    match (rate, twin) {
                        (
                            FloatingRate::Forecast { years, .. },
                            FloatingRate::Forecast { from, to, .. },
                        ) => {
                            let earned = Earned {
                                averaging: Averaging::Compounded,
                                weight: weight / *years,
                                interest: rate.value(forecast)? * *years,
                                less: -spread * years,
                                loading,
                                reach: reach(*to) - reach(*from),
                                pay,
                                length: to - from,
                            };
                            earned.push(&mut flows);
                        }
                        _ => {
                            let known = rate.value(forecast)? + spread;
                            flows.push(Flow::new(weight * known, loading, pay));
                        }
                    }
                }
            }
        }
        Ok(flows)
    }
}

/// How the rate of one period can move until it is known.
struct Moves<T> {
    /// Weights of squared volatilities in the variance of the logarithm of growth, or for simple
    /// averages of the interest.
    weights: Vec<T>,
    /// How much either grows if all rates move.
    length: f64,
}

impl<T: Real> Moves<T> {
    /// `twin` is the same period in the times of the model.
    fn new(
        caplet: &Caplet,
        twin: &Caplet,
        clock: &ModelClock<T>,
        forecast: &View<T>,
    ) -> Result<Self> {
        let (weights, length) = match (&caplet.rate, &twin.rate) {
            (_, Rate::Term(FloatingRate::Forecast { from, to, .. })) => {
                let fixing = clock.date(caplet.fixings.0);
                let weights = clock.growth(fixing, from - clock.offset, to - clock.offset);
                (Some(weights), to - from)
            }
            (Rate::Overnight { interest, .. }, Rate::Overnight { interest: twin, .. }) => {
                // Days that count more than others are spread over the whole period.
                let mut ends: Option<(f64, f64)> = None;
                let mut length = T::from(0.0);
                for span in interest.spans(twin, forecast) {
                    let span = span?;
                    ends = Some((ends.map_or(span.from, |e| e.0), span.to));
                    length += span.weight * (span.to - span.from);
                }
                let weights = ends.filter(|e| e.1 > e.0).map(|(from, to)| {
                    let weight = length / (to - from);
                    let (from, to) = ((from - clock.offset).max(0.0), to - clock.offset);
                    let before = clock.growth(from, from, to);
                    let both = before.into_iter().zip(clock.squares(from, to));
                    both.map(|(a, b)| (a + b) * weight * weight).collect()
                });
                (weights, length.value())
            }
            _ => (None, 0.0),
        };
        Ok(Self {
            weights: weights.unwrap_or_else(|| vec![T::from(0.0); clock.changes.len() + 1]),
            length,
        })
    }
}

/// What an option on one rate pays if it is exercised, for a `sign` of 1 for caps and -1 for
/// floors. The normal variable is the logarithm of growth, or the interest for simple averages.
fn caplet_flows<T: Real>(
    caplet: &Caplet,
    moves: &Moves<T>,
    pay: f64,
    (sign, strike): (f64, f64),
    [forecast, discount]: &[View<T>; 2],
) -> Result<Vec<Flow<T>>> {
    let weight = discount.discount(caplet.pay)? * (caplet.accrual * sign);
    let (averaging, years, interest) = match &caplet.rate {
        Rate::Term(rate @ FloatingRate::Forecast { years, .. }) => {
            let interest = rate.value(forecast)? * *years;
            (Averaging::Compounded, *years, interest)
        }
        Rate::Overnight { interest, observed } => {
            (interest.averaging(), *observed, interest.value(forecast)?)
        }
        Rate::Term(FloatingRate::Known(rate)) => {
            let paid = weight * (rate - strike);
            return Ok(vec![Flow::new(paid, T::from(0.0), pay)]);
        }
    };
    let mut flows = Vec::with_capacity(3);
    Earned {
        averaging,
        weight: weight / years,
        interest,
        less: strike * years,
        loading: T::from(0.0),
        reach: T::from(1.0),
        pay,
        length: moves.length,
    }
    .push(&mut flows);
    Ok(flows)
}

impl<I: HullWhiteOption> PricingEngine<I> for HullWhite {
    type Output = I::Value;

    fn price(&self, option: &I, market: &Market) -> Result<I::Value> {
        HullWhite::price(self, option, market)
    }
}

/// The value of an option under a [`HullWhite`] model and its Greeks, for the whole notional.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct HullWhiteValue {
    /// Net present value.
    pub npv: f64,
    /// With respect to all rates of both curves at once, continuously compounded in ACT/365F.
    /// Multiply by 1e-4 for one basis point. It includes that payments are discounted more.
    pub delta: f64,
    /// Of delta, with respect to the same move.
    pub gamma: f64,
    /// With respect to all volatilities of the model at once. Multiply by 1e-4 for one basis
    /// point.
    pub vega: f64,
    /// With respect to the speed of reversion.
    pub by_reversion: f64,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn clock(reversion: f64) -> ModelClock<f64> {
        ModelClock {
            as_of: Date::new(2026, 3, 16).unwrap(),
            offset: 0.0,
            reversion,
            changes: Vec::new(),
        }
    }

    /// `testFuturesConvexityBias` of QuantLib's `test-suite/shortratemodels.cpp`, with values of
    /// G. Kirikos and D. Novak, "Convexity Conundrums" (1997).
    #[test]
    fn quantlib_futures_convexity() {
        let (rate, volatility, start) = (0.06, 0.015, 5.0);
        for (end, reversion, expected) in [
            (5.25, 0.03, 0.057_303_7),
            (5.25, 1e-4, 0.056_862_7),
            (5.25, 0.0, 0.056_861_1),
            (5.001, 0.03, 0.057_573_6),
        ] {
            let weight = clock(reversion).futures(start, start, end)[0];
            let years = end - start;
            let growth = (1.0 + rate * years) * exp(-weight * volatility * volatility);
            let found = (growth - 1.0) / years;
            assert!(
                (found - expected).abs() < 1e-7,
                "{end}, {reversion}: {found}"
            );
        }
    }

    #[test]
    fn integrals_match_sums() {
        for reversion in [-0.3, -1e-9, 0.0, 0.02, 0.5, 3.0] {
            let clock = clock(reversion);
            for time in [0.25, 2.0, 11.0] {
                let n = 20_000;
                let step = time / f64::from(n);
                let middle = |i: i32| clock.reach(step * (f64::from(i) + 0.5));
                let sum: f64 = (0..n).map(middle).map(|b| b * b * step).sum();
                let found = clock.reach_squared(time);
                assert!(
                    (found / sum - 1.0).abs() < 1e-6,
                    "{reversion}, {time}: {found} and {sum}"
                );
            }
            // Both ways to compute it meet.
            if reversion != 0.0 {
                let edge = 1.0 / f64::abs(reversion);
                let (below, above) = (edge * (1.0 - 1e-12), edge * (1.0 + 1e-12));
                let ratio = clock.reach_squared(above) / clock.reach_squared(below);
                assert!((ratio - 1.0).abs() < 1e-11, "{reversion}: {ratio}");
            }
        }
    }
}
