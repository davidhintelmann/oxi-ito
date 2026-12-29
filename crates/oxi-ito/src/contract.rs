// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! What all options on one underlying share: names, dates, discounting and the
//! step from a formula to a value with its sensitivities.

use oxi_ito_math::{Curved, Dual, Real};
use oxi_ito_time::Date;

use crate::bootstrap::WIDTH;
use crate::curve::View;
use crate::engine::gradient;
use crate::error::finite;
use crate::underlying::Dividends;
use crate::{Error, Market, OptionValue, Result, Underlying};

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
    /// Strike of the volatility to use.
    fn volatility_strike(&self) -> f64;

    /// Whether the value depends on the slope of the volatility in the strike.
    fn needs_skew(&self) -> bool {
        false
    }

    fn value<T: Real>(&self, terms: &Terms<T>) -> Result<T>;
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
        }
    }

    pub(crate) fn set_quantity(&mut self, quantity: f64) -> Result<()> {
        self.quantity = finite("quantity", quantity)?;
        Ok(())
    }

    pub(crate) fn curve_name<'a>(&'a self, underlying: &'a Underlying) -> &'a str {
        self.discount_curve
            .as_deref()
            .unwrap_or(underlying.discount_curve())
    }

    /// Market data without the volatility.
    fn setting_without_volatility<'a>(&self, market: &'a Market) -> Result<Setting<'a>> {
        let underlying = market.underlying(&self.underlying)?;
        let end = underlying.settlement(self.expiry)?;
        let discount = market.curve(self.curve_name(underlying))?;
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
            carry: (underlying.dividend_discount(market, end)? / growth).ln(),
            interest: -(discount.discount(end)? / initial).ln(),
            volatility: 0.0,
            skew: 0.0,
            years,
            root_day: (years / f64::from(days)).sqrt(),
        })
    }

    fn setting<'a>(&self, formula: &impl Formula, market: &'a Market) -> Result<Setting<'a>> {
        let mut set = self.setting_without_volatility(market)?;
        let strike = formula.volatility_strike();
        let at = |strike| market.volatility(&self.underlying, self.expiry, Some(strike));
        set.volatility = at(strike)?;
        if formula.needs_skew() {
            let change = at(strike * (1.0 + APART))? - at(strike * (1.0 - APART))?;
            set.skew = change / (2.0 * APART * strike);
        }
        Ok(set)
    }

    /// Inputs of a formula at no volatility, and the discount factor to the day on
    /// which the spot price is paid.
    pub(crate) fn rates(&self, market: &Market) -> Result<(Terms<f64>, f64)> {
        let set = self.setting_without_volatility(market)?;
        Ok((set.terms(|x, _| x), set.initial))
    }

    /// Net present value only.
    pub(crate) fn npv(&self, formula: &impl Formula, market: &Market) -> Result<f64> {
        if self.expiry < market.as_of() {
            return Ok(0.0);
        }
        let set = self.setting(formula, market)?;
        let value = formula.value(&set.terms(|x, _| x))?;
        Ok(self.quantity * set.initial * value)
    }

    fn curved(&self, formula: &impl Formula, set: &Setting) -> Result<Curved<DIRECTIONS>> {
        formula.value(&set.terms(Curved::variable))
    }

    /// Value and Greeks.
    pub(crate) fn price(&self, formula: &impl Formula, market: &Market) -> Result<OptionValue> {
        if self.expiry < market.as_of() {
            return Ok(OptionValue::default());
        }
        let set = self.setting(formula, market)?;
        let value = self.curved(formula, &set)?;
        let [delta, carry, interest, deviation, other] = value.slopes();
        let scale = self.quantity * set.initial;
        let root = set.years.sqrt();
        let start = set.underlying.spot_date(market)?;

        let theta = if set.years > 0.0 {
            // Rates apply up to delivery and volatility up to expiry.
            let to_expiry = f64::from(self.expiry.unix_days() - market.as_of().unix_days());
            let days = f64::from(set.end.unix_days() - start.unix_days());
            let share = if days > 0.0 { to_expiry / days } else { 0.0 };
            let rates = (carry * set.carry + interest * set.interest) * share;
            let spread = deviation * set.volatility * root;
            let skew = if formula.needs_skew() {
                other * set.skew * root
            } else {
                0.0
            };
            -(rates + 0.5 * (spread + skew)) / set.years
        } else {
            0.0
        };
        let vega = if formula.needs_skew() {
            deviation * root
        } else {
            deviation * root + other * set.root_day
        };
        let growth = set.underlying.discount_curve();
        let growth_years = set.underlying.years_from_spot(market, growth, set.end)?;
        let dividend_years = set.underlying.dividend_years(market, set.end)?;
        let curve = market.curve(self.curve_name(set.underlying))?;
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
            rho: scale
                * (carry * growth_years + interest * (to_end - to_spot) - to_spot * value.value()),
            dividend_rho: -scale * carry * dividend_years,
        })
    }

    fn exposure(&self, formula: &impl Formula, market: &Market) -> Result<Exposure> {
        let set = self.setting(formula, market)?;
        let value = self.curved(formula, &set)?;
        let [_, carry, interest, deviation, other] = value.slopes();
        let scale = self.quantity * set.initial;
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
        self.follow_curve(&exposure, formula.volatility_strike(), market, curve)
    }

    pub(crate) fn volatility_sensitivities(
        &self,
        formula: &impl Formula,
        market: &Market,
    ) -> Result<Vec<f64>> {
        self.follow_volatility(formula.volatility_strike(), market, || {
            self.exposure(formula, market)
        })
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
        let names = [growth, dividends, self.curve_name(underlying)];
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
            let mut total = ratio * (exposure.carry / ratio.value());
            let discount = from_spot(2, ends[2])?;
            total += discount * (-exposure.interest / discount.value());
            if is_fx {
                let initial = View::discount(&views[2], starts[2])?;
                total += initial * (exposure.value / initial.value());
            }
            if surface.follows_forward() {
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
            return Err(Error::Unsupported(format!(
                "the volatility of {name:?} comes from user code, so it has no quotes"
            )));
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
        Terms {
            spot: lift(self.underlying.spot(), 0),
            carry: lift(self.carry, 1),
            interest: lift(self.interest, 2),
            deviation: lift(self.volatility * root, 3),
            daily: lift(self.volatility * self.root_day, 4),
            skew: lift(self.skew * root, 4),
        }
    }
}

/// Methods that every option has. `$name` holds a [`Contract`] in `contract` and is a
/// [`Formula`].
macro_rules! option_methods {
    ($name:ident, $engine:ident) => {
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

            #[doc = concat!("Values the option with the [`", stringify!($engine), "`].")]
            pub fn price(&self, market: &Market) -> Result<OptionValue> {
                self.contract.price(self, market)
            }

            /// Exact derivatives of the NPV with respect to each quote of a curve.
            ///
            /// Entries are per unit of quote, in quote order. The curve must have been
            /// built from quotes. It is followed wherever the option uses it.
            pub fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
                self.contract.quote_sensitivities(self, market, curve)
            }

            /// Exact derivatives of the NPV with respect to each volatility quote of the
            /// underlying, in the order of
            /// [`Volatility::quotes`](crate::Volatility::quotes).
            ///
            /// Entries are per unit of quote; multiply by 0.01 for one percentage point.
            pub fn volatility_sensitivities(&self, market: &Market) -> Result<Vec<f64>> {
                self.contract.volatility_sensitivities(self, market)
            }
        }

        impl crate::Instrument for $name {
            fn npv(&self, market: &Market) -> Result<f64> {
                self.contract.npv(self, market)
            }

            fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
                $name::quote_sensitivities(self, market, curve)
            }
        }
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
