// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, by the reflection principle (see walk.rs). The
// correction for barriers watched once a day follows M. Broadie, P. Glasserman and
// S. Kou, "A continuity correction for discrete barrier options" (1997).

use std::fmt;

use oxi_ito_math::Real;
use oxi_ito_time::Date;

use crate::black::black;
use crate::contract::{Contract, Formula, Terms, check_level, option_methods, watch_methods};
use crate::error::finite;
use crate::finite_difference::{Gridded, Levels, Part, Profile};
use crate::quanto::quanto_methods;
use crate::walk::{Edge, Walk};
use crate::{Error, Market, OptionKind, OptionValue, Payout, PricingEngine, Result};

/// Minus the zeta function at one half, over the square root of two pi.
pub(crate) const DAILY_SHIFT: f64 = 0.582_597_157_939_010_6;

/// One or two price levels that change an option when the price touches them.
///
/// Levels are watched at every moment, unless
/// [`watched_daily`](Self::watched_daily). A price that starts on a level or beyond
/// it has touched it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Barrier {
    lower: Option<f64>,
    upper: Option<f64>,
    daily: bool,
}

impl Barrier {
    fn new(lower: Option<f64>, upper: Option<f64>) -> Result<Self> {
        for level in [lower, upper].into_iter().flatten() {
            check_level("barrier", level)?;
        }
        if let (Some(lower), Some(upper)) = (lower, upper)
            && lower >= upper
        {
            return Err(Error::invalid(format!(
                "the lower barrier {lower} must be below the upper barrier {upper}"
            )));
        }
        Ok(Self {
            lower,
            upper,
            daily: false,
        })
    }

    /// A level below the price, touched when the price falls to it.
    pub fn below(level: f64) -> Result<Self> {
        Self::new(Some(level), None)
    }

    /// A level above the price, touched when the price rises to it.
    pub fn above(level: f64) -> Result<Self> {
        Self::new(None, Some(level))
    }

    /// Two levels, touched when the price leaves the range between them.
    pub fn outside(lower: f64, upper: f64) -> Result<Self> {
        Self::new(Some(lower), Some(upper))
    }

    /// Watches the levels only once each weekday, such as at the close, from the day
    /// after the market date up to expiry.
    ///
    /// Values in closed form are then approximate: see [`BarrierEngine`]. The
    /// [`FiniteDifferenceEngine`](crate::FiniteDifferenceEngine) is more accurate.
    pub fn watched_daily(mut self) -> Self {
        self.daily = true;
        self
    }

    /// The level below the price.
    pub fn lower(&self) -> Option<f64> {
        self.lower
    }

    /// The level above the price.
    pub fn upper(&self) -> Option<f64> {
        self.upper
    }

    /// Whether the levels are watched only once each weekday.
    pub fn is_watched_daily(&self) -> bool {
        self.daily
    }

    /// The levels, with what is paid on a touch as a constant and a slope.
    fn levels(&self, contract: &Contract, paid: (f64, f64)) -> Levels {
        Levels {
            lower: self.lower,
            upper: self.upper,
            daily: self.daily || contract.watched.is_some(),
            today: None,
            paid,
        }
    }

    pub(crate) fn is_outside(&self, price: f64) -> bool {
        self.lower.is_some_and(|l| price <= l) || self.upper.is_some_and(|u| price >= u)
    }

    /// The price as a walk between the levels.
    fn watch<T: Real>(&self, terms: &Terms<T>) -> Watch<T> {
        // Between two looks the price can cross and come back, which has the effect
        // of a level a little further away.
        let shift = if self.daily {
            terms.daily * DAILY_SHIFT
        } else {
            0.0.into()
        };
        let away = |level: f64| (T::from(level) / terms.spot).ln();
        let (lower, upper) = (self.lower.map(away), self.upper.map(away));
        Watch {
            walk: Walk {
                carry: terms.carry,
                deviation: terms.deviation,
                lower: lower.map(|l| l - shift),
                upper: upper.map(|u| u + shift),
            },
            lower,
            upper,
            daily: self.daily,
        }
    }
}

/// A walk between levels that may be moved, and the levels as they are, which count
/// at expiry.
struct Watch<T> {
    walk: Walk<T>,
    lower: Option<T>,
    upper: Option<T>,
    daily: bool,
}

/// Value of a payout if the walk touches a level, or if it does not.
fn touch_value<T: Real>(
    watch: &Watch<T>,
    terms: &Terms<T>,
    payout: Payout,
    if_touched: bool,
    at_expiry: bool,
) -> T {
    let walk = &watch.walk;
    let discount = (-terms.interest).exp();
    let (unit, in_shares) = match payout {
        Payout::Cash(amount) => (T::from(amount), false),
        Payout::Asset => (terms.spot, true),
    };
    if if_touched && !at_expiry {
        if walk.starts_outside() {
            return unit;
        }
        let mut total = T::from(0.0);
        for (edge, level) in [(Edge::Lower, walk.lower), (Edge::Upper, walk.upper)] {
            if let Some(level) = level {
                let worth = match payout {
                    Payout::Cash(amount) => amount.into(),
                    // The price is then at the level.
                    Payout::Asset => terms.spot * level.exp(),
                };
                total += walk.touch(edge, terms.interest) * worth;
            }
        }
        if watch.daily {
            // A touch at the last look only.
            let mut last = T::from(0.0);
            if watch.lower.is_some() {
                last += walk.survival(walk.lower, watch.lower, in_shares);
            }
            if watch.upper.is_some() {
                last += walk.survival(watch.upper, walk.upper, in_shares);
            }
            total += last * unit * discount;
        }
        return total;
    }
    let untouched = walk.survival(watch.lower, watch.upper, in_shares);
    let chance = if if_touched {
        let whole = if in_shares {
            terms.carry.exp()
        } else {
            1.0.into()
        };
        whole - untouched
    } else {
        untouched
    };
    let chance = if chance.value() > 0.0 {
        chance
    } else {
        0.0.into()
    };
    chance * unit * discount
}

/// Value of an ordinary option that dies when a level is touched.
fn knocked_out<T: Real>(watch: &Watch<T>, terms: &Terms<T>, kind: OptionKind, strike: f64) -> T {
    let walk = &watch.walk;
    let level = (T::from(strike) / terms.spot).ln();
    let (from, to) = match kind {
        OptionKind::Call => match watch.lower {
            Some(lower) if lower.value() > level.value() => (Some(lower), watch.upper),
            _ => (Some(level), watch.upper),
        },
        OptionKind::Put => match watch.upper {
            Some(upper) if upper.value() < level.value() => (watch.lower, Some(upper)),
            _ => (watch.lower, Some(level)),
        },
    };
    let asset = walk.survival(from, to, true) * terms.spot;
    let cash = walk.survival(from, to, false) * strike;
    let value = (asset - cash) * kind.sign();
    if value.value() > 0.0 {
        value * (-terms.interest).exp()
    } else {
        0.0.into()
    }
}

/// Whether touching a barrier ends an option or starts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Knock {
    /// The option exists only once a level has been touched.
    In,
    /// The option ends when a level is touched.
    Out,
}

impl fmt::Display for Knock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::In => "in",
            Self::Out => "out",
        })
    }
}

impl std::str::FromStr for Knock {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        match text.to_ascii_lowercase().as_str() {
            "in" => Ok(Self::In),
            "out" => Ok(Self::Out),
            _ => Err(Error::invalid(format!(
                "a barrier knocks \"in\" or \"out\", not {text:?}"
            ))),
        }
    }
}

/// A European option that starts or ends when its underlying touches a [`Barrier`].
///
/// It does not know past prices. If a level was touched before the market date, a
/// knock-in has become a [`EuropeanOption`](crate::EuropeanOption) and a knock-out
/// has ended.
///
/// ```
/// use oxi_ito::{Barrier, BarrierOption, Date, DayCount, DiscountCurve, EuropeanOption};
/// use oxi_ito::{Knock, Market, OptionKind::Call, Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
///
/// let expiry = Date::new(2026, 12, 18)?;
/// let barrier = Barrier::below(85.0)?;
/// let option = |knock| BarrierOption::new("ACME", Call, 105.0, expiry, knock, barrier);
/// let (dies, starts) = (option(Knock::Out)?, option(Knock::In)?);
/// let both = dies.price(&market)?.npv + starts.price(&market)?.npv;
/// let ordinary = EuropeanOption::new("ACME", Call, 105.0, expiry)?.price(&market)?.npv;
/// assert!((both - ordinary).abs() < 1e-12);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct BarrierOption {
    contract: Contract,
    kind: OptionKind,
    strike: f64,
    knock: Knock,
    barrier: Barrier,
    rebate: f64,
    at_expiry: bool,
}

impl BarrierOption {
    /// One option bought, without a rebate.
    pub fn new(
        underlying: impl Into<String>,
        kind: OptionKind,
        strike: f64,
        expiry: Date,
        knock: Knock,
        barrier: Barrier,
    ) -> Result<Self> {
        Ok(Self {
            contract: Contract::new(underlying, expiry),
            kind,
            strike: check_level("strike", strike)?,
            knock,
            barrier,
            rebate: 0.0,
            at_expiry: false,
        })
    }

    /// Pays an amount for each unit if the option ends, or never starts.
    ///
    /// A knock-out pays it when the barrier is touched, unless
    /// [`with_rebate_at_expiry`](Self::with_rebate_at_expiry). A knock-in pays it at
    /// expiry.
    pub fn with_rebate(mut self, amount: f64) -> Result<Self> {
        self.rebate = finite("rebate", amount)?;
        Ok(self)
    }

    /// Pays the rebate at expiry in every case.
    pub fn with_rebate_at_expiry(mut self) -> Self {
        self.at_expiry = true;
        self
    }

    /// Whether this is a call or a put.
    pub fn kind(&self) -> OptionKind {
        self.kind
    }

    /// The strike.
    pub fn strike(&self) -> f64 {
        self.strike
    }

    /// Whether touching the barrier starts or ends the option.
    pub fn knock(&self) -> Knock {
        self.knock
    }

    /// The barrier.
    pub fn barrier(&self) -> Barrier {
        self.barrier
    }

    /// Amount paid for each unit if the option ends, or never starts.
    pub fn rebate(&self) -> f64 {
        self.rebate
    }

    /// Whether the rebate is paid at expiry.
    pub fn is_rebate_at_expiry(&self) -> bool {
        self.at_expiry || self.knock == Knock::In
    }
}

option_methods!(BarrierOption);
watch_methods!(BarrierOption);
quanto_methods!(BarrierOption);

impl Gridded for BarrierOption {
    fn parts(&self) -> Vec<Part> {
        let payoff = Profile::vanilla(self.kind, self.strike);
        let until = |payoff: Profile, paid: f64| {
            Part::until(payoff, self.barrier.levels(&self.contract, (paid, 0.0)))
        };
        match (self.knock, self.at_expiry) {
            (Knock::Out, false) => vec![until(payoff, self.rebate)],
            // The rebate is certain, except that it is lost if no level is touched.
            (Knock::Out, true) => vec![
                Part::new(Profile::everywhere(self.rebate, 0.0)),
                until(payoff.less(self.rebate), 0.0),
            ],
            (Knock::In, _) => vec![
                Part::new(payoff.clone()),
                until(payoff.less(self.rebate), 0.0).sold(),
            ],
        }
    }

    fn single_strike(&self) -> Option<f64> {
        Some(self.strike)
    }
}

impl Formula for BarrierOption {
    fn volatility_strike(&self, _: f64) -> f64 {
        self.strike
    }

    fn value<T: Real>(&self, terms: &Terms<T>) -> Result<T> {
        let watch = self.barrier.watch(terms);
        let out = knocked_out(&watch, terms, self.kind, self.strike);
        let mut value = match self.knock {
            Knock::Out => out,
            Knock::In => {
                let forward = terms.spot * terms.carry.exp();
                let discount = (-terms.interest).exp();
                let whole = black(self.kind, forward, self.strike, terms.deviation, discount);
                if whole.value() > out.value() {
                    whole - out
                } else {
                    0.0.into()
                }
            }
        };
        if self.rebate != 0.0 {
            let if_touched = self.knock == Knock::Out;
            let payout = Payout::Cash(self.rebate);
            value += touch_value(&watch, terms, payout, if_touched, self.at_expiry);
        }
        Ok(value)
    }
}

/// An option that pays if a level is touched before expiry, or if none is.
///
/// Those that pay on a touch are known as one-touch options, or double one-touch
/// with two levels, and the others as no-touch and double no-touch.
///
/// It does not know past prices: if a level was touched before the market date, the
/// outcome is already certain.
///
/// ```
/// use oxi_ito::{Barrier, Date, DayCount, DiscountCurve, FxPair, Market, Payout, TouchOption};
/// use oxi_ito::{Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let flat = |rate| DiscountCurve::flat(today, rate, DayCount::Actual365Fixed);
/// let pair: FxPair = "EURUSD".parse()?;
/// let market = Market::new(today)
///     .with_curve("EUR", flat(0.021)?)
///     .with_curve("USD", flat(0.036)?)
///     .with_underlying("EURUSD", Underlying::fx(pair, 1.17, "EUR", "USD")?)
///     .with_volatility("EURUSD", Volatility::flat(0.075)?)?;
///
/// // Pays a million dollars if the rate stays in the range.
/// let (expiry, range) = (Date::new(2026, 6, 16)?, Barrier::outside(1.12, 1.22)?);
/// let stays = TouchOption::no_touch("EURUSD", range, expiry, Payout::Cash(1e6))?;
/// let leaves = TouchOption::one_touch("EURUSD", range, expiry, Payout::Cash(1e6))?;
/// let sure = 1e6 * market.curve("USD")?.discount(pair.spot_date(expiry)?)?;
/// let both = stays.price(&market)?.npv + leaves.paid_at_expiry().price(&market)?.npv;
/// assert!((both - sure).abs() < 1e-6);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct TouchOption {
    contract: Contract,
    barrier: Barrier,
    payout: Payout,
    if_touched: bool,
    at_expiry: bool,
}

impl TouchOption {
    fn new(
        underlying: impl Into<String>,
        barrier: Barrier,
        expiry: Date,
        payout: Payout,
        if_touched: bool,
    ) -> Result<Self> {
        Ok(Self {
            contract: Contract::new(underlying, expiry),
            barrier,
            payout: payout.check()?,
            if_touched,
            at_expiry: !if_touched,
        })
    }

    /// Pays when a level is touched, at that moment unless
    /// [`paid_at_expiry`](Self::paid_at_expiry).
    pub fn one_touch(
        underlying: impl Into<String>,
        barrier: Barrier,
        expiry: Date,
        payout: Payout,
    ) -> Result<Self> {
        Self::new(underlying, barrier, expiry, payout, true)
    }

    /// Pays at expiry if no level was touched.
    pub fn no_touch(
        underlying: impl Into<String>,
        barrier: Barrier,
        expiry: Date,
        payout: Payout,
    ) -> Result<Self> {
        Self::new(underlying, barrier, expiry, payout, false)
    }

    /// Pays at expiry even if a level is touched before.
    pub fn paid_at_expiry(mut self) -> Self {
        self.at_expiry = true;
        self
    }

    /// The levels.
    pub fn barrier(&self) -> Barrier {
        self.barrier
    }

    /// What it pays.
    pub fn payout(&self) -> Payout {
        self.payout
    }

    /// Whether it pays if a level is touched, and not if none is.
    pub fn is_one_touch(&self) -> bool {
        self.if_touched
    }

    /// Whether it pays at expiry.
    pub fn is_paid_at_expiry(&self) -> bool {
        self.at_expiry
    }
}

option_methods!(TouchOption);
watch_methods!(TouchOption);

impl TouchOption {
    /// The level whose volatility counts.
    fn nearest(&self) -> f64 {
        match (self.barrier.lower, self.barrier.upper) {
            (Some(lower), Some(upper)) => (lower * upper).sqrt(),
            (Some(level), None) | (None, Some(level)) => level,
            // No constructor allows this.
            (None, None) => f64::NAN,
        }
    }
}

impl Gridded for TouchOption {
    fn parts(&self) -> Vec<Part> {
        let (constant, slope) = self.payout.line();
        let paid = Profile::everywhere(constant, slope);
        let untouched = Part::until(
            paid.clone(),
            self.barrier.levels(&self.contract, (0.0, 0.0)),
        );
        match (self.if_touched, self.at_expiry) {
            (false, _) => vec![untouched],
            (true, true) => vec![Part::new(paid), untouched.sold()],
            (true, false) => {
                let levels = self.barrier.levels(&self.contract, (constant, slope));
                vec![Part::until(Profile::everywhere(0.0, 0.0), levels)]
            }
        }
    }

    fn single_strike(&self) -> Option<f64> {
        Some(self.nearest())
    }
}

impl Formula for TouchOption {
    fn volatility_strike(&self, _: f64) -> f64 {
        self.nearest()
    }

    fn value<T: Real>(&self, terms: &Terms<T>) -> Result<T> {
        let watch = self.barrier.watch(terms);
        let (if_touched, at_expiry) = (self.if_touched, self.at_expiry);
        Ok(touch_value(
            &watch,
            terms,
            self.payout,
            if_touched,
            at_expiry,
        ))
    }
}

/// Values barrier and touch options in closed form.
///
/// # Model
///
/// The price moves as in the [`BlackScholesEngine`](crate::BlackScholesEngine), with
/// constant rates and one constant volatility up to expiry. A path that may not
/// touch a level is counted with a mirror image of the opposite sign, which cancels
/// it on the level. For the logarithm of the price with drift $m$ and deviation $s$,
/// the density of paths that never touch $l$ is
///
/// $$ \varphi\left(\frac{y - m}{s}\right) - e^{2 m l / s^2}
///    \varphi\left(\frac{y - 2 l - m}{s}\right) $$
///
/// Two levels need a series of images, which is summed until the rest is below
/// the precision of the computer. Values follow by integrating the payoff.
///
/// # Assumptions
///
/// - **One volatility is used.** It is that of the strike for a [`BarrierOption`],
///   of the level for a [`TouchOption`] with one level, and of their geometric mean
///   for one with two. With a pronounced smile, market prices differ: these values
///   take no account of how the smile changes the chance of a touch.
/// - Rates are constant, at their average up to expiry.
/// - Greeks take the volatility as given.
/// - Levels watched once a day are moved away from the price by
///   $0.5826\\,\sigma\sqrt{\Delta t}$, where $\Delta t$ is the average time from one
///   weekday to the next, except for the last look, on the expiry date. Holidays are
///   not left out.
///   This is an approximation, poor if the price is within a day's move of a
///   level or if only a few days are left. Even otherwise it can be 1% off, because it
///   spreads weekends evenly. The
///   [`FiniteDifferenceEngine`](crate::FiniteDifferenceEngine) looks at real days.
///
/// # Method
///
/// Closed form. If interest rates are so negative that the formula for payment on a
/// touch has no real solution, that payment is integrated over time.
///
/// # References
///
/// Merton (1973), "Theory of rational option pricing". Reiner and Rubinstein
/// (1991), "Breaking down the barriers". Kunitomo and Ikeda (1992), "Pricing options
/// with curved boundaries". Broadie, Glasserman and Kou (1997), "A continuity
/// correction for discrete barrier options".
///
/// # QuantLib counterpart
///
/// `AnalyticBarrierEngine`, `AnalyticDoubleBarrierEngine`,
/// `AnalyticDoubleBarrierBinaryEngine`, `AnalyticDigitalAmericanEngine` and
/// `AnalyticDigitalAmericanKOEngine`. QuantLib refuses a price beyond the barrier
/// and has no correction for daily watching.
///
/// # Tolerance
///
/// Matches QuantLib 1.44.1 within 1e-12 of the spot price, where QuantLib's series
/// for two barriers has converged.
///
/// # Example
///
/// See [`BarrierOption`] and [`TouchOption`].
#[derive(Debug, Clone, Copy, Default)]
pub struct BarrierEngine;

impl PricingEngine<BarrierOption> for BarrierEngine {
    type Output = OptionValue;

    fn price(&self, option: &BarrierOption, market: &Market) -> Result<OptionValue> {
        option.contract.price(option, market)
    }
}

impl PricingEngine<TouchOption> for BarrierEngine {
    type Output = OptionValue;

    fn price(&self, option: &TouchOption, market: &Market) -> Result<OptionValue> {
        option.contract.price(option, market)
    }
}
