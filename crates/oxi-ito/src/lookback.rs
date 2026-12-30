// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, by integrating the distribution of the highest and lowest
// price of a lognormal walk (B. Goldman, H. Sosin and M. Gatto, "Path dependent options:
// buy at the low, sell at the high" (1979)). The correction for prices watched once a day
// follows M. Broadie, P. Glasserman and S. Kou, "Connecting discrete and continuous
// path-dependent options" (1999).

use std::sync::OnceLock;

use oxi_ito_math::{Real, gauss_legendre};
use oxi_ito_time::Date;

use crate::barrier::DAILY_SHIFT;
use crate::contract::{Contract, Formula, Terms, check_level, option_methods, watch_methods};
use crate::course::{Course, Extreme};
use crate::finite_difference::{Gridded, Part};
use crate::walk::weighted_cdf;
use crate::{Error, Market, OptionKind, OptionValue, PricingEngine, Result};

/// An option on the highest or lowest price up to expiry.
///
/// With a [fixed](Self::fixed) strike, a call pays what the highest price is above the
/// strike, and a put what the lowest price is below it. With a [floating](Self::floating)
/// strike, a call buys at the lowest price and a put sells at the highest.
///
/// ```
/// use oxi_ito::{Date, DayCount, DiscountCurve, EuropeanOption, LookbackOption, Market};
/// use oxi_ito::{OptionKind::Call, Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
///
/// let expiry = Date::new(2026, 12, 18)?;
/// let new = LookbackOption::floating("ACME", Call, expiry);
/// // One that has been running since the price was 91.
/// let old = new.clone().with_extreme(91.0)?;
/// assert!(old.price(&market)?.npv > new.price(&market)?.npv);
/// assert!(new.price(&market)?.npv > new.watched_daily().price(&market)?.npv);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct LookbackOption {
    contract: Contract,
    kind: OptionKind,
    strike: Option<f64>,
    extreme: Option<f64>,
    daily: bool,
}

impl LookbackOption {
    fn new(
        underlying: impl Into<String>,
        kind: OptionKind,
        strike: Option<f64>,
        expiry: Date,
    ) -> Self {
        Self {
            contract: Contract::new(underlying, expiry),
            kind,
            strike,
            extreme: None,
            daily: false,
        }
    }

    /// One option bought, whose strike is known.
    pub fn fixed(
        underlying: impl Into<String>,
        kind: OptionKind,
        strike: f64,
        expiry: Date,
    ) -> Result<Self> {
        let strike = check_level("strike", strike)?;
        Ok(Self::new(underlying, kind, Some(strike), expiry))
    }

    /// One option bought, whose strike is the best price up to expiry.
    pub fn floating(underlying: impl Into<String>, kind: OptionKind, expiry: Date) -> Self {
        Self::new(underlying, kind, None, expiry)
    }

    /// Sets the best price so far, for an option that is already running.
    ///
    /// That is the lowest price for a floating call and a fixed put, and the highest for
    /// a floating put and a fixed call. Without it, prices count from now on.
    pub fn with_extreme(mut self, price: f64) -> Result<Self> {
        self.extreme = Some(check_level("extreme price", price)?);
        Ok(self)
    }

    /// Looks at prices only once each weekday, such as at the close, from the day after
    /// the market date up to expiry.
    ///
    /// Values are then approximate: see [`LookbackEngine`].
    pub fn watched_daily(mut self) -> Self {
        self.daily = true;
        self
    }

    /// Whether this is a call or a put.
    pub fn kind(&self) -> OptionKind {
        self.kind
    }

    /// The strike, unless it is floating.
    pub fn strike(&self) -> Option<f64> {
        self.strike
    }

    /// The best price so far, if it was given.
    pub fn extreme(&self) -> Option<f64> {
        self.extreme
    }

    /// Whether prices are watched only once each weekday.
    pub fn is_watched_daily(&self) -> bool {
        self.daily
    }

    /// 1 if the highest price counts, and -1 if the lowest does.
    pub(crate) fn side(&self) -> f64 {
        match (self.kind, self.strike) {
            (OptionKind::Call, Some(_)) | (OptionKind::Put, None) => 1.0,
            _ => -1.0,
        }
    }

    /// The better of two prices.
    fn better<T: Real>(&self, a: T, b: T) -> T {
        if (a.value() - b.value()) * self.side() >= 0.0 {
            a
        } else {
            b
        }
    }

    fn so_far<T: Real>(&self, spot: T) -> T {
        match self.extreme {
            Some(level) => self.better(spot, level.into()),
            None => spot,
        }
    }
}

option_methods!(LookbackOption);
watch_methods!(LookbackOption);

impl Gridded for LookbackOption {
    fn parts(&self) -> Vec<Part> {
        Vec::new()
    }

    fn course(&self, market: &Market) -> Result<Option<Course>> {
        let side = self.side();
        let spot = market.underlying(&self.contract.underlying)?.spot();
        let so_far = match self.contract.watches_today(market) {
            Some(false) => self.extreme,
            _ => Some(self.so_far(spot)),
        };
        if self.strike.is_none() && self.contract.watched.is_some() {
            let last = self.contract.watched.iter().flatten().last();
            if so_far.is_none() || last != Some(&self.contract.expiry) {
                return Err(Error::Unsupported(
                    "a floating strike needs the MonteCarloEngine if no price counts yet, or if \
                     the price at expiry does not"
                        .to_owned(),
                ));
            }
        }
        let so_far = so_far.or(self.strike).unwrap_or(spot);
        let fixed = self.strike.filter(|&k| self.better(k, so_far) == k);
        let level = fixed.unwrap_or(so_far);
        Ok(Some(Course::Extreme(Extreme {
            side,
            level,
            trails: fixed.is_none()
                && so_far == spot
                && self.contract.watches_today(market) != Some(false),
            daily: self.daily || self.contract.watched.is_some(),
            line: match self.strike {
                Some(strike) => ((level - strike) * side, 0.0),
                None => (level * side, -side),
            },
        })))
    }

    /// Prices at all levels matter, not only those at one strike.
    fn single_strike(&self) -> Option<f64> {
        None
    }
}

/// Expected distance by which a walk gets beyond a level, over the price at its start.
///
/// `side` is 1 for the highest price and a level above the start, and -1 for the lowest
/// and one below. `level` is a logarithm relative to the start.
fn beyond<T: Real>(side: f64, level: T, carry: T, deviation: T) -> T {
    let s = deviation;
    if s.value() < 1e-12 {
        // The price moves straight to its end.
        let gap = (carry.exp() - level.exp()) * side;
        return if gap.value() > 0.0 { gap } else { 0.0.into() };
    }
    let square = s * s;
    let d1 = (carry - level) / s + s * 0.5;
    // At the end, the price is beyond the level.
    let ended = weighted_cdf(carry, d1 * side) - weighted_cdf(level, (d1 - s) * side);
    // It was beyond the level but came back. The formula divides by the carry, so for a
    // small one integrate over the carry instead.
    let turn = carry * 2.0 / s;
    let returned = if turn.value().abs() > 1.0 {
        let near = weighted_cdf(level * carry * 2.0 / square, (d1 - turn) * side);
        (weighted_cdf(carry, d1 * side) - near) * square / (carry * 2.0)
    } else {
        static RULE: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
        let mut total = T::from(0.0);
        for &(x, weight) in RULE.get_or_init(|| gauss_legendre(24)) {
            let share = 0.5 * (1.0 + x);
            let back = T::from(1.0 - share);
            let power = carry * share + level * carry * back * 2.0 / square;
            let d = d1 - turn * back;
            let slope = (square * 0.5 - level) * weighted_cdf(power, d * side)
                + s * side * (power - d * d * 0.5).exp() * DENSITY;
            total += slope * (0.5 * weight);
        }
        total
    };
    let whole = (ended + returned) * side;
    if whole.value() > 0.0 {
        whole
    } else {
        0.0.into()
    }
}

/// One over the square root of two pi.
const DENSITY: f64 = 0.398_942_280_401_432_7;

impl Formula for LookbackOption {
    fn volatility_strike(&self, spot: f64) -> f64 {
        let so_far = self.so_far(spot);
        self.strike.map_or(so_far, |k| self.better(k, so_far))
    }

    fn value<T: Real>(&self, terms: &Terms<T>) -> Result<T> {
        let side = self.side();
        let so_far = self.so_far(terms.spot);
        // Only prices beyond this level still add value.
        let level = match self.strike {
            Some(strike) => self.better(T::from(strike), so_far),
            None => so_far,
        };
        // The best of the daily prices falls short of the best of all by a constant
        // factor, on average.
        let shift = if self.daily {
            terms.daily * (DAILY_SHIFT * side)
        } else {
            0.0.into()
        };
        let place = (level / terms.spot).ln() + shift;
        let gain = beyond(side, place, terms.carry, terms.deviation) * terms.spot;
        let gain = gain * (-shift).exp();
        let value = match self.strike {
            Some(strike) => (level - strike) * side + gain,
            None => (level - terms.spot * terms.carry.exp()) * side + gain,
        };
        Ok(value * (-terms.interest).exp())
    }
}

/// Values lookback options in closed form.
///
/// # Model
///
/// The underlying follows a lognormal walk with one volatility: that of the strike, or of
/// the best price so far if that is better or the strike is floating. With $M$ as the
/// highest price up to expiry and $H$ as the level it must pass to add value,
///
/// $$ E[\max(M, H)] = H + \int_H^\infty P(M > y)\,dy $$
///
/// and likewise for the lowest price.
///
/// # Assumptions
///
/// - Rates, dividends and volatility are spread evenly over time.
/// - Prices are watched at every moment. If they are
///   [watched daily](LookbackOption::watched_daily), the highest is on average lower by a
///   factor of $e^{0.5826\,\sigma\sqrt{\Delta t}}$, with $\Delta t$ from one weekday to the
///   next.
/// - Lookback options depend strongly on the smile, of which this uses one point. A
///   [`FiniteDifferenceEngine`](crate::FiniteDifferenceEngine) uses all of it.
/// - There are no cash dividends before expiry. With them, options use that engine by
///   themselves.
///
/// # Tolerance
///
/// Values match QuantLib to 1e-10 relative wherever QuantLib's formula works. Unlike it,
/// this one has no trouble where the forward equals the spot price. With daily prices, values
/// are about 0.02 too high for a price of 100, a volatility of 25% and half a year, where
/// watching daily rather than at every moment lowers them by 0.7.
///
/// # References
///
/// Goldman, Sosin and Gatto (1979), "Path dependent options: buy at the low, sell at the
/// high". Conze and Viswanathan (1991), "Path dependent options: the case of lookback
/// options". Broadie, Glasserman and Kou (1999), "Connecting discrete and continuous
/// path-dependent options". QuantLib's counterparts are
/// `AnalyticContinuousFixedLookbackEngine` and `AnalyticContinuousFloatingLookbackEngine`.
///
/// # Example
///
/// See [`LookbackOption`].
#[derive(Debug, Clone, Copy, Default)]
pub struct LookbackEngine;

impl PricingEngine<LookbackOption> for LookbackEngine {
    type Output = OptionValue;

    fn price(&self, option: &LookbackOption, market: &Market) -> Result<OptionValue> {
        option.contract.price(option, market)
    }
}
