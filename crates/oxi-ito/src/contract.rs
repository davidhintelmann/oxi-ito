// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! What all options on one underlying share: names, dates, discounting and the
//! step from a formula to a value with its sensitivities.

use oxi_ito_math::ln;
use oxi_ito_math::{Curved, Dual, Real};
use oxi_ito_time::Date;

use crate::bootstrap::WIDTH;
use crate::curve::View;
use crate::engine::gradient;
use crate::error::finite;
use crate::finite_difference::{FiniteDifferenceEngine, no_quotes};
use crate::heston::{self, ALL, Law, law};
use crate::path::Forward;
use crate::quanto::Quanto;
use crate::underlying::Dividends;
use crate::{Error, Market, OptionValue, Result, Underlying, Volatility};

/// Checks a strike, a barrier or another price level.
pub(crate) fn check_level(name: &str, level: f64) -> Result<f64> {
    if level > 0.0 && level.is_finite() {
        Ok(level)
    } else {
        Err(Error::invalid(format!(
            "{name} must be above zero, got {level}"
        )))
    }
}

/// The terms that do not depend on the kind of option.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Contract {
    pub(crate) underlying: String,
    pub(crate) expiry: Date,
    pub(crate) quantity: f64,
    pub(crate) discount_curve: Option<String>,
    /// Set if the option is to be valued on a grid.
    pub(crate) engine: Option<FiniteDifferenceEngine>,
    /// Set if the option is paid in another currency than its underlying's.
    pub(crate) quanto: Option<Quanto>,
    /// Dates on which prices are looked at, in order, if they were given.
    pub(crate) watched: Option<Vec<Date>>,
}

/// The market as a formula sees it, on the day the spot price is paid.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Terms<T> {
    pub(crate) spot: T,
    /// Logarithm of the forward over the spot price.
    pub(crate) carry: T,
    /// Minus the logarithm of the discount factor from the spot date to settlement.
    pub(crate) interest: T,
    /// Standard deviation of the logarithm of the price at expiry.
    pub(crate) deviation: T,
    /// Standard deviation from one weekday to the next.
    pub(crate) daily: T,
    /// Slope of the deviation in the strike.
    pub(crate) skew: T,
}

/// A value for one unit, in any number type.
pub(crate) trait Formula {
    /// Strike of the volatility to use, given the spot price.
    fn volatility_strike(&self, spot: f64) -> f64;

    /// Whether the value depends on the slope of the volatility in the strike.
    fn needs_skew(&self) -> bool {
        false
    }

    fn value<T: Real>(&self, terms: &Terms<T>) -> Result<T>;

    /// Whether [`under`](Self::under) has a value.
    fn has_law(&self) -> bool {
        false
    }

    /// The value at expiry given the distribution of the price then, if that is all it
    /// depends on.
    fn under<T: Real>(&self, _forward: T, _law: &Law<T>) -> Option<T> {
        None
    }
}

/// An error for contracts that need more than the distribution of the price at expiry.
pub(crate) fn refuse_model(market: &Market, name: &str, what: &str) -> Result<()> {
    if market.volatility_surface(name)?.says_how() {
        return Err(Error::Unsupported(format!(
            "{name:?} has the volatility of a Heston model, under which {what}"
        )));
    }
    Ok(())
}

/// First derivatives of a value for the whole quantity.
pub(crate) struct Exposure {
    pub(crate) value: f64,
    /// With respect to [`Terms::carry`].
    pub(crate) carry: f64,
    /// With respect to [`Terms::interest`].
    pub(crate) interest: f64,
    /// With respect to the volatility at the strike.
    pub(crate) vega: f64,
    /// With respect to the slope of the volatility in the strike.
    pub(crate) skew: f64,
}

/// Distance between the strikes used for the slope of the volatility, as a share of
/// the strike.
const APART: f64 = 1e-4;

/// Market data for one option.
struct Setting<'a> {
    underlying: &'a Underlying,
    /// Day on which the option is settled.
    end: Date,
    /// Discount factor to the day on which the spot price is paid.
    initial: f64,
    carry: f64,
    interest: f64,
    volatility: f64,
    skew: f64,
    /// Years up to expiry, as the volatility measures them.
    years: f64,
    /// Square root of the years from one weekday to the next.
    root_day: f64,
    /// How much the carry falls for each unit of deviation, for payouts in another
    /// currency.
    pull: f64,
    /// What cash dividends take off the forward, for models only.
    paid: f64,
}

/// Whether a day, counted from 1970-01-01, is a weekday.
pub(crate) fn is_weekday(day: i32) -> bool {
    // That day was a Thursday.
    (day + 3).rem_euclid(7) < 5
}

/// Weekdays after one date, up to and including another.
fn weekdays(from: Date, to: Date) -> i32 {
    // 1970-01-01 was a Thursday. Counts weekdays up to a day.
    let count = |date: Date| {
        let days = date.unix_days() + 3;
        5 * days.div_euclid(7) + (days.rem_euclid(7) + 1).min(5)
    };
    count(to) - count(from)
}

const DIRECTIONS: usize = 5;

impl Contract {
    pub(crate) fn new(underlying: impl Into<String>, expiry: Date) -> Self {
        Self {
            underlying: underlying.into(),
            expiry,
            quantity: 1.0,
            discount_curve: None,
            engine: None,
            quanto: None,
            watched: None,
        }
    }

    /// Looks at prices on these dates only.
    pub(crate) fn watch(&mut self, dates: &[Date]) -> Result<()> {
        let mut dates = dates.to_vec();
        dates.sort_unstable();
        match dates.last() {
            None => {
                return Err(Error::invalid(
                    "give at least one date to look at the price",
                ));
            }
            Some(&last) if last > self.expiry => {
                return Err(Error::invalid(format!(
                    "the price is looked at on {last}, after the expiry {}",
                    self.expiry
                )));
            }
            Some(_) => {}
        }
        if let Some(pair) = dates.windows(2).find(|p| p[0] == p[1]) {
            return Err(Error::invalid(format!(
                "the date {} is given twice",
                pair[0]
            )));
        }
        self.watched = Some(dates);
        Ok(())
    }

    /// Whether today's price counts, if dates were given.
    pub(crate) fn watches_today(&self, market: &Market) -> Option<bool> {
        let dates = self.watched.as_ref()?;
        Some(dates.contains(&market.as_of()))
    }

    /// Days from now on which prices are looked at. If no dates were given, `daily` says
    /// whether that is every weekday after today and expiry, or all the time.
    pub(crate) fn looks(&self, market: &Market, daily: bool) -> Result<Vec<i32>> {
        let today = market.as_of().unix_days();
        let end = self.expiry.unix_days() - today;
        match &self.watched {
            Some(dates) => {
                let days = dates.iter().map(|d| d.unix_days() - today);
                Ok(days.filter(|&d| d >= 0).collect())
            }
            None if daily => Ok((1..=end)
                .filter(|&d| d == end || is_weekday(today + d))
                .collect()),
            None => Err(Error::Unsupported(
                "prices that are watched all the time cannot be simulated; use the closed form \
                 or the FiniteDifferenceEngine, or give dates"
                    .to_owned(),
            )),
        }
    }

    pub(crate) fn set_quantity(&mut self, quantity: f64) -> Result<()> {
        self.quantity = finite("quantity", quantity)?;
        Ok(())
    }

    /// Name of the curve on which the option is discounted.
    pub(crate) fn curve_name<'a>(
        &'a self,
        market: &'a Market,
        underlying: &'a Underlying,
    ) -> Result<&'a str> {
        match (&self.discount_curve, &self.quanto) {
            (Some(name), _) => Ok(name),
            (None, None) => Ok(underlying.discount_curve()),
            (None, Some(quanto)) => quanto.curve_name(market),
        }
    }

    /// The grid to use, if there is one or if only a grid will do.
    pub(crate) fn grid(&self, market: &Market) -> Result<Option<FiniteDifferenceEngine>> {
        // On its last day an option is worth its payoff.
        if self.expiry <= market.as_of() {
            let dated = self.watched.is_some() && self.expiry == market.as_of();
            return Ok(dated.then(FiniteDifferenceEngine::default));
        }
        if self.engine.is_some() {
            return Ok(self.engine);
        }
        if self.watched.is_some() || self.model(market).is_some() || self.is_blended(market) {
            return Ok(Some(FiniteDifferenceEngine::default()));
        }
        let paid = self.pays_cash(market, market.underlying(&self.underlying)?);
        Ok(paid.then(FiniteDifferenceEngine::default))
    }

    /// For options that always have a grid.
    pub(crate) fn no_closed_form<T>(&self, _: &Market) -> Result<T> {
        Err(Error::Unsupported(
            "this option needs the FiniteDifferenceEngine".to_owned(),
        ))
    }

    /// An error if the underlying pays cash dividends, for closed forms.
    pub(crate) fn refuse_cash(&self, market: &Market, underlying: &Underlying) -> Result<()> {
        if self.pays_cash(market, underlying) {
            return Err(Error::Unsupported(format!(
                "{:?} pays cash dividends before expiry, for which there is no closed form; \
                 options that have one can use the FiniteDifferenceEngine",
                self.underlying
            )));
        }
        Ok(())
    }

    /// Whether the underlying pays cash dividends before the option expires.
    fn pays_cash(&self, market: &Market, underlying: &Underlying) -> bool {
        let mut paid = underlying.cash_dividends_between(market.as_of(), self.expiry);
        paid.next().is_some()
    }

    /// Market data without the volatility.
    fn setting_without_volatility<'a>(&self, market: &'a Market) -> Result<Setting<'a>> {
        let underlying = market.underlying(&self.underlying)?;
        let end = underlying.settlement(self.expiry)?;
        let discount = market.curve(self.curve_name(market, underlying)?)?;
        let initial = match underlying.pair() {
            None => 1.0,
            Some(_) => discount.discount(underlying.spot_date(market)?)?,
        };
        let growth = underlying.discount_from_spot(market, underlying.discount_curve(), end)?;
        let years = market.volatility_years(&self.underlying, self.expiry);
        let days = weekdays(market.as_of(), self.expiry).max(1);
        Ok(Setting {
            underlying,
            end,
            initial,
            carry: ln(underlying.dividend_discount(market, end)? / growth),
            interest: -ln(discount.discount(end)? / initial),
            volatility: 0.0,
            skew: 0.0,
            years,
            root_day: (years / f64::from(days)).sqrt(),
            pull: 0.0,
            paid: 0.0,
        })
    }

    fn setting<'a>(&self, formula: &impl Formula, market: &'a Market) -> Result<Setting<'a>> {
        self.refuse_cash(market, market.underlying(&self.underlying)?)?;
        let mut set = self.setting_without_volatility(market)?;
        if !formula.has_law() && self.expiry > market.as_of() {
            refuse_model(
                market,
                &self.underlying,
                "this option needs the MonteCarloEngine",
            )?;
        }
        let strike = formula.volatility_strike(set.underlying.spot());
        let at = |strike| market.volatility(&self.underlying, self.expiry, Some(strike));
        set.volatility = at(strike)?;
        if let Some(pull) = self.pull(market)? {
            set.pull = pull.size();
        }
        if formula.needs_skew() {
            let change = at(strike * (1.0 + APART))? - at(strike * (1.0 - APART))?;
            set.skew = change / (2.0 * APART * strike);
        }
        Ok(set)
    }

    /// Inputs of a formula at no volatility, and the discount factor to the day on
    /// which the spot price is paid.
    pub(crate) fn rates(&self, market: &Market) -> Result<(Terms<f64>, f64)> {
        self.refuse_cash(market, market.underlying(&self.underlying)?)?;
        let set = self.setting_without_volatility(market)?;
        Ok((set.terms(|x, _| x), set.initial))
    }

    /// The model of the price, if the option is to be valued by it. Payouts in another
    /// currency take the volatility that it gives instead.
    pub(crate) fn model<'a>(&self, market: &'a Market) -> Option<&'a Volatility> {
        if self.quanto.is_some() || self.expiry <= market.as_of() {
            return None;
        }
        // If there is none, the usual way finds out what is missing first.
        let surface = market.volatility_surface(&self.underlying).ok();
        surface.filter(|s| s.is_model())
    }

    /// Market data for a value under a model. Such a model describes the price without the
    /// known value of the cash dividends up to expiry, as quotes by strike do.
    fn modelled_setting<'a>(&self, market: &'a Market) -> Result<Setting<'a>> {
        let mut set = self.setting_without_volatility(market)?;
        if self.pays_cash(market, set.underlying) {
            let forward = Forward::new(market, &self.underlying, self.expiry)?;
            set.paid = forward.value * (forward.lever - 1.0);
        }
        Ok(set)
    }

    /// Derivative with respect to a shift of the rates that decide growth, of which `years`
    /// gives the length up to a date, given that with respect to the carry.
    fn follow_growth(
        &self,
        market: &Market,
        set: &Setting,
        carry: f64,
        years: impl Fn(Date) -> Result<f64>,
    ) -> Result<f64> {
        let whole = years(set.end)?;
        let mut total = carry * whole;
        if set.paid != 0.0 {
            // Dividends only grow from their dates on.
            let forward = Forward::new(market, &self.underlying, self.expiry)?;
            for &(date, share) in &forward.paid {
                total -= carry * (share / forward.lever) * (whole - years(date)?);
            }
        }
        Ok(total)
    }

    /// Whether a surface and a model together say how the price moves.
    fn is_blended(&self, market: &Market) -> bool {
        let surface = market.volatility_surface(&self.underlying);
        surface.is_ok_and(|s| s.says_how() && !s.is_model())
    }

    /// Whether an option that only depends on the price at expiry has its value from a model,
    /// although there are cash dividends, or from a surface to which a model adds nothing here.
    pub(crate) fn is_modelled(&self, market: &Market) -> bool {
        let is_quoted = || {
            let underlying = market.underlying(&self.underlying);
            self.is_blended(market) && underlying.is_ok_and(|u| !self.pays_cash(market, u))
        };
        self.engine.is_none()
            && self.watched.is_none()
            && (self.model(market).is_some() || is_quoted())
    }

    /// Value under a model, before the discount factor to the day on which the spot price
    /// is paid.
    fn modelled<T: Real>(
        formula: &impl Formula,
        [spot, carry, interest]: [T; 3],
        paid: f64,
        quotes: &[T],
        years: T,
    ) -> Result<T> {
        let forward = spot * carry.exp() - T::from(paid);
        let strike = formula.volatility_strike(spot.value());
        let law = law(quotes, years, -(forward / strike).ln())?;
        let value = formula.under(forward, &law).ok_or_else(|| {
            Error::Unsupported("this option has no closed form under a Heston model".to_owned())
        })?;
        Ok(value * (-interest).exp())
    }

    /// Net present value only.
    pub(crate) fn npv(&self, formula: &impl Formula, market: &Market) -> Result<f64> {
        if self.expiry < market.as_of() {
            return Ok(0.0);
        }
        if let Some(surface) = self.model(market).filter(|_| formula.has_law()) {
            let set = self.modelled_setting(market)?;
            let own = [set.underlying.spot(), set.carry, set.interest];
            let value = Self::modelled(formula, own, set.paid, surface.values(), set.years)?;
            return Ok(self.units() * set.initial * value);
        }
        let set = self.setting(formula, market)?;
        let value = formula.value(&set.terms(|x, _| x))?;
        Ok(self.units() * set.initial * value)
    }

    /// Inputs of a formula.
    pub(crate) fn terms(&self, formula: &impl Formula, market: &Market) -> Result<Terms<f64>> {
        Ok(self.setting(formula, market)?.terms(|x, _| x))
    }

    /// Derivative of the value with respect to [`Setting::pull`].
    pub(crate) fn pull_slope(&self, formula: &impl Formula, market: &Market) -> Result<f64> {
        let set = self.setting(formula, market)?;
        let [_, carry, ..] = self.curved(formula, &set)?.slopes();
        Ok(-self.units() * set.initial * carry * set.volatility * set.years.sqrt())
    }

    fn curved(&self, formula: &impl Formula, set: &Setting) -> Result<Curved<DIRECTIONS>> {
        formula.value(&set.terms(Curved::variable))
    }

    /// Value and Greeks.
    pub(crate) fn price(&self, formula: &impl Formula, market: &Market) -> Result<OptionValue> {
        if self.expiry < market.as_of() {
            return Ok(OptionValue::default());
        }
        if let Some(surface) = self.model(market).filter(|_| formula.has_law()) {
            let set = self.modelled_setting(market)?;
            let own = [set.underlying.spot(), set.carry, set.interest];
            let own: [_; 3] = std::array::from_fn(|i| Curved::<DIRECTIONS>::variable(own[i], i));
            let quotes = heston::shift(surface.values(), Curved::variable(0.0, 3));
            let years = Curved::variable(set.years, 4);
            let value = Self::modelled(formula, own, set.paid, &quotes, years)?;
            let [.., vega, aging] = value.slopes();
            return self.greeks(market, &set, value, vega, aging);
        }
        let set = self.setting(formula, market)?;
        let value = self.curved(formula, &set)?;
        let [_, carry, _, deviation, other] = value.slopes();
        let root = set.years.sqrt();
        let aging = if set.years > 0.0 {
            let spread = deviation * set.volatility * root;
            let skew = if formula.needs_skew() {
                other * set.skew * root
            } else {
                0.0
            };
            // The deviation moves the carry too, which falls evenly over time.
            let pulled = -carry * set.pull * set.volatility * root;
            0.5 * (spread + skew + pulled) / set.years
        } else {
            0.0
        };
        let vega = if formula.needs_skew() {
            deviation * root
        } else {
            deviation * root + other * set.root_day
        };
        self.greeks(market, &set, value, vega, aging)
    }

    /// All Greeks, given the derivatives with respect to volatility and to the time over
    /// which it acts.
    fn greeks(
        &self,
        market: &Market,
        set: &Setting,
        value: Curved<DIRECTIONS>,
        vega: f64,
        aging: f64,
    ) -> Result<OptionValue> {
        let [delta, carry, interest, ..] = value.slopes();
        let scale = self.units() * set.initial;
        let start = set.underlying.spot_date(market)?;
        let theta = if set.years > 0.0 {
            // Rates apply up to delivery and volatility up to expiry.
            let to_expiry = f64::from(self.expiry.unix_days() - market.as_of().unix_days());
            let days = f64::from(set.end.unix_days() - start.unix_days());
            let share = if days > 0.0 { to_expiry / days } else { 0.0 };
            let rates = (carry * set.carry + interest * set.interest) * share;
            -(rates / set.years + aging)
        } else {
            0.0
        };
        let growth = set.underlying.discount_curve();
        let by_growth = self.follow_growth(market, set, carry, |date| {
            set.underlying.years_from_spot(market, growth, date)
        })?;
        let by_dividends = self.follow_growth(market, set, carry, |date| {
            set.underlying.dividend_years(market, date)
        })?;
        let curve = market.curve(self.curve_name(market, set.underlying)?)?;
        let (to_spot, to_end) = match set.underlying.pair() {
            None => (0.0, curve.time(set.end)),
            Some(_) => (curve.time(start), curve.time(set.end)),
        };
        Ok(OptionValue {
            npv: scale * value.value(),
            delta: scale * delta,
            gamma: scale * value.second(),
            vega: scale * vega,
            theta: scale * theta,
            rho: scale * (by_growth + interest * (to_end - to_spot) - to_spot * value.value()),
            dividend_rho: -scale * by_dividends,
        })
    }

    pub(crate) fn exposure(&self, formula: &impl Formula, market: &Market) -> Result<Exposure> {
        if let Some(surface) = self.model(market).filter(|_| formula.has_law()) {
            let set = self.modelled_setting(market)?;
            let own = [set.underlying.spot(), set.carry, set.interest];
            let own: [_; 3] = std::array::from_fn(|i| Dual::<WIDTH>::variable(own[i], i));
            let quotes: Vec<_> = surface.values().iter().map(|&q| Dual::from(q)).collect();
            let value = Self::modelled(formula, own, set.paid, &quotes, set.years.into())?;
            let scale = self.units() * set.initial;
            // Whatever the forward does to the smile is part of the model.
            return Ok(Exposure {
                value: scale * value.value(),
                carry: scale * value.derivative(1),
                interest: scale * value.derivative(2),
                vega: 0.0,
                skew: 0.0,
            });
        }
        let set = self.setting(formula, market)?;
        let value = self.curved(formula, &set)?;
        let [_, carry, interest, deviation, other] = value.slopes();
        let scale = self.units() * set.initial;
        let root = set.years.sqrt();
        let (daily, skew) = if formula.needs_skew() {
            (0.0, other * root)
        } else {
            (other * set.root_day, 0.0)
        };
        Ok(Exposure {
            value: scale * value.value(),
            carry: scale * carry,
            interest: scale * interest,
            vega: scale * (deviation * root + daily),
            skew: scale * skew,
        })
    }

    pub(crate) fn quote_sensitivities(
        &self,
        formula: &impl Formula,
        market: &Market,
        curve: &str,
    ) -> Result<Vec<f64>> {
        if self.expiry < market.as_of() {
            return Ok(vec![0.0; market.quote_count(curve)?]);
        }
        let exposure = self.exposure(formula, market)?;
        let strike = formula.volatility_strike(market.underlying(&self.underlying)?.spot());
        let mut slopes = self.follow_curve(&exposure, strike, market, curve)?;
        self.follow_fx(&mut slopes, market, curve, || {
            self.quanto_risk(formula, market)
        })?;
        Ok(slopes)
    }

    pub(crate) fn volatility_sensitivities(
        &self,
        formula: &impl Formula,
        market: &Market,
    ) -> Result<Vec<f64>> {
        if let Some(surface) = self.model(market).filter(|_| formula.has_law()) {
            let set = self.modelled_setting(market)?;
            let own = [set.underlying.spot(), set.carry, set.interest].map(Dual::<ALL>::from);
            let values = surface.values();
            let quotes: Vec<_> = (values.iter().enumerate())
                .map(|(i, &q)| Dual::variable(q, i))
                .collect();
            let value = Self::modelled(formula, own, set.paid, &quotes, set.years.into())?;
            let scale = self.units() * set.initial;
            return Ok((0..values.len())
                .map(|i| scale * value.derivative(i))
                .collect());
        }
        let strike = formula.volatility_strike(market.underlying(&self.underlying)?.spot());
        self.follow_volatility(strike, market, || self.exposure(formula, market))
    }

    /// Volatility at the strike and its slope there, weighted by an exposure.
    fn weighted_volatility<T: Real>(
        exposure: &Exposure,
        strike: f64,
        at: impl Fn(f64) -> Result<T>,
    ) -> Result<T> {
        let mut total = at(strike)? * exposure.vega;
        if exposure.skew != 0.0 {
            let slope = at(strike * (1.0 + APART))? - at(strike * (1.0 - APART))?;
            total += slope * (exposure.skew / (2.0 * APART * strike));
        }
        Ok(total)
    }

    /// Derivatives with respect to the quotes of a curve, given those with respect
    /// to what the curve decides.
    pub(crate) fn follow_curve(
        &self,
        exposure: &Exposure,
        strike: f64,
        market: &Market,
        curve: &str,
    ) -> Result<Vec<f64>> {
        let name = &self.underlying;
        let underlying = market.underlying(name)?;
        let surface = market.volatility_surface(name)?;
        let growth = underlying.discount_curve();
        let dividends = match underlying.dividends() {
            Dividends::Yield(_) => growth,
            Dividends::Curve(name) => name,
        };
        let names = [growth, dividends, self.curve_name(market, underlying)?];
        let own = |i: usize, date: Date| Ok::<_, Error>(market.curve(names[i])?.time(date));
        let (start, end) = (
            underlying.spot_date(market)?,
            underlying.settlement(self.expiry)?,
        );
        let ends = [own(0, end)?, own(1, end)?, own(2, end)?];
        let starts = [own(0, start)?, own(1, start)?, own(2, start)?];
        let is_fx = underlying.pair().is_some();
        gradient(market, curve, names, |views| {
            // Discount factor from the spot date, which for most underlyings is today.
            let from_spot = |i: usize, time: f64| -> Result<Dual<WIDTH>> {
                let whole = View::discount(&views[i], time)?;
                Ok(if is_fx {
                    whole / View::discount(&views[i], starts[i])?
                } else {
                    whole
                })
            };
            let kept = |settlement: Date, time: f64| match underlying.dividends() {
                Dividends::Yield(_) => underlying
                    .dividend_discount(market, settlement)
                    .map(Dual::from),
                Dividends::Curve(_) => from_spot(1, time),
            };
            let ratio = kept(end, ends[1])? / from_spot(0, ends[0])?;
            // Only the slopes of the result count.
            let by_ratio = exposure.carry / ratio.value();
            let mut total = ratio * by_ratio;
            // Only models get here with cash dividends.
            for (date, amount) in underlying.cash_dividends_between(market.as_of(), self.expiry) {
                let growth = kept(date, own(1, date)?)? / from_spot(0, own(0, date)?)?;
                total += ratio / growth * (-amount / underlying.spot() * by_ratio);
            }
            let discount = from_spot(2, ends[2])?;
            total += discount * (-exposure.interest / discount.value());
            if is_fx {
                let initial = View::discount(&views[2], starts[2])?;
                total += initial * (exposure.value / initial.value());
            }
            if surface.follows_forward() && (exposure.vega, exposure.skew) != (0.0, 0.0) {
                let quotes: Vec<_> = surface.values().iter().map(|&q| Dual::from(q)).collect();
                let kept = |expiry: Date| {
                    let date = underlying.settlement(expiry)?;
                    kept(date, own(1, date)?)
                };
                let forward = || Ok(ratio * underlying.spot());
                total += Self::weighted_volatility(exposure, strike, |strike| {
                    let strike = Some(strike);
                    market.volatility_in(name, self.expiry, strike, &quotes, true, &forward, &kept)
                })?;
            }
            Ok(total)
        })
    }

    /// Derivatives with respect to the quotes of the volatility.
    pub(crate) fn follow_volatility(
        &self,
        strike: f64,
        market: &Market,
        exposure: impl FnOnce() -> Result<Exposure>,
    ) -> Result<Vec<f64>> {
        let name = &self.underlying;
        let surface = market.volatility_surface(name)?;
        if surface.is_custom() {
            return Err(no_quotes(name));
        }
        let values = surface.values();
        if self.expiry < market.as_of() {
            return Ok(vec![0.0; values.len()]);
        }
        let exposure = exposure()?;
        let underlying = market.underlying(name)?;
        let forward = || Ok(market.option_forward(name, self.expiry)?.into());
        let kept = |expiry: Date| -> Result<Dual<WIDTH>> {
            let date = underlying.settlement(expiry)?;
            Ok(underlying.dividend_discount(market, date)?.into())
        };
        let mut result = Vec::with_capacity(values.len() + WIDTH);
        for first in (0..values.len()).step_by(WIDTH) {
            let lift = |(i, &q): (usize, &f64)| match i.checked_sub(first) {
                Some(k) if k < WIDTH => Dual::variable(q, k),
                _ => Dual::from(q),
            };
            let quotes: Vec<_> = values.iter().enumerate().map(lift).collect();
            let total = Self::weighted_volatility(&exposure, strike, |strike| {
                let strike = Some(strike);
                market.volatility_in(name, self.expiry, strike, &quotes, true, &forward, &kept)
            })?;
            result.extend(total.slopes());
        }
        result.truncate(values.len());
        Ok(result)
    }
}

impl Setting<'_> {
    /// Inputs of a formula. `lift` is given each number and its direction, of which
    /// the skew and the daily deviation share one because no formula uses both.
    fn terms<T: Real>(&self, lift: impl Fn(f64, usize) -> T) -> Terms<T> {
        let root = self.years.sqrt();
        let deviation = lift(self.volatility * root, 3);
        let mut carry = lift(self.carry, 1);
        if self.pull != 0.0 {
            carry = carry - deviation * self.pull;
        }
        Terms {
            spot: lift(self.underlying.spot(), 0),
            carry,
            interest: lift(self.interest, 2),
            deviation,
            daily: lift(self.volatility * self.root_day, 4),
            skew: lift(self.skew * root, 4),
        }
    }
}

/// The terms that every option has. `$name` holds a [`Contract`] in `contract`.
macro_rules! common_terms {
    ($name:ident) => {
        impl $name {
            /// Sets the number of units, negative for options sold.
            pub fn with_quantity(mut self, quantity: f64) -> Result<Self> {
                self.contract.set_quantity(quantity)?;
                Ok(self)
            }

            /// Discounts on a named curve, such as that of the collateral, instead of
            /// the curve on which the underlying grows.
            pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
                self.contract.discount_curve = Some(name.into());
                self
            }

            /// Name of the underlying.
            pub fn underlying(&self) -> &str {
                &self.contract.underlying
            }

            /// The expiry date.
            pub fn expiry(&self) -> Date {
                self.contract.expiry
            }

            /// Number of units.
            pub fn quantity(&self) -> f64 {
                self.contract.quantity
            }

            /// Name of the curve used for discounting, if not the underlying's own.
            pub fn discount_curve(&self) -> Option<&str> {
                self.contract.discount_curve.as_deref()
            }
        }
    };
}

pub(crate) use common_terms;

/// The [`common_terms`] of an option that can be valued on a grid.
macro_rules! contract_terms {
    ($name:ident) => {
        crate::contract::common_terms!($name);

        impl $name {
            #[allow(dead_code)]
            pub(crate) fn contract(&self) -> &crate::contract::Contract {
                &self.contract
            }

            /// Values the option by finite differences with these settings, which also
            /// choose between one volatility and local volatility.
            pub fn with_finite_differences(
                mut self,
                engine: crate::FiniteDifferenceEngine,
            ) -> Self {
                self.contract.engine = Some(engine);
                self
            }

            /// Settings for finite differences, if they were given.
            pub fn finite_differences(&self) -> Option<crate::FiniteDifferenceEngine> {
                self.contract.engine
            }
        }

        impl crate::PricingEngine<$name> for crate::FiniteDifferenceEngine {
            type Output = OptionValue;

            fn price(&self, option: &$name, market: &Market) -> Result<OptionValue> {
                crate::finite_difference::price(option, &option.contract, *self, market)
            }
        }
    };
}

pub(crate) use contract_terms;

/// The dates on which an option looks at prices. `$name` holds a [`Contract`] in `contract`.
macro_rules! watch_methods {
    ($name:ident) => {
        impl $name {
            /// Looks at prices on these dates only, in any order and up to expiry.
            ///
            /// Dates before the market date no longer count. On the market date itself, the
            /// spot price counts if that date is given. There is no closed form, so finite
            /// differences or a [simulation](crate::MonteCarloEngine) give the value.
            pub fn watched_on(mut self, dates: &[Date]) -> Result<Self> {
                self.contract.watch(dates)?;
                Ok(self)
            }

            /// Dates on which prices are looked at, in order, if they were given.
            pub fn watch_dates(&self) -> Option<&[Date]> {
                self.contract.watched.as_deref()
            }
        }
    };
}

pub(crate) use watch_methods;

/// The methods with which an option is valued, each given as a function.
macro_rules! values {
    ($name:ident, $price:expr, $npv:expr, $quotes:expr, $volatilities:expr, $engine:literal) => {
        impl $name {
            #[doc = concat!("Values it with the ", $engine, ".")]
            pub fn price(&self, market: &Market) -> Result<OptionValue> {
                $price(self, market)
            }

            /// Exact derivatives of the NPV with respect to each quote of a curve.
            ///
            /// Entries are per unit of quote, in quote order. The curve must have been
            /// built from quotes. It is followed wherever the option uses it: for the
            /// growth of the underlying, its dividends, discounting, or strikes that
            /// belong to quoted deltas. Volatilities otherwise stay the same at each
            /// strike.
            pub fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
                $quotes(self, market, curve)
            }

            /// Exact derivatives of the NPV with respect to each volatility quote of the
            /// underlying, in the order of
            /// [`Volatility::quotes`](crate::Volatility::quotes).
            ///
            /// Entries are per unit of quote; multiply by 0.01 for one percentage point.
            pub fn volatility_sensitivities(&self, market: &Market) -> Result<Vec<f64>> {
                $volatilities(self, market)
            }
        }

        impl crate::Instrument for $name {
            fn npv(&self, market: &Market) -> Result<f64> {
                $npv(self, market)
            }

            fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
                $name::quote_sensitivities(self, market, curve)
            }
        }
    };
}

pub(crate) use values;

/// How an option is valued. `$name` has its [`contract_terms`], and is
/// [`Gridded`](crate::finite_difference::Gridded). `$grid` gives the grid to use in a
/// market, if any, and the rest is used without one.
macro_rules! option_values {
    ($name:ident, $grid:ident) => {
        crate::contract::option_values!(
            $name,
            $grid,
            |x: &$name, market: &Market| x.contract.no_closed_form(market),
            |x: &$name, market: &Market| x.contract.no_closed_form(market),
            |x: &$name, market: &Market, _: &str| x.contract.no_closed_form(market),
            |x: &$name, market: &Market| x.contract.no_closed_form(market),
            "[`FiniteDifferenceEngine`](crate::FiniteDifferenceEngine)"
        );
    };
    ($name:ident, $grid:ident, $price:expr, $npv:expr, $quotes:expr, $volatilities:expr,
     $engine:literal) => {
        crate::contract::values!(
            $name,
            |x: &$name, market: &Market| match x.$grid(market)? {
                Some(e) => crate::finite_difference::price(x, &x.contract, e, market),
                None => $price(x, market),
            },
            |x: &$name, market: &Market| match x.$grid(market)? {
                Some(e) => crate::finite_difference::npv(x, &x.contract, e, market),
                None => $npv(x, market),
            },
            |x: &$name, market: &Market, curve: &str| match x.$grid(market)? {
                Some(e) => {
                    crate::finite_difference::quote_sensitivities(x, &x.contract, e, market, curve)
                }
                None => $quotes(x, market, curve),
            },
            |x: &$name, market: &Market| match x.$grid(market)? {
                Some(e) => {
                    crate::finite_difference::volatility_sensitivities(x, &x.contract, e, market)
                }
                None => $volatilities(x, market),
            },
            $engine
        );
    };
}

pub(crate) use option_values;

/// The methods of an option that is also a [`Formula`].
macro_rules! option_methods {
    ($name:ident) => {
        impl $name {
            fn grid(&self, market: &Market) -> Result<Option<crate::FiniteDifferenceEngine>> {
                let modelled = || {
                    crate::contract::Formula::has_law(self) && self.contract.is_modelled(market)
                };
                Ok((self.contract.grid(market)?).filter(|_| !modelled()))
            }
        }

        crate::contract::contract_terms!($name);
        crate::contract::option_values!(
            $name,
            grid,
            |x: &$name, market: &Market| x.contract.price(x, market),
            |x: &$name, market: &Market| x.contract.npv(x, market),
            |x: &$name, market: &Market, curve: &str| {
                x.contract.quote_sensitivities(x, market, curve)
            },
            |x: &$name, market: &Market| x.contract.volatility_sensitivities(x, market),
            "engine that suits it: the [`FiniteDifferenceEngine`](crate::FiniteDifferenceEngine) \
             if it was chosen, the underlying pays cash dividends, or an option under a \
             [Heston model](crate::Heston) depends on more than the price at expiry, and closed forms \
             otherwise"
        );
    };
}

pub(crate) use option_methods;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekdays_are_counted() {
        let monday = Date::new(2026, 3, 16).unwrap();
        let mut expected = 0;
        for i in 1..30 {
            // Day 5 and 6 after a Monday are a weekend.
            expected += i32::from(i % 7 != 5 && i % 7 != 6);
            assert_eq!(weekdays(monday, monday.add_days(i).unwrap()), expected);
        }
        let saturday = Date::new(2026, 3, 21).unwrap();
        assert_eq!(weekdays(saturday, saturday.add_days(1).unwrap()), 0);
        assert_eq!(weekdays(saturday, saturday.add_days(2).unwrap()), 1);
    }
}
