// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/instruments/capfloor.cpp,
// ql/instruments/makecapfloor.cpp, ql/pricingengines/capfloor/blackcapfloorengine.cpp,
// ql/pricingengines/capfloor/bacheliercapfloorengine.cpp,
// ql/cashflows/blackovernightindexedcouponpricer.cpp
// Copyright (C) 2006, 2014 Ferdinando Ametrano
// Copyright (C) 2006 François du Vignaud
// Copyright (C) 2001, 2002, 2003 Sadruddin Rejeb
// Copyright (C) 2006, 2007 StatPro Italia srl
// Copyright (C) 2016 Paolo Mazzocchi
// Copyright (C) 2006, 2007 Ferdinando Ametrano
// Copyright (C) 2014, 2015 Michael von den Driesch
// Copyright (C) 2019 Wojciech Ślusarski
// Copyright (C) 2020 Quaternion Risk Management Ltd

use oxi_ito_math::{Real, exp, ln};
use oxi_ito_time::{Convention, Date, Schedule, Tenor, TimeUnit};

use crate::caplet_volatility::Shares;
use crate::curve::View;
use crate::engine::{PricingEngine, clock, gradient};
use crate::error::finite;
use crate::plan::{Clock, FloatingRate, Interest, payment_date};
use crate::{
    CapletVolatility, Error, Market, OptionKind, OvernightAccrual, OvernightIndex, RateIndex,
    Result, VolatilityKind, swap, term_swap,
};

/// The rates between which a [`CapFloor`] keeps interest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RateLimits {
    /// Pays what a floating rate exceeds this rate by.
    Cap(f64),
    /// Pays what a floating rate falls short of this rate by.
    Floor(f64),
    /// A cap bought and a floor sold, which together keep the rate paid by a borrower between
    /// the two.
    Collar {
        /// Strike of the cap.
        cap: f64,
        /// Strike of the floor.
        floor: f64,
    },
}

impl RateLimits {
    fn check(self) -> Result<Self> {
        match self {
            Self::Cap(strike) | Self::Floor(strike) => finite("strike", strike)?,
            Self::Collar { cap, floor } => finite("strike", cap).and(finite("strike", floor))?,
        };
        Ok(self)
    }

    /// The options that make it up, with the number of each.
    pub(crate) fn options(self) -> impl Iterator<Item = (OptionKind, f64, f64)> {
        let (cap, floor) = match self {
            Self::Cap(strike) => (Some(strike), None),
            Self::Floor(strike) => (None, Some((strike, 1.0))),
            Self::Collar { cap, floor } => (Some(cap), Some((floor, -1.0))),
        };
        let cap = cap.map(|strike| (OptionKind::Call, strike, 1.0));
        let floor = floor.map(|(strike, count)| (OptionKind::Put, strike, count));
        cap.into_iter().chain(floor)
    }
}

/// A cap, a floor or a collar: one option on a floating rate for each of several periods.
///
/// In every period the holder of a cap receives what the rate exceeds the strike by, for the
/// length of the period and the notional. The rate is a [term rate](crate::TermIndex) set before the period
/// begins, or the average of [overnight rates](crate::OvernightIndex) during it, which is known at its end.
///
/// It holds no market data. The [`Market`] must have the index's curve and, unless every rate is
/// known, a [`CapletVolatility`] for the index.
///
/// ```
/// use oxi_ito::{CapFloor, CapletVolatility, Date, Market, RateLimits::Cap};
/// use oxi_ito::{OvernightIndex::Estr, TermIndex::Euribor6M};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_ois_curve(Estr, &[("1Y", 0.0201), ("10Y", 0.0256)])?
///     .with_term_curve(Euribor6M, "ESTR", &[("DEP-6M", 0.0213), ("10Y", 0.0271)])?
///     .with_caplet_volatility(Euribor6M, CapletVolatility::flat(0.0080)?)?;
///
/// let cap = CapFloor::new(Euribor6M, today, "5Y".parse()?, Cap(0.03))?
///     .with_notional(1e6)?
///     .with_discount_curve("ESTR");
/// let value = cap.price(&market)?;
/// assert_eq!(value.caplets.len(), 9); // the first rate is known at once, so it has no option
/// assert!(value.npv > 0.0 && value.vega > 0.0);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct CapFloor {
    index: RateIndex,
    start: Date,
    tenor: Tenor,
    schedule: Schedule,
    first_period: bool,
    /// One for all periods, or one for each with an option.
    limits: Vec<RateLimits>,
    accrual: OvernightAccrual,
    payment_lag: i32,
    notional: f64,
    discount_curve: Option<String>,
}

impl CapFloor {
    /// Starts on the index's usual spot date for `trade_date`.
    ///
    /// Defaults: notional 1; for EURIBOR, periods as long as the index and no option on the first
    /// one, whose rate is known almost at once; for overnight rates, compounding over periods of
    /// three months, with an option on each, and no payment lag. Markets differ on the last four,
    /// so set them to match the trade.
    pub fn new(
        index: impl Into<RateIndex>,
        trade_date: Date,
        tenor: Tenor,
        limits: RateLimits,
    ) -> Result<Self> {
        let index = index.into();
        let calendar = index.calendar();
        let start = calendar.add_business_days(trade_date, index.spot_days())?;
        let known_soon = matches!(index, RateIndex::Term(_));
        Self::starting(index, start, tenor, limits)?.with_first_period(!known_soon)
    }

    /// Starts on an explicit date, with an option on every period.
    pub fn starting(
        index: impl Into<RateIndex>,
        start: Date,
        tenor: Tenor,
        limits: RateLimits,
    ) -> Result<Self> {
        let index = index.into();
        let step = match index {
            RateIndex::Overnight(_) => Tenor::new(3, TimeUnit::Months),
            RateIndex::Term(index) => index.tenor(),
        };
        Ok(Self {
            index,
            start,
            tenor,
            schedule: schedule(index, start, tenor, step)?,
            first_period: true,
            limits: vec![limits.check()?],
            accrual: OvernightAccrual::default(),
            payment_lag: 0,
            notional: 1.0,
            discount_curve: None,
        })
    }

    /// Sets the notional. A negative one means that the options were sold.
    pub fn with_notional(mut self, notional: f64) -> Result<Self> {
        self.notional = finite("notional", notional)?;
        Ok(self)
    }

    /// Replaces the strikes, with the same ones for every period.
    pub fn with_limits(mut self, limits: RateLimits) -> Result<Self> {
        self.limits = vec![limits.check()?];
        Ok(self)
    }

    /// Gives every period its own strikes, in the order of [`periods`](Self::periods). Call this
    /// after the methods that change periods.
    ///
    /// ```
    /// use oxi_ito::{CapFloor, Date, OvernightIndex::Sofr, RateLimits::Cap};
    ///
    /// // 4.5% in the first year and 4% in the second.
    /// let start = Date::new(2026, 3, 18)?;
    /// let strikes: Vec<_> = (0..8).map(|i| Cap(if i < 4 { 0.045 } else { 0.04 })).collect();
    /// let cap = CapFloor::new(Sofr, start, "2Y".parse()?, Cap(0.045))?
    ///     .with_period_limits(&strikes)?;
    /// assert_eq!(cap.limits()[7], Cap(0.04));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn with_period_limits(mut self, limits: &[RateLimits]) -> Result<Self> {
        let count = self.periods().count();
        if limits.len() != count {
            return Err(Error::invalid(format!(
                "expected strikes for {count} periods, got {}",
                limits.len()
            )));
        }
        for one in limits {
            one.check()?;
        }
        self.limits = limits.to_vec();
        Ok(self)
    }

    /// Says whether there is an option on the first period.
    pub fn with_first_period(mut self, included: bool) -> Result<Self> {
        self.first_period = included;
        if self.periods().next().is_none() {
            return Err(Error::invalid(
                "nothing is left without the first period, because it is the only one",
            ));
        }
        if self.limits.len() > 1 && self.limits.len() != self.periods().count() {
            return Err(Error::invalid(
                "set the strikes of single periods after everything that changes periods",
            ));
        }
        Ok(self)
    }

    fn overnight(&self, what: &str) -> Result<OvernightIndex> {
        match self.index {
            RateIndex::Overnight(index) => Ok(index),
            RateIndex::Term(index) => Err(Error::invalid(format!(
                "{what} applies to overnight rates, not to {index}"
            ))),
        }
    }

    /// Sets the length of the periods over which overnight rates are averaged.
    pub fn with_step(mut self, step: Tenor) -> Result<Self> {
        self.overnight("the length of a period")?;
        self.schedule = schedule(self.index, self.start, self.tenor, step)?;
        let first_period = self.first_period;
        self.with_first_period(first_period)
    }

    /// Sets how overnight rates are observed and averaged.
    pub fn with_accrual(mut self, accrual: OvernightAccrual) -> Result<Self> {
        self.overnight("averaging")?;
        self.accrual = accrual;
        Ok(self)
    }

    /// Sets how many business days after each period of overnight rates its payment falls. Zero
    /// unless set. Caps on SOFR typically pay after 2. Swaps usually pay after 1 on €STR and CORRA,
    /// 0 on SONIA, and 2 on SARON and TONA.
    pub fn with_payment_lag(mut self, days: i32) -> Result<Self> {
        self.overnight("a payment lag")?;
        self.payment_lag = swap::check_days("payment lag", days)?;
        Ok(self)
    }

    /// Discounts on a named curve instead of the index's own.
    pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
        self.discount_curve = Some(name.into());
        self
    }

    /// The floating rate.
    pub fn index(&self) -> RateIndex {
        self.index
    }

    /// The strikes: a single entry if all periods have the same, or else one for each of
    /// [`periods`](Self::periods).
    pub fn limits(&self) -> &[RateLimits] {
        &self.limits
    }

    /// The notional.
    pub fn notional(&self) -> f64 {
        self.notional
    }

    /// First and last day of each period with an option.
    pub fn periods(&self) -> impl Iterator<Item = (Date, Date)> + '_ {
        self.schedule
            .periods()
            .skip(usize::from(!self.first_period))
    }

    /// Name of the curve used for discounting.
    pub fn discount_curve(&self) -> &str {
        self.discount_curve.as_deref().unwrap_or(self.index.name())
    }

    /// Values the options with the [`CapFloorEngine`].
    pub fn price(&self, market: &Market) -> Result<CapFloorValue> {
        CapFloorEngine.price(self, market)
    }

    /// Exact derivatives of the NPV with respect to each quote of a curve, at the same
    /// volatilities.
    ///
    /// Volatilities from [`Sabr`](crate::Sabr) models move with the forward rate instead, which is
    /// included. [`CapFloorValue::delta`] leaves it out.
    ///
    /// These are the volatilities of single periods, also if they were solved from quotes of whole
    /// caps. A market with another curve solves them again, so its prices can change by more.
    ///
    /// Entries are per unit of quote, in quote order; multiply by 1e-4 for a rate one basis point
    /// higher. If the forecast curve was itself built by discounting on `curve`, that effect is
    /// included.
    pub fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
        let plan = self.plan(market)?;
        let volatilities = self.volatilities(&plan, market)?;
        let names = [self.index.name(), self.discount_curve()];
        gradient(market, curve, names, |[forecast, discount]| {
            self.value(&plan, &volatilities, forecast, discount)
        })
    }

    /// Exact derivatives of the NPV with respect to each volatility quote of the index, in the
    /// order of [`Market::caplet_volatility_quotes`]. They are quotes of whole caps if the market
    /// was given [`CapQuotes`](crate::CapQuotes).
    pub fn volatility_sensitivities(&self, market: &Market) -> Result<Vec<f64>> {
        let surface = market.caplet_volatility_surface(self.index)?;
        let plan = self.plan(market)?;
        let volatilities = self.volatilities(&plan, market)?;
        let (_, single) = self.risks(&plan, &volatilities, market)?;
        let mut result = vec![0.0; surface.len()];
        for (volatility, vega) in volatilities.each.iter().zip(single) {
            for &(quote, share) in &volatility.shares {
                result[quote] += share * vega;
            }
        }
        let Some(slopes) = market.cap_quote_slopes(self.index)? else {
            return Ok(result);
        };
        let mut quoted = vec![0.0; slopes.first().map_or(0, Vec::len)];
        for (vega, slopes) in result.iter().zip(slopes) {
            for (total, slope) in quoted.iter_mut().zip(slopes) {
                *total += vega * slope;
            }
        }
        Ok(quoted)
    }

    /// The single volatility at which all options together are worth `price`, as quoted for a
    /// whole cap or floor.
    ///
    /// For averaged overnight rates, it is constant until the last fixing of each period, as after
    /// [`CapletVolatility::with_whole_periods`], whatever the market's volatilities do.
    /// [`implied_falling_volatility`](Self::implied_falling_volatility) is the alternative.
    ///
    /// Time is measured as the market's volatilities for the index measure it, or in ACT/365F if
    /// it has none. The sign of `price` follows that of the notional. A collar can have one price
    /// at several volatilities, so it has no implied one.
    pub fn implied_volatility(
        &self,
        market: &Market,
        price: f64,
        kind: VolatilityKind,
    ) -> Result<f64> {
        let surface = CapletVolatility::flat(0.0)?.with_whole_periods();
        self.implied(market, price, surface.with_kind(kind)?)
    }

    /// Like [`implied_volatility`](Self::implied_volatility), for a volatility of averaged
    /// overnight rates that falls to zero during each period, which [`CapletVolatility`] describes.
    /// On term rates such as EURIBOR, both are the same.
    pub fn implied_falling_volatility(
        &self,
        market: &Market,
        price: f64,
        kind: VolatilityKind,
    ) -> Result<f64> {
        self.implied(market, price, CapletVolatility::flat(0.0)?.with_kind(kind)?)
    }

    fn implied(&self, market: &Market, price: f64, surface: CapletVolatility) -> Result<f64> {
        let kind = surface.kind();
        let collar = |limits: &RateLimits| matches!(limits, RateLimits::Collar { .. });
        if self.limits.iter().any(collar) {
            return Err(Error::Unsupported(
                "a collar has no implied volatility".to_owned(),
            ));
        }
        finite("price", price)?;
        if self.notional == 0.0 {
            return Err(Error::invalid("a notional of zero implies no volatility"));
        }
        let surface = match market.caplet_day_count(self.index) {
            Some(day_count) => surface.with_day_count(day_count)?,
            None => surface,
        };
        let plan = self.plan(market)?;
        if plan
            .caplets
            .iter()
            .all(|c| c.years(&surface, market).1 <= 0.0)
        {
            return Err(Error::OutOfRange(
                "every rate is known, so the price implies no volatility".to_owned(),
            ));
        }
        let forecast = View::<f64>::Constant(market.curve(self.index.name())?);
        let discount = View::<f64>::Constant(market.curve(self.discount_curve())?);
        // Value and vega for a notional of 1.
        let at = |volatility: f64| -> Result<(f64, f64)> {
            let (mut value, mut vega) = (0.0, 0.0);
            for c in &plan.caplets {
                let weight = discount.discount(c.pay)? * c.accrual;
                let root = c.years(&surface, market).1.max(0.0).sqrt();
                let forward = c.rate.value(&forecast)?;
                for (option, strike, _) in c.limits.options() {
                    let s = kind.slopes(option, forward, strike, volatility * root)?;
                    value += weight * s.value;
                    vega += weight * s.deviation * root;
                }
            }
            Ok((value, vega))
        };
        solve(price / self.notional, at)
    }

    /// Forward rate of the first period that is not settled.
    pub(crate) fn first_rate(&self, market: &Market) -> Result<f64> {
        let plan = self.plan(market)?;
        let first = plan.caplets.first();
        let first = first.ok_or_else(|| Error::invalid("every period is settled"))?;
        first
            .rate
            .value(&View::<f64>::Constant(market.curve(self.index.name())?))
    }

    pub(crate) fn plan(&self, market: &Market) -> Result<Plan> {
        let forecast = clock(market.curve(self.index.name())?);
        let discount = clock(market.curve(self.discount_curve())?);
        self.plan_by(market, forecast, discount)
    }

    /// The plan with times by other clocks than those of the curves.
    pub(crate) fn plan_by(
        &self,
        market: &Market,
        forecast: Clock,
        discount: Clock,
    ) -> Result<Plan> {
        let as_of = market.as_of();
        let fixings = market.fixings(self.index);
        let calendar = self.index.calendar();
        let mut caplets = Vec::with_capacity(self.schedule.dates().len());
        for (i, (start, end)) in self.periods().enumerate() {
            let limits = self.limits[if self.limits.len() > 1 { i } else { 0 }];
            let payment = match self.index {
                RateIndex::Overnight(index) => payment_date(index, end, self.payment_lag)?,
                RateIndex::Term(_) => end,
            };
            // Payments on or before the curve's reference date are settled.
            if payment <= discount.reference {
                continue;
            }
            let (rate, first, last) = match self.index {
                RateIndex::Term(_) => {
                    let rate = FloatingRate::new(self.index, start, as_of, fixings, forecast)?;
                    let fixing = calendar.add_business_days(start, -self.index.fixing_days())?;
                    (Rate::Term(rate), fixing, fixing)
                }
                RateIndex::Overnight(index) => {
                    let (rules, whole) = (self.accrual, (start, end, end));
                    let (interest, observed) =
                        Interest::single(index, whole, rules, as_of, fixings, forecast)?;
                    let first = calendar.adjust(start, Convention::Preceding)?;
                    let after = calendar.adjust(end, Convention::Following)?;
                    let back = rules.lookback();
                    let rate = Rate::Overnight { interest, observed };
                    (
                        rate,
                        calendar.add_business_days(first, -back)?,
                        calendar.add_business_days(after, -1 - back - rules.lockout())?,
                    )
                }
            };
            caplets.push(Caplet {
                period: (start, end),
                limits,
                fixings: (first, last),
                payment,
                pay: discount.time(payment),
                accrual: self.index.day_count().year_fraction(start, end),
                rate,
            });
        }
        Ok(Plan { caplets })
    }

    /// The volatility of each option, one period after another.
    fn volatilities(&self, plan: &Plan, market: &Market) -> Result<Volatilities> {
        let as_of = market.as_of();
        let forecast = View::<f64>::Constant(market.curve(self.index.name())?);
        let mut each = Vec::with_capacity(plan.caplets.len());
        let mut kind = VolatilityKind::default();
        for caplet in &plan.caplets {
            // The volatility need not reach rates that are known.
            let ahead = caplet.fixings.1 > as_of;
            let mut forward = f64::NAN;
            let setting = if ahead {
                let surface = market.caplet_volatility_surface(self.index)?;
                kind = surface.kind();
                if surface.needs_forward() {
                    forward = caplet.rate.value(&forecast)?;
                }
                Some((surface, caplet.years(surface, market)))
            } else {
                None
            };
            for (_, strike, _) in caplet.limits.options() {
                each.push(match setting {
                    None => OptionVolatility::default(),
                    Some((surface, (date, years))) => {
                        let found = surface.locate(as_of, date, strike, forward)?;
                        let root = years.sqrt();
                        OptionVolatility {
                            deviation: found.level * root,
                            slope: found.by_forward * root,
                            forward,
                            root,
                            shares: found.shares,
                        }
                    }
                });
            }
        }
        Ok(Volatilities { kind, each })
    }

    /// Net present value in any number type.
    fn value<T: Real>(
        &self,
        plan: &Plan,
        volatilities: &Volatilities,
        forecast: &View<T>,
        discount: &View<T>,
    ) -> Result<T> {
        let mut total = T::from(0.0);
        let mut volatility = volatilities.each.iter();
        for caplet in &plan.caplets {
            let weight = discount.discount(caplet.pay)? * (caplet.accrual * self.notional);
            let forward = caplet.rate.value(forecast)?;
            for (option, strike, count) in caplet.limits.options() {
                let deviation = volatility.next().map_or(T::from(0.0), |v| {
                    if v.slope == 0.0 {
                        return T::from(v.deviation);
                    }
                    (forward - v.forward) * v.slope + v.deviation
                });
                let value = (volatilities.kind).value(option, forward, strike, deviation)?;
                total += weight * value * count;
            }
        }
        Ok(total)
    }

    /// Value and Greeks, and the vega of each option, in the order of
    /// [`volatilities`](Self::volatilities).
    fn risks(
        &self,
        plan: &Plan,
        volatilities: &Volatilities,
        market: &Market,
    ) -> Result<(CapFloorValue, Vec<f64>)> {
        let forecast = View::<f64>::Constant(market.curve(self.index.name())?);
        let discount = View::<f64>::Constant(market.curve(self.discount_curve())?);
        let mut total = CapFloorValue::default();
        let mut vegas = Vec::with_capacity(volatilities.each.len());
        let mut volatility = volatilities.each.iter();
        let (mut annuity, mut floating) = (0.0, 0.0);
        for caplet in &plan.caplets {
            let own = discount.discount(caplet.pay)? * caplet.accrual;
            let weight = own * self.notional;
            let forward: f64 = caplet.rate.value(&forecast)?;
            annuity += own;
            floating += own * forward;
            let (start, end) = caplet.period;
            let mut value = CapletValue {
                start,
                end,
                last_fixing: caplet.fixings.1,
                payment: caplet.payment,
                forward,
                npv: 0.0,
                delta: 0.0,
                gamma: 0.0,
                vega: 0.0,
            };
            for (option, strike, count) in caplet.limits.options() {
                let (deviation, root) = volatility
                    .next()
                    .map_or((0.0, 0.0), |v| (v.deviation, v.root));
                let s = volatilities
                    .kind
                    .slopes(option, forward, strike, deviation)?;
                let weight = weight * count;
                let vega = weight * s.deviation * root;
                value.npv += weight * s.value;
                value.delta += weight * s.forward;
                value.gamma += weight * s.forward_twice;
                value.vega += vega;
                vegas.push(vega);
            }
            total.npv += value.npv;
            total.delta += value.delta;
            total.gamma += value.gamma;
            total.vega += value.vega;
            total.caplets.push(value);
        }
        total.fair_rate = (annuity > 0.0).then_some(floating / annuity);
        Ok((total, vegas))
    }

    /// The value alone, for batches.
    pub(crate) fn npv(&self, market: &Market) -> Result<f64> {
        let plan = self.plan(market)?;
        let volatilities = self.volatilities(&plan, market)?;
        let forecast = View::<f64>::Constant(market.curve(self.index.name())?);
        let discount = View::<f64>::Constant(market.curve(self.discount_curve())?);
        self.value(&plan, &volatilities, &forecast, &discount)
    }
}

fn schedule(index: RateIndex, start: Date, tenor: Tenor, step: Tenor) -> Result<Schedule> {
    match index {
        RateIndex::Overnight(index) => swap::schedule(index, start, tenor, step),
        RateIndex::Term(index) => term_swap::schedule(index, start, tenor, step),
    }
}

/// Finds the volatility for a value, given a function that returns the value and its slope.
pub(crate) fn solve(price: f64, at: impl Fn(f64) -> Result<(f64, f64)>) -> Result<f64> {
    let least = at(0.0)?.0;
    let target = price - least;
    if target < -1e-14 * (price.abs() + least) {
        return Err(Error::ImpossiblePrice(format!(
            "at a notional of 1, the price {price} is below {least}, which it is worth without \
             volatility"
        )));
    }
    if target <= 0.0 {
        return Ok(0.0);
    }
    // Newton's method on the logarithms of both, kept between bounds that close in.
    let (mut low, mut high) = (0.0f64, f64::INFINITY);
    let mut volatility = 0.01f64;
    for _ in 0..200 {
        let (value, slope) = at(volatility)?;
        let extra = value - least;
        // In the money, the price may not hold more digits than this.
        if (value - price).abs() <= 2.0 * f64::EPSILON * price.abs() {
            return Ok(volatility);
        }
        if extra >= target {
            high = volatility;
        } else {
            low = volatility;
        }
        let step = ln(target / extra) * extra / (slope * volatility);
        let mut next = volatility * exp(step.clamp(-2.0, 2.0));
        // Also if there is no slope to follow.
        if !(next >= low && next <= high) {
            next = match (low > 0.0, high.is_finite()) {
                (true, true) => (low * high).sqrt(),
                (true, false) => 4.0 * low,
                _ => 0.25 * high,
            };
        }
        if next > 1e6 {
            break;
        }
        if (next - volatility).abs() <= 1e-13 * volatility {
            return Ok(next);
        }
        volatility = next;
    }
    if high.is_infinite() {
        return Err(Error::ImpossiblePrice(format!(
            "at a notional of 1, the price {price} is more than any volatility gives"
        )));
    }
    if high - low <= 1e-9 * high {
        return Ok(high);
    }
    Err(Error::NoConvergence(format!(
        "no volatility found for a price of {price} at a notional of 1"
    )))
}

/// The rate of one period.
#[derive(Debug, Clone)]
pub(crate) enum Rate {
    Term(FloatingRate),
    Overnight { interest: Interest, observed: f64 },
}

impl Rate {
    pub(crate) fn value<T: Real>(&self, forecast: &View<T>) -> Result<T> {
        match self {
            Self::Term(rate) => rate.value(forecast),
            Self::Overnight { interest, observed } => Ok(interest.value(forecast)? / *observed),
        }
    }
}

/// One period, with all date arithmetic done.
#[derive(Debug, Clone)]
pub(crate) struct Caplet {
    period: (Date, Date),
    pub(crate) limits: RateLimits,
    /// First and last day on which the rate is set.
    pub(crate) fixings: (Date, Date),
    payment: Date,
    /// Payment time on the discount curve.
    pub(crate) pay: f64,
    pub(crate) accrual: f64,
    pub(crate) rate: Rate,
}

impl Caplet {
    pub(crate) fn years(&self, surface: &CapletVolatility, market: &Market) -> (Date, f64) {
        surface.exposure(market.as_of(), self.fixings.0, self.fixings.1)
    }
}

pub(crate) struct Plan {
    pub(crate) caplets: Vec<Caplet>,
}

#[derive(Default)]
struct OptionVolatility {
    /// Standard deviation of the rate.
    deviation: f64,
    /// The same over the volatility.
    root: f64,
    /// Derivative of the deviation by the forward rate, and that rate.
    slope: f64,
    forward: f64,
    shares: Shares,
}

struct Volatilities {
    kind: VolatilityKind,
    each: Vec<OptionVolatility>,
}

/// The value of a [`CapFloor`] and its Greeks, for the whole notional.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct CapFloorValue {
    /// Net present value.
    pub npv: f64,
    /// Strike at which a cap and a floor on these periods are worth the same. `None` once every
    /// payment has been made.
    pub fair_rate: Option<f64>,
    /// With respect to all forward rates at once, at the same discount factors. Multiply by 1e-4
    /// for one basis point.
    pub delta: f64,
    /// Of delta, with respect to all forward rates at once.
    pub gamma: f64,
    /// With respect to all volatilities at once. Multiply by 1e-4 for one basis point of a normal
    /// volatility, or by 0.01 for one percentage point of a lognormal one.
    pub vega: f64,
    /// The options that are not settled, one period after another.
    pub caplets: Vec<CapletValue>,
}

/// The value of the option on the rate of one period. See [`CapFloorValue`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct CapletValue {
    /// First day of the period.
    pub start: Date,
    /// Last day of the period.
    pub end: Date,
    /// Day on which the rate is known.
    pub last_fixing: Date,
    /// Day of payment.
    pub payment: Date,
    /// Forward rate for the period, including what is already known of it.
    pub forward: f64,
    /// Net present value.
    pub npv: f64,
    /// With respect to the forward rate.
    pub delta: f64,
    /// Of delta, with respect to the forward rate.
    pub gamma: f64,
    /// With respect to volatility.
    pub vega: f64,
}

/// Values caps, floors and collars in closed form.
///
/// # Model
///
/// The rate $R_i$ of each period moves around its forward $F_i$, by normally or lognormally
/// distributed amounts, as the [kind](VolatilityKind) of the volatility says. A cap with strike
/// $K$ is worth
///
/// $$ V = N \sum_i P(t_i)\\,\tau_i\\,C(F_i, K, \sigma_i \sqrt{T_i}) $$
///
/// where $P$ is the discount factor at payment, $\tau_i$ the length of the period, and $C$ a call
/// by [Bachelier's formula](crate::bachelier_price) or by [Black's](crate::black_price) without
/// discounting. For floors it is a put.
///
/// # Assumptions
///
/// - Volatility is that of the option's strike, and stays there when rates move.
/// - $T_i$ is the time to the fixing of a term rate. For overnight rates,
///   [`CapletVolatility`] says how volatility falls during a period.
/// - Rates that are known, or that are fixed on the market date, have no time value.
/// - Payments on or before the discount curve's reference date are excluded.
/// - No convexity correction is made for the payment lag.
///
/// # Method
///
/// Closed form for each period. The option out of the money is computed, and its counterpart comes
/// from put-call parity.
///
/// # References
///
/// Black (1976), "The pricing of commodity contracts". Bachelier (1900), "Théorie de la
/// spéculation". Lyashenko and Mercurio (2019), "Looking forward to backward-looking rates".
///
/// # QuantLib counterpart
///
/// `BlackCapFloorEngine` and `BachelierCapFloorEngine`, and for overnight rates
/// `BlackCompoundingOvernightIndexedCouponPricer` and
/// `BlackAveragingOvernightIndexedCouponPricer`.
///
/// # Tolerance
///
/// Matches QuantLib 1.44.1 within 1e-12 of the notional.
///
/// # Example
///
/// See [`CapFloor`].
#[derive(Debug, Clone, Copy, Default)]
pub struct CapFloorEngine;

impl PricingEngine<CapFloor> for CapFloorEngine {
    type Output = CapFloorValue;

    fn price(&self, instrument: &CapFloor, market: &Market) -> Result<CapFloorValue> {
        let plan = instrument.plan(market)?;
        let volatilities = instrument.volatilities(&plan, market)?;
        Ok(instrument.risks(&plan, &volatilities, market)?.0)
    }
}

impl crate::Instrument for CapFloor {
    fn npv(&self, market: &Market) -> Result<f64> {
        CapFloor::npv(self, market)
    }

    fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
        CapFloor::quote_sensitivities(self, market, curve)
    }
}
