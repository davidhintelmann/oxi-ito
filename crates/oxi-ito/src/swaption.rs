// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/instruments/swaption.cpp,
// ql/instruments/makeswaption.cpp, ql/pricingengines/swaption/blackswaptionengine.hpp
// Copyright (C) 2001, 2002, 2003 Sadruddin Rejeb
// Copyright (C) 2006 Cristina Duminuco
// Copyright (C) 2006 Marco Bianchetti
// Copyright (C) 2006, 2007 StatPro Italia srl
// Copyright (C) 2007, 2008, 2014 Ferdinando Ametrano
// Copyright (C) 2007 Giorgio Facchinetti
// Copyright (C) 2015, 2016, 2017, 2018 Peter Caspers
// Copyright (C) 2017 Paul Giltinan
// Copyright (C) 2017 Werner Kuerzinger
// Copyright (C) 2020 Marcin Rybacki

use oxi_ito_math::{Real, exp, ln};
use oxi_ito_time::{Date, DayCount, Schedule, Tenor, TimeUnit};

use crate::curve::View;
use crate::engine::{self, PricingEngine, clock, gradient};
use crate::plan::{SwapPlan, payment_date};
use crate::swaption_volatility::{Lookup, SwaptionExpiry, rounded_length};
use crate::term_swap::TermPlan;
use crate::{
    Error, Market, OptionKind, OvernightSwap, RateIndex, Result, Side, TermSwap, VolatilityKind,
    bachelier_volatility, black_volatility,
};

/// A swap of a fixed rate against any floating one.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum RateSwap {
    /// Against an overnight rate.
    Overnight(OvernightSwap),
    /// Against a term rate such as EURIBOR.
    Term(TermSwap),
}

impl From<OvernightSwap> for RateSwap {
    fn from(swap: OvernightSwap) -> Self {
        Self::Overnight(swap)
    }
}

impl From<TermSwap> for RateSwap {
    fn from(swap: TermSwap) -> Self {
        Self::Term(swap)
    }
}

/// Calls the same method on either kind of swap.
macro_rules! either {
    ($swap:expr, $name:ident => $body:expr) => {
        match $swap {
            RateSwap::Overnight($name) => $body,
            RateSwap::Term($name) => $body,
        }
    };
}

impl RateSwap {
    /// The floating index.
    pub fn index(&self) -> RateIndex {
        either!(self, s => s.index().into())
    }

    /// Which leg is paid.
    pub fn side(&self) -> Side {
        either!(self, s => s.side())
    }

    /// The notional.
    pub fn notional(&self) -> f64 {
        either!(self, s => s.notional())
    }

    /// The fixed rate.
    pub fn fixed_rate(&self) -> f64 {
        either!(self, s => s.fixed_rate())
    }

    /// The spread over the floating rate.
    pub fn spread(&self) -> f64 {
        either!(self, s => s.spread())
    }

    /// Name of the curve used for discounting.
    pub fn discount_curve(&self) -> &str {
        either!(self, s => s.discount_curve())
    }

    /// Accrual dates of the fixed leg.
    pub fn fixed_schedule(&self) -> &Schedule {
        match self {
            Self::Overnight(s) => s.schedule(),
            Self::Term(s) => s.fixed_schedule(),
        }
    }

    /// Dates on which a period starts on both legs.
    pub(crate) fn starts(&self) -> Vec<Date> {
        let without_end = |s: &Schedule| s.periods().map(|p| p.0).collect::<Vec<_>>();
        let mut starts = without_end(self.fixed_schedule());
        if let Self::Term(swap) = self {
            let floating = without_end(swap.floating_schedule());
            starts.retain(|date| floating.binary_search(date).is_ok());
        }
        starts
    }

    /// The same swap without the periods that start before a date.
    pub(crate) fn from(self, date: Date) -> Result<Self> {
        Ok(either!(self, s => s.from(date)?.into()))
    }

    /// First and last day.
    fn ends(&self) -> (Date, Date) {
        let dates = self.fixed_schedule().dates();
        (dates[0], dates[dates.len() - 1])
    }
}

/// What the holder of a [`Swaption`] gets for exercising it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum SwaptionSettlement {
    /// The swap itself, cleared or not.
    #[default]
    Delivery,
    /// The value of the swap in cash, with payments discounted as a clearing house does. ISDA calls
    /// it collateralized cash price. It is the usual settlement in cash.
    CollateralizedCash,
    /// An amount in cash for which payments are discounted at the swap rate itself. ISDA calls it
    /// par yield curve, unadjusted. It was usual in euros until November 2018.
    ParYieldCash,
}

/// An option to enter a swap on one date.
///
/// An option on a swap that pays the fixed rate is called a payer swaption, and gains when rates
/// rise. One on a swap that receives it is a receiver swaption.
///
/// It holds no market data. The [`Market`] must have the curves that the swap needs and, until the
/// expiry date, a [`SwaptionVolatility`](crate::SwaptionVolatility) for its index.
///
/// ```
/// use oxi_ito::{Date, Market, Side, Swaption, SwaptionVolatility};
/// use oxi_ito::{OvernightIndex::Estr, TermIndex::Euribor6M};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_ois_curve(Estr, &[("1Y", 0.0201), ("20Y", 0.0262)])?
///     .with_term_curve(Euribor6M, "ESTR", &[("DEP-6M", 0.0213), ("20Y", 0.0278)])?
///     .with_swaption_volatility(Euribor6M, SwaptionVolatility::flat(0.0075)?)?;
///
/// // The right to pay 3% for ten years, starting in five.
/// let swaption = Swaption::from_tenors(Euribor6M, today, "5Y".parse()?, "10Y".parse()?)?
///     .with_side(Side::PayFixed)
///     .with_fixed_rate(0.03)?
///     .with_notional(1e6)?
///     .with_discount_curve("ESTR");
/// let value = swaption.price(&market)?;
/// assert!(value.npv > 0.0 && value.delta > 0.0 && value.vega > 0.0);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Swaption {
    swap: RateSwap,
    expiry: Date,
    settlement: SwaptionSettlement,
}

impl Swaption {
    /// An option to enter `swap` on `expiry`, which must not be after the swap starts.
    ///
    /// The swap's notional is that of the option. A negative one means that the option was sold; it does
    /// not exchange the legs.
    pub fn new(swap: impl Into<RateSwap>, expiry: Date) -> Result<Self> {
        let swap = swap.into();
        let (start, _) = swap.ends();
        if expiry > start {
            return Err(Error::invalid(format!(
                "a swaption must expire before its swap starts, but {expiry} is after {start}"
            )));
        }
        Ok(Self {
            swap,
            expiry,
            settlement: SwaptionSettlement::default(),
        })
    }

    /// An option that expires `expiry` after `trade_date`, on a swap of the given `length` that
    /// starts on the usual spot date after that.
    ///
    /// The swap has the defaults of [`OvernightSwap::new`] or [`TermSwap::new`], so a
    /// payer swaption at 0% with a notional of 1. For other terms, such as a payment lag, build the
    /// swap from the dates of [`dates`](Self::dates) and call [`new`](Self::new).
    pub fn from_tenors(
        index: impl Into<RateIndex>,
        trade_date: Date,
        expiry: Tenor,
        length: Tenor,
    ) -> Result<Self> {
        let index = index.into();
        let (expiry, start) = Self::dates(index, trade_date, expiry)?;
        match index {
            RateIndex::Overnight(index) => {
                Self::new(OvernightSwap::starting(index, start, length)?, expiry)
            }
            RateIndex::Term(index) => Self::new(TermSwap::starting(index, start, length)?, expiry),
        }
    }

    /// The expiry date of an option traded on a date, and the start of its swap, on the calendar
    /// of the index.
    ///
    /// ```
    /// use oxi_ito::{Date, OvernightIndex::Sofr, OvernightSwap, Swaption};
    ///
    /// let (expiry, start) = Swaption::dates(Sofr, Date::new(2026, 3, 16)?, "1Y".parse()?)?;
    /// let swap = OvernightSwap::starting(Sofr, start, "10Y".parse()?)?.with_payment_lag(2)?;
    /// let swaption = Swaption::new(swap, expiry)?;
    /// assert_eq!(start.to_string(), "2027-03-18");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn dates(
        index: impl Into<RateIndex>,
        trade_date: Date,
        expiry: Tenor,
    ) -> Result<(Date, Date)> {
        let index = index.into();
        let calendar = index.calendar();
        let date = SwaptionExpiry::After(expiry).date(trade_date, calendar)?;
        Ok((date, calendar.add_business_days(date, index.spot_days())?))
    }

    /// Changes the swap, whose dates stay as they are.
    fn change(
        mut self,
        overnight: impl FnOnce(OvernightSwap) -> Result<OvernightSwap>,
        term: impl FnOnce(TermSwap) -> Result<TermSwap>,
    ) -> Result<Self> {
        self.swap = match self.swap {
            RateSwap::Overnight(s) => overnight(s)?.into(),
            RateSwap::Term(s) => term(s)?.into(),
        };
        Ok(self)
    }

    /// Sets which leg of the swap the holder pays.
    pub fn with_side(mut self, side: Side) -> Self {
        self.swap = either!(self.swap, s => s.with_side(side).into());
        self
    }

    /// Sets the strike, which is the fixed rate of the swap.
    pub fn with_fixed_rate(self, rate: f64) -> Result<Self> {
        self.change(|s| s.with_fixed_rate(rate), |s| s.with_fixed_rate(rate))
    }

    /// Sets the notional. A negative one means that the option was sold.
    pub fn with_notional(self, notional: f64) -> Result<Self> {
        self.change(|s| s.with_notional(notional), |s| s.with_notional(notional))
    }

    /// Discounts on a named curve instead of the index's own.
    pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
        self.swap = either!(self.swap, s => s.with_discount_curve(name).into());
        self
    }

    /// Sets what the holder gets for exercising the option.
    pub fn with_settlement(mut self, settlement: SwaptionSettlement) -> Self {
        self.settlement = settlement;
        self
    }

    /// The same option with the fixed rate at which its swap is worth zero in a market.
    pub fn at_the_money(&self, market: &Market) -> Result<Self> {
        let rate = either!(&self.swap, s => s.price(market)?.fair_rate);
        let rate = rate.ok_or_else(|| {
            Error::OutOfRange("the swap has ended, so it has no forward rate".to_owned())
        })?;
        self.clone().with_fixed_rate(rate)
    }

    /// The swap.
    pub fn swap(&self) -> &RateSwap {
        &self.swap
    }

    /// The day on which the option can be exercised.
    pub fn expiry(&self) -> Date {
        self.expiry
    }

    /// What the holder gets for exercising the option.
    pub fn settlement(&self) -> SwaptionSettlement {
        self.settlement
    }

    /// Values the option with the [`SwaptionEngine`].
    pub fn price(&self, market: &Market) -> Result<SwaptionValue> {
        SwaptionEngine.price(self, market)
    }

    /// Exact derivatives of the NPV with respect to each quote of a curve, for the same volatility
    /// quotes.
    ///
    /// If volatility depends on the distance of the strike from the forward rate, it moves with
    /// that rate, and this is included. [`SwaptionValue::delta`] leaves it out.
    ///
    /// Entries are per unit of quote, in quote order; multiply by 1e-4 for a rate one basis point
    /// higher. If the forecast curve was itself built by discounting on `curve`, that effect is
    /// included.
    pub fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
        if self.expiry < market.as_of() {
            return Ok(vec![0.0; market.quote_count(curve)?]);
        }
        let plan = self.plan(market)?;
        let still = plan.terms(&self.swap, &self.constants(market)?)?;
        let volatility = self.volatility(&still, market)?;
        let names = [self.swap.index().name(), self.swap.discount_curve()];
        gradient(market, curve, names, |views| {
            let terms = plan.terms(&self.swap, views)?;
            let moved = (terms.strike - still.strike) * volatility.by_strike
                + (terms.forward - still.forward) * volatility.by_forward
                + volatility.level;
            self.value(&terms, volatility.kind, moved * volatility.root)
        })
    }

    /// Exact derivatives of the NPV with respect to each volatility quote of the index, in the
    /// order of [`SwaptionVolatility::quotes`](crate::SwaptionVolatility::quotes).
    pub fn volatility_sensitivities(&self, market: &Market) -> Result<Vec<f64>> {
        let index = self.swap.index();
        let mut result = vec![0.0; market.swaption_volatility_surface(index)?.len()];
        if self.expiry <= market.as_of() {
            return Ok(result);
        }
        let terms = (self.plan(market)?).terms(&self.swap, &self.constants(market)?)?;
        let volatility = self.volatility(&terms, market)?;
        let vega = self.risks(&terms, &volatility)?.vega;
        for (quote, share) in volatility.shares {
            result[quote] += share * vega;
        }
        Ok(result)
    }

    /// The volatility at which the option is worth `price`.
    ///
    /// Time is measured as the market's volatilities for the index measure it, or in ACT/365F if
    /// it has none. The sign of `price` follows that of the notional. Dealers often quote a
    /// premium that is paid when the swap starts: multiply it by the discount factor to that date
    /// first.
    pub fn implied_volatility(
        &self,
        market: &Market,
        price: f64,
        kind: VolatilityKind,
    ) -> Result<f64> {
        let years = self.years(market);
        if self.expiry <= market.as_of() || years <= 0.0 {
            return Err(Error::OutOfRange(format!(
                "the option expired on {}, so its price implies no volatility",
                self.expiry
            )));
        }
        let notional = self.swap.notional();
        if notional == 0.0 {
            return Err(Error::invalid("a notional of zero implies no volatility"));
        }
        let terms = (self.plan(market)?).terms(&self.swap, &self.constants(market)?)?;
        let price = price / notional;
        let option = self.option();
        let Terms {
            forward,
            strike,
            annuity,
            ..
        } = terms;
        match kind.check()? {
            VolatilityKind::Normal => {
                bachelier_volatility(option, price, forward, strike, years, annuity)
            }
            VolatilityKind::Lognormal { shift } => {
                let (forward, strike) = (forward + shift, strike + shift);
                black_volatility(option, price, forward, strike, years, annuity)
            }
        }
    }

    fn option(&self) -> OptionKind {
        match self.swap.side() {
            Side::PayFixed => OptionKind::Call,
            Side::ReceiveFixed => OptionKind::Put,
        }
    }

    fn years(&self, market: &Market) -> f64 {
        match market.swaptions(self.swap.index()) {
            Some(placed) => placed.years(self.expiry),
            None => DayCount::Actual365Fixed.year_fraction(market.as_of(), self.expiry),
        }
    }

    fn constants<'a>(&self, market: &'a Market) -> Result<[View<'a, f64>; 2]> {
        Ok([
            View::Constant(market.curve(self.swap.index().name())?),
            View::Constant(market.curve(self.swap.discount_curve())?),
        ])
    }

    fn plan(&self, market: &Market) -> Result<Plan> {
        let forecast = market.curve(self.swap.index().name())?;
        let discount = market.curve(self.swap.discount_curve())?;
        let legs = match &self.swap {
            RateSwap::Overnight(s) => {
                PlannedLegs::Overnight(engine::plan(s, market, forecast, discount)?)
            }
            RateSwap::Term(s) => PlannedLegs::Term(TermPlan::new(
                s,
                market.as_of(),
                market.fixings(s.index().into()),
                clock(forecast),
                clock(discount),
            )?),
        };
        let start = self.swap.ends().0;
        let par_yield = match self.settlement {
            SwaptionSettlement::ParYieldCash => Some(self.par_yield()?),
            _ => None,
        };
        Ok(Plan {
            legs,
            start: clock(discount).time(start),
            par_yield,
        })
    }

    fn par_yield(&self) -> Result<ParYield> {
        let schedule = self.swap.fixed_schedule();
        let start = self.swap.ends().0;
        let mut payments = Vec::with_capacity(schedule.dates().len());
        for (from, to) in schedule.periods() {
            let (day_count, paid) = match &self.swap {
                RateSwap::Overnight(s) => (
                    s.index().day_count(),
                    payment_date(s.index(), to, s.payment_lag())?,
                ),
                RateSwap::Term(s) => (s.fixed_day_count(), to),
            };
            payments.push((
                day_count.year_fraction(from, to),
                day_count.year_fraction(start, paid),
            ));
        }
        let step = schedule.step().map(|s| (s.count(), s.unit()));
        let frequency = match step {
            Some((months, TimeUnit::Months)) if (1..=12).contains(&months) => {
                12.0 / f64::from(months)
            }
            Some((1, TimeUnit::Years)) => 1.0,
            _ => {
                return Err(Error::Unsupported(
                    "settlement by the par yield needs fixed payments every 1 to 12 months"
                        .to_owned(),
                ));
            }
        };
        Ok(ParYield {
            payments,
            frequency,
        })
    }

    fn volatility(&self, terms: &Terms<f64>, market: &Market) -> Result<Volatility> {
        if self.expiry <= market.as_of() {
            return Ok(Volatility::default()); // it is exercised today or not at all
        }
        let placed = market.placed_swaptions(self.swap.index())?;
        let (start, end) = self.swap.ends();
        let found = placed.locate(Lookup {
            expiry: self.expiry,
            length: rounded_length(start, end),
            strike: terms.strike,
            forward: terms.forward,
        })?;
        Ok(Volatility {
            kind: placed.surface.kind(),
            level: found.level,
            root: placed.years(self.expiry).max(0.0).sqrt(),
            by_strike: found.by_strike,
            by_forward: found.by_forward,
            shares: found.shares,
        })
    }

    /// Net present value in any number type.
    fn value<T: Real>(&self, terms: &Terms<T>, kind: VolatilityKind, deviation: T) -> Result<T> {
        let still = terms.strike.value();
        // A spread on the floating rate makes the strike move with rates. Both formulas give the
        // same value for a fixed strike and a forward rate that moves instead.
        let (forward, scale) = match kind {
            VolatilityKind::Lognormal { shift }
                if still + shift > 0.0 && deviation.value() > 0.0 =>
            {
                let scale = (terms.strike + shift) / (still + shift);
                ((terms.forward + shift) / scale - shift, scale)
            }
            _ => (terms.forward - (terms.strike - still), T::from(1.0)),
        };
        let one = kind.value(self.option(), forward, still, deviation)?;
        Ok(one * scale * terms.annuity * self.swap.notional())
    }

    fn risks(&self, terms: &Terms<f64>, volatility: &Volatility) -> Result<SwaptionValue> {
        let notional = self.swap.notional();
        let deviation = volatility.level * volatility.root;
        let (forward, strike) = (terms.forward, terms.strike);
        let s = (volatility.kind).slopes(self.option(), forward, strike, deviation)?;
        let [annuity, once, twice] = terms.annuities;
        let npv = notional * annuity * s.value;
        Ok(SwaptionValue {
            npv,
            forward_premium: npv / terms.start,
            forward: Some(forward),
            strike,
            annuity: notional * annuity,
            volatility: volatility.level,
            delta: notional * (annuity * s.forward + once * s.value),
            gamma: notional
                * (annuity * s.forward_twice + 2.0 * once * s.forward + twice * s.value),
            vega: notional * annuity * s.deviation * volatility.root,
        })
    }

    /// The value alone, for batches.
    pub(crate) fn npv(&self, market: &Market) -> Result<f64> {
        if self.expiry < market.as_of() {
            return Ok(0.0);
        }
        let terms = (self.plan(market)?).terms(&self.swap, &self.constants(market)?)?;
        let volatility = self.volatility(&terms, market)?;
        self.value(&terms, volatility.kind, volatility.level * volatility.root)
    }
}

/// Forward rate of a swap of the given length, for an option that expires on a date.
pub(crate) fn forward_rate(
    market: &Market,
    index: RateIndex,
    expiry: Date,
    length: Tenor,
    discount_curve: Option<&str>,
) -> Result<f64> {
    let start = (index.calendar()).add_business_days(expiry, index.spot_days())?;
    let swap: RateSwap = match index {
        RateIndex::Overnight(index) => OvernightSwap::starting(index, start, length)?.into(),
        RateIndex::Term(index) => TermSwap::starting(index, start, length)?.into(),
    };
    let mut option = Swaption::new(swap, expiry)?;
    if let Some(name) = discount_curve {
        option = option.with_discount_curve(name);
    }
    Ok(option.at_the_money(market)?.swap.fixed_rate())
}

#[derive(Debug, Clone)]
enum PlannedLegs {
    Overnight(SwapPlan),
    Term(TermPlan),
}

/// Fixed payments of a swap, to be discounted at its own rate.
#[derive(Debug, Clone)]
struct ParYield {
    /// Accrual fraction, and years from the start of the swap to payment.
    payments: Vec<(f64, f64)>,
    /// Payments in a year.
    frequency: f64,
}

/// The swap with all date arithmetic done.
#[derive(Debug, Clone)]
struct Plan {
    legs: PlannedLegs,
    /// Start of the swap on the discount curve.
    start: f64,
    par_yield: Option<ParYield>,
}

/// What an option on the swap is worth depends on.
#[derive(Debug, Clone, Copy)]
struct Terms<T> {
    /// Fixed rate at which the swap is worth zero, without its spread.
    forward: T,
    /// Fixed rate, less what the spread is worth.
    strike: T,
    /// Value of 1 a year on the fixed dates, as the settlement measures it.
    annuity: T,
    /// The annuity and its first two derivatives with respect to the forward rate, at the same
    /// discount factors.
    annuities: [f64; 3],
    /// Discount factor to the start of the swap.
    start: f64,
}

impl Plan {
    fn terms<T: Real>(
        &self,
        swap: &RateSwap,
        [forecast, discount]: &[View<T>; 2],
    ) -> Result<Terms<T>> {
        let (fixed, floating, ratio) = match &self.legs {
            PlannedLegs::Overnight(plan) => {
                let legs = plan.legs(forecast, discount)?;
                (legs.annuity, legs.overnight, None)
            }
            PlannedLegs::Term(plan) => {
                let legs = plan.legs(forecast, discount)?;
                let ratio = legs.floating_annuity / legs.fixed_annuity;
                (legs.fixed_annuity, legs.floating, Some(ratio))
            }
        };
        let forward = floating / fixed;
        let (rate, spread) = (swap.fixed_rate(), swap.spread());
        let strike = match ratio {
            Some(ratio) if spread != 0.0 => ratio * -spread + rate,
            _ => T::from(rate - spread),
        };
        let start = discount.discount(self.start)?;
        let (annuity, annuities) = match &self.par_yield {
            None => (fixed, [fixed.value(), 0.0, 0.0]),
            Some(payments) => {
                let (annuity, slopes) = payments.annuity(forward)?;
                (annuity * start, slopes.map(|s| s * start.value()))
            }
        };
        Ok(Terms {
            forward,
            strike,
            annuity,
            annuities,
            start: start.value(),
        })
    }
}

impl ParYield {
    /// Value of 1 a year, discounted at `rate` to the start of the swap, with its first two
    /// derivatives.
    fn annuity<T: Real>(&self, rate: T) -> Result<(T, [f64; 3])> {
        let growth = rate / self.frequency + 1.0;
        let still = growth.value();
        if still <= 0.0 {
            return Err(Error::OutOfRange(format!(
                "a swap rate of {} cannot be used for discounting",
                rate.value()
            )));
        }
        let (log, step) = (ln(still), 1.0 / self.frequency);
        let mut slopes = [0.0; 3];
        for &(accrual, time) in &self.payments {
            let paid = accrual * exp(-log * self.frequency * time);
            slopes[0] += paid;
            slopes[1] -= paid * time / still;
            slopes[2] += paid * time * (time + step) / (still * still);
        }
        Ok(((rate - rate.value()) * slopes[1] + slopes[0], slopes))
    }
}

#[derive(Debug, Default)]
struct Volatility {
    kind: VolatilityKind,
    level: f64,
    /// Root of the time over which it acts.
    root: f64,
    /// Slopes with respect to the strike and to the forward rate.
    by_strike: f64,
    by_forward: f64,
    shares: Vec<(usize, f64)>,
}

/// The value of a [`Swaption`] and its Greeks, for the whole notional.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct SwaptionValue {
    /// Net present value.
    pub npv: f64,
    /// The same value as a premium paid when the swap starts, which is how dealers often quote it.
    pub forward_premium: f64,
    /// Forward rate of the swap, without any spread on its floating rate. `None` after expiry.
    pub forward: Option<f64>,
    /// Fixed rate less what the spread is worth, which is what the forward rate is compared to.
    pub strike: f64,
    /// Value of one unit of rate paid on the fixed dates, as the settlement measures it.
    pub annuity: f64,
    /// Volatility of the forward rate at this strike. Zero from the expiry date on.
    pub volatility: f64,
    /// With respect to the forward rate, at the same discount factors and volatility. Multiply by
    /// 1e-4 for one basis point.
    pub delta: f64,
    /// Of delta, with respect to the forward rate.
    pub gamma: f64,
    /// With respect to volatility. Multiply by 1e-4 for one basis point of a normal volatility, or
    /// by 0.01 for one percentage point of a lognormal one.
    pub vega: f64,
}

/// Values swaptions in closed form.
///
/// # Model
///
/// The forward rate $F$ of the swap moves by normally or lognormally distributed amounts, as the
/// [kind](VolatilityKind) of the volatility says. A payer swaption with strike $K$ is worth
///
/// $$ V = N A\\,C(F, K, \sigma \sqrt{T}), \quad A = \sum_i P(t_i)\\,\tau_i $$
///
/// where $C$ is a call by [Bachelier's formula](crate::bachelier_price) or by
/// [Black's](crate::black_price) without discounting, and $A$ the annuity: the value of 1 a year on
/// the dates of the fixed leg. For receiver swaptions it is a put.
///
/// For settlement by the par yield, payments are discounted at the swap rate instead, with $m$
/// payments a year at times $t_i$ after the start $t_0$:
///
/// $$ A = P(t_0) \sum_i \tau_i \left( 1 + \frac{F}{m} \right)^{-m\\,(t_i - t_0)} $$
///
/// # Assumptions
///
/// - Volatility is that of the strike, as [`SwaptionVolatility`](crate::SwaptionVolatility)
///   describes.
/// - Delivery and the collateralized cash price have the same value, because both discount on the
///   swap's curve.
/// - Cash is paid on the day on which the swap would start.
/// - A spread on the floating rate moves the strike by its value as a fixed rate. It is exact for
///   overnight swaps, whose legs pay together. For term rates the ratio of the two annuities is
///   taken as known.
/// - On the expiry date, the option is exercised if that pays. Later it is worth nothing, because
///   the swap or the cash is a position of its own.
///
/// For the par yield the formula is a market convention and not free of arbitrage. At the forward
/// rate it gives a payer and a receiver swaption the same value, while models that also fit
/// swaptions settled by delivery do not.
///
/// # Method
///
/// Closed form. The option out of the money is computed, and its counterpart comes from put-call
/// parity.
///
/// # References
///
/// Black (1976), "The pricing of commodity contracts". Bachelier (1900), "Théorie de la
/// spéculation". ISDA (2020), "Swaptions: settlement and consequences of discounting changes", for
/// the settlements.
///
/// # QuantLib counterpart
///
/// `BlackSwaptionEngine` and `BachelierSwaptionEngine`. Their delta leaves out that the par yield's
/// annuity changes with the forward rate.
///
/// # Tolerance
///
/// Matches QuantLib 1.44.1 within 1e-12 of the notional.
///
/// # Example
///
/// See [`Swaption`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SwaptionEngine;

impl PricingEngine<Swaption> for SwaptionEngine {
    type Output = SwaptionValue;

    fn price(&self, option: &Swaption, market: &Market) -> Result<SwaptionValue> {
        if option.expiry < market.as_of() {
            return Ok(SwaptionValue {
                strike: option.swap.fixed_rate(),
                ..SwaptionValue::default()
            });
        }
        let terms = (option.plan(market)?).terms(&option.swap, &option.constants(market)?)?;
        let volatility = option.volatility(&terms, market)?;
        option.risks(&terms, &volatility)
    }
}

impl crate::Instrument for Swaption {
    fn npv(&self, market: &Market) -> Result<f64> {
        Swaption::npv(self, market)
    }

    fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
        Swaption::quote_sensitivities(self, market, curve)
    }
}
