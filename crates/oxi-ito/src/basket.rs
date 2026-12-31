// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. The formulas and their sources are in joint.rs.

use oxi_ito_math::Dual;
use oxi_ito_math::ln;
use oxi_ito_time::Date;

use crate::bootstrap::WIDTH;
use crate::claim::{Payoff, Seen, Simulated};
use crate::contract::{Contract, check_level};
use crate::curve::View;
use crate::engine::gradient;
use crate::error::finite;
use crate::finite_difference::Rights;
use crate::follow::{follow_curve, follow_quotes};
use crate::joint::{self, Joint, Spread, Worth};
use crate::path::{Forward, Moves, Point};
use crate::{Error, Market, OptionKind, Result};

/// Value of an option on several underlyings, with its sensitivities.
///
/// Each one assumes that nothing else moves: not the volatilities, whatever strike they
/// belong to, and not the correlations.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct BasketValue {
    /// Net present value to the holder.
    pub npv: f64,
    /// Change of the value over one year, as time passes and spot prices stay.
    pub theta: f64,
    /// Change for one unit in all interest rates, continuously compounded.
    pub rho: f64,
    /// What each underlying does alone, in the order of the option.
    pub underlyings: Vec<UnderlyingRisk>,
    /// What each two underlyings do together.
    pub pairs: Vec<PairRisk>,
}

/// How a value moves with one of several underlyings.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct UnderlyingRisk {
    /// Name of the underlying.
    pub name: String,
    /// First derivative with respect to the spot price.
    pub delta: f64,
    /// Second derivative with respect to the spot price.
    pub gamma: f64,
    /// Derivative with respect to the volatility.
    pub vega: f64,
    /// Derivative with respect to the dividend yield, or to the rate of the base currency.
    pub dividend_rho: f64,
}

/// How a value moves with two underlyings together.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct PairRisk {
    /// Name of one underlying.
    pub first: String,
    /// Name of the other one.
    pub second: String,
    /// Second derivative with respect to both spot prices.
    pub cross_gamma: f64,
    /// Derivative with respect to the correlation.
    pub correlation: f64,
}

/// The terms that do not depend on the payoff.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Terms {
    pub(crate) names: Vec<String>,
    pub(crate) expiry: Date,
    pub(crate) quantity: f64,
    pub(crate) discount_curve: Option<String>,
    /// Strikes of the volatilities, if they were given.
    volatility_strikes: Option<Vec<f64>>,
    rights: Rights,
}

/// An option on several underlyings at one date.
trait Several {
    fn terms(&self) -> &Terms;

    /// Strike at which volatilities are read if none was given, or the forward.
    fn volatility_strike(&self) -> Option<f64>;

    /// Expected payoff of one unit.
    fn worth(&self, joint: &Joint) -> Result<Worth>;

    /// What one unit pays at these prices.
    fn amount(&self, prices: &[f64]) -> f64;

    /// Whether the order of the prices matters, rather than which underlying has which.
    fn sorts(&self) -> bool {
        false
    }
}

/// Pays on several prices at expiry.
struct OnSeveral<'a, O>(&'a O);

impl<O: Several + Send + Sync> Payoff for OnSeveral<'_, O> {
    fn pay(&self, seen: &Seen, paid: &mut [f64]) -> Result<()> {
        let last = seen.days() - 1;
        let all: Vec<&[f64]> = (0..seen.prices.len()).map(|i| seen.on(i, last)).collect();
        paid.copy_from_slice(&self.amounts(&all)?);
        Ok(())
    }

    fn amounts(&self, all: &[&[f64]]) -> Result<Vec<f64>> {
        let mut prices = vec![0.0; all.len()];
        let one = |path: usize| {
            for (price, own) in prices.iter_mut().zip(all) {
                *price = own[path];
            }
            self.0.amount(&prices)
        };
        Ok((0..all[0].len()).map(one).collect())
    }

    fn sorts(&self) -> bool {
        self.0.sorts()
    }
}

/// Everything about an option in one market.
struct Setting {
    forwards: Vec<Forward>,
    volatilities: Vec<f64>,
    joint: Joint,
    worth: Worth,
    /// Day on which the option is settled.
    end: Date,
    curve: String,
    /// Quantity times the discount factor to that day.
    scale: f64,
}

impl Terms {
    pub(crate) fn new(names: Vec<String>, expiry: Date) -> Result<Self> {
        for (i, name) in names.iter().enumerate() {
            if names[..i].contains(name) {
                return Err(Error::invalid(format!("{name:?} is given twice")));
            }
        }
        Ok(Self {
            names,
            expiry,
            quantity: 1.0,
            discount_curve: None,
            volatility_strikes: None,
            rights: Rights::AtExpiry,
        })
    }

    /// The curve for discounting.
    fn curve<'a>(&'a self, market: &'a Market) -> Result<&'a str> {
        if let Some(name) = &self.discount_curve {
            return Ok(name);
        }
        let first = market.underlying(&self.names[0])?.discount_curve();
        for name in &self.names[1..] {
            let other = market.underlying(name)?.discount_curve();
            if other != first {
                return Err(Error::invalid(format!(
                    "{:?} grows on the {first:?} curve and {name:?} on {other:?}, so the curve \
                     for discounting must be named",
                    self.names[0]
                )));
            }
        }
        Ok(first)
    }

    /// Row by row.
    pub(crate) fn correlations(&self, market: &Market) -> Result<Vec<f64>> {
        let n = self.names.len();
        let mut correlations = vec![1.0; n * n];
        for i in 0..n {
            for j in 0..i {
                let value = market.correlation(&self.names[j], &self.names[i])?;
                correlations[i * n + j] = value;
                correlations[j * n + i] = value;
            }
        }
        Ok(correlations)
    }

    /// One contract for each underlying, of which the first has the quantity.
    pub(crate) fn contracts(&self) -> Result<Vec<Contract>> {
        let mut contracts: Vec<_> = (self.names.iter())
            .map(|name| Contract::new(name, self.expiry))
            .collect();
        contracts[0].set_quantity(self.quantity)?;
        Ok(contracts)
    }

    /// The curve for discounting and the day of payment for exercise on a date.
    pub(crate) fn payment(
        &self,
        market: &Market,
        exercised: Date,
    ) -> Result<Option<(String, Date)>> {
        let mut end = exercised;
        for name in &self.names {
            end = end.max(market.underlying(name)?.settlement(exercised)?);
        }
        Ok(Some((self.curve(market)?.to_owned(), end)))
    }

    fn strike(&self, i: usize, option: &impl Several) -> Option<f64> {
        match &self.volatility_strikes {
            Some(strikes) => Some(strikes[i]),
            None => option.volatility_strike(),
        }
    }
}

/// Everything the functions below need, or nothing after expiry.
fn prepare(option: &impl Several, market: &Market) -> Result<Option<Setting>> {
    let terms = option.terms();
    if terms.rights != Rights::AtExpiry {
        return Err(Error::Unsupported(
            "early exercise on several underlyings needs the MonteCarloEngine".to_owned(),
        ));
    }
    let curve = terms.curve(market)?;
    let as_of = market.as_of();
    if terms.expiry < as_of {
        for name in &terms.names {
            market.underlying(name)?;
        }
        return Ok(None);
    }
    let n = terms.names.len();
    let mut forwards = Vec::with_capacity(n);
    let mut volatilities = vec![0.0; n];
    let mut deviations = vec![0.0; n];
    let mut end = terms.expiry;
    for (i, name) in terms.names.iter().enumerate() {
        let underlying = market.underlying(name)?;
        end = end.max(underlying.settlement(terms.expiry)?);
        forwards.push(Forward::new(market, name, terms.expiry)?);
        if terms.expiry == as_of {
            continue;
        }
        let mut paid = underlying.cash_dividends_between(as_of, terms.expiry);
        if paid.next().is_some() && !market.volatility_surface(name)?.has_smile() {
            return Err(Error::Unsupported(format!(
                "{name:?} pays cash dividends before expiry, so an option on several \
                 underlyings needs its volatilities by strike"
            )));
        }
        volatilities[i] = market.volatility(name, terms.expiry, terms.strike(i, option))?;
        deviations[i] = volatilities[i] * market.volatility_years(name, terms.expiry).sqrt();
    }
    let correlations = terms.correlations(market)?;
    let joint = Joint {
        forwards: forwards.iter().map(|f| f.value).collect(),
        deviations,
        correlations,
    };
    Ok(Some(Setting {
        worth: option.worth(&joint)?,
        scale: terms.quantity * market.curve(curve)?.discount(end)?,
        curve: curve.to_owned(),
        forwards,
        volatilities,
        joint,
        end,
    }))
}

fn price(option: &impl Several, market: &Market) -> Result<BasketValue> {
    let Terms { names, expiry, .. } = option.terms();
    let n = names.len();
    let pairs = (0..n).flat_map(|i| (i + 1..n).map(move |j| (i, j)));
    let Some(set) = prepare(option, market)? else {
        let one = |name: &String| UnderlyingRisk {
            name: name.clone(),
            ..UnderlyingRisk::default()
        };
        let two = |(i, j): (usize, usize)| PairRisk {
            first: names[i].clone(),
            second: names[j].clone(),
            ..PairRisk::default()
        };
        return Ok(BasketValue {
            underlyings: names.iter().map(one).collect(),
            pairs: pairs.map(two).collect(),
            ..BasketValue::default()
        });
    };
    let (worth, scale) = (&set.worth, set.scale);
    let curve = market.curve(&set.curve)?;
    let mut rho = -worth.value * curve.time(set.end);
    let mut theta = 0.0;
    // Relative change of the forward for one unit of the spot price.
    let mut levers = Vec::with_capacity(n);
    let mut underlyings = Vec::with_capacity(n);
    for (i, name) in names.iter().enumerate() {
        let (forward, carry) = (&set.forwards[i], worth.forwards[i]);
        let deviation = set.joint.deviations[i];
        let mut points = vec![Point {
            date: *expiry,
            strike: 0.0,
            carry,
            variance: if deviation > 0.0 {
                0.5 * worth.deviations[i] / deviation
            } else {
                0.0
            },
            volatility: set.volatilities[i],
        }];
        forward.pass_on(carry, &mut points);
        let moves = Moves::new(market, name, &points)?;
        let lever = forward.lever / market.underlying(name)?.spot();
        levers.push(lever);
        rho += moves.rho;
        theta += moves.theta;
        underlyings.push(UnderlyingRisk {
            name: name.clone(),
            delta: scale * carry * lever,
            gamma: scale * worth.seconds[i * n + i] * lever * lever,
            vega: scale * moves.vega,
            dividend_rho: scale * moves.dividend_rho,
        });
    }
    // Interest accrues over the days up to expiry.
    let days = |to: Date| f64::from(to.unix_days() - market.as_of().unix_days());
    let years = market.volatility_years(&names[0], *expiry);
    if years > 0.0 {
        let share = days(*expiry) / days(set.end);
        theta -= worth.value * ln(curve.discount(set.end)?) * share / years;
    }
    let two = |(i, j): (usize, usize)| PairRisk {
        first: names[i].clone(),
        second: names[j].clone(),
        cross_gamma: scale * worth.seconds[i * n + j] * levers[i] * levers[j],
        correlation: scale * worth.correlations[i * n + j],
    };
    Ok(BasketValue {
        npv: scale * worth.value,
        theta: scale * theta,
        rho: scale * rho,
        underlyings,
        pairs: pairs.map(two).collect(),
    })
}

fn npv(option: &impl Several, market: &Market) -> Result<f64> {
    Ok(prepare(option, market)?.map_or(0.0, |set| set.scale * set.worth.value))
}

fn quote_sensitivities(option: &impl Several, market: &Market, curve: &str) -> Result<Vec<f64>> {
    let Some(set) = prepare(option, market)? else {
        return Ok(vec![0.0; market.quote_count(curve)?]);
    };
    let terms = option.terms();
    let own = market.curve(&set.curve)?;
    let (time, scale) = (own.time(set.end), set.worth.value / own.discount(set.end)?);
    let mut total = gradient(market, curve, [&set.curve], |views| {
        Ok::<Dual<WIDTH>, Error>(View::discount(&views[0], time)? * scale)
    })?;
    for (i, name) in terms.names.iter().enumerate() {
        let root = market.volatility_years(name, terms.expiry).sqrt();
        let slopes = (set.worth.forwards[i], set.worth.deviations[i] * root);
        let strike = terms.strike(i, option);
        let more = follow_curve(market, name, terms.expiry, strike, slopes, curve)?;
        total.iter_mut().zip(more).for_each(|(x, y)| *x += y);
    }
    total.iter_mut().for_each(|x| *x *= set.scale);
    Ok(total)
}

fn volatility_sensitivities(
    option: &impl Several,
    market: &Market,
    underlying: &str,
) -> Result<Vec<f64>> {
    let terms = option.terms();
    let Some(i) = terms.names.iter().position(|name| name == underlying) else {
        return Err(Error::invalid(format!(
            "the option does not depend on {underlying:?}"
        )));
    };
    let vega = prepare(option, market)?.map_or(0.0, |set| {
        let root = market.volatility_years(underlying, terms.expiry).sqrt();
        set.scale * set.worth.deviations[i] * root
    });
    let strike = terms.strike(i, option);
    follow_quotes(market, underlying, terms.expiry, strike, vega)
}

macro_rules! several_methods {
    ($name:ident) => {
        impl $name {
            /// Sets the number of units, negative for options sold.
            pub fn with_quantity(mut self, quantity: f64) -> Result<Self> {
                self.terms.quantity = finite("quantity", quantity)?;
                Ok(self)
            }

            /// Discounts on a named curve, such as that of the collateral, instead of
            /// the curve on which all underlyings grow.
            pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
                self.terms.discount_curve = Some(name.into());
                self
            }

            /// Reads the volatility of each underlying at a strike of its own, in the
            /// order of the option.
            pub fn with_volatility_strikes(mut self, strikes: &[f64]) -> Result<Self> {
                if strikes.len() != self.terms.names.len() {
                    return Err(Error::invalid(format!(
                        "{} strikes for the volatilities of {} underlyings",
                        strikes.len(),
                        self.terms.names.len()
                    )));
                }
                for &strike in strikes {
                    check_level("strike", strike)?;
                }
                self.terms.volatility_strikes = Some(strikes.to_vec());
                Ok(self)
            }

            /// Lets it be exercised on any day up to expiry. Only the
            /// [`MonteCarloEngine`](crate::MonteCarloEngine) can then value it.
            pub fn exercisable_at_any_time(mut self) -> Self {
                self.terms.rights = Rights::Always;
                self
            }

            /// Lets it be exercised on these dates, as well as on its expiry date. Only the
            /// [`MonteCarloEngine`](crate::MonteCarloEngine) can then value it.
            pub fn exercisable_on(mut self, dates: &[Date]) -> Result<Self> {
                self.terms.rights = Rights::on(dates, self.terms.expiry)?;
                Ok(self)
            }

            /// Dates on which it can be exercised before expiry, or `None` for every day.
            pub fn exercise_dates(&self) -> Option<&[Date]> {
                self.terms.rights.dates()
            }

            /// Names of the underlyings.
            pub fn underlyings(&self) -> &[String] {
                &self.terms.names
            }

            /// Whether this is a call or a put.
            pub fn kind(&self) -> OptionKind {
                self.kind
            }

            /// The strike.
            pub fn strike(&self) -> f64 {
                self.strike
            }

            /// The expiry date.
            pub fn expiry(&self) -> Date {
                self.terms.expiry
            }

            /// Number of units.
            pub fn quantity(&self) -> f64 {
                self.terms.quantity
            }

            /// Name of the curve used for discounting, if not that of the underlyings.
            pub fn discount_curve(&self) -> Option<&str> {
                self.terms.discount_curve.as_deref()
            }

            /// Strikes at which volatilities are read, if they were given.
            pub fn volatility_strikes(&self) -> Option<&[f64]> {
                self.terms.volatility_strikes.as_deref()
            }

            /// Values it, with sensitivities to each underlying and each correlation.
            pub fn price(&self, market: &Market) -> Result<BasketValue> {
                price(self, market)
            }

            /// Exact derivatives of the NPV with respect to each quote of a curve, per
            /// unit of quote and in quote order.
            ///
            /// The curve must have been built from quotes. It is followed wherever the
            /// option uses it, also where it moves the forward at which a volatility is
            /// read.
            pub fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
                quote_sensitivities(self, market, curve)
            }

            /// Exact derivatives of the NPV with respect to each volatility quote of one
            /// of the underlyings, in the order of
            /// [`Volatility::quotes`](crate::Volatility::quotes).
            pub fn volatility_sensitivities(
                &self,
                market: &Market,
                underlying: &str,
            ) -> Result<Vec<f64>> {
                volatility_sensitivities(self, market, underlying)
            }
        }

        impl Simulated for $name {
            fn contracts(&self, _: &Market) -> Result<Vec<Contract>> {
                self.terms.contracts()
            }

            fn strike(&self, i: usize, market: &Market) -> Result<Option<f64>> {
                match self.terms.strike(i, self) {
                    Some(strike) => Ok(Some(strike)),
                    None => {
                        let forward =
                            market.option_forward(&self.terms.names[i], self.terms.expiry);
                        forward.map(Some)
                    }
                }
            }

            fn correlations(&self, market: &Market) -> Result<Vec<f64>> {
                self.terms.correlations(market)
            }

            fn payment(&self, market: &Market, exercised: Date) -> Result<Option<(String, Date)>> {
                self.terms.payment(market, exercised)
            }

            fn rights(&self) -> Rights {
                self.terms.rights.clone()
            }

            fn payoff<'a>(&'a self, _: &'a Market) -> Result<(Vec<i32>, Box<dyn Payoff + 'a>)> {
                Ok((Vec::new(), Box::new(OnSeveral(self))))
            }
        }

        impl crate::Instrument for $name {
            fn npv(&self, market: &Market) -> Result<f64> {
                npv(self, market)
            }

            fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
                $name::quote_sensitivities(self, market, curve)
            }
        }
    };
}

/// An option on the best or the worst of several prices, also called a rainbow option.
///
/// A call on the best of two pays $\max(\max(S_1, S_2) - K, 0)$ at expiry. The value is
/// Stulz's closed form. Volatilities are read at the strike unless
/// [`with_volatility_strikes`](Self::with_volatility_strikes) says otherwise, and at the
/// forward if the strike is zero.
///
/// ```
/// use oxi_ito::{Date, DayCount, DiscountCurve, Market, OptionKind, RainbowOption, Underlying};
/// use oxi_ito::Volatility;
///
/// let today = Date::new(2026, 3, 16)?;
/// let expiry = Date::new(2027, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_underlying("BOLT", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?
///     .with_volatility("BOLT", Volatility::flat(0.35)?)?
///     .with_correlation("ACME", "BOLT", 0.6)?;
///
/// let best = RainbowOption::best_of("ACME", "BOLT", OptionKind::Call, 100.0, expiry)?;
/// let value = best.price(&market)?;
/// // Moving together makes the better one less good.
/// assert!(value.pairs[0].correlation < 0.0);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct RainbowOption {
    terms: Terms,
    kind: OptionKind,
    strike: f64,
    is_best: bool,
}

impl RainbowOption {
    /// One option bought on the higher of two prices. The strike can be zero.
    pub fn best_of(
        first: impl Into<String>,
        second: impl Into<String>,
        kind: OptionKind,
        strike: f64,
        expiry: Date,
    ) -> Result<Self> {
        if !(strike >= 0.0 && strike.is_finite()) {
            return Err(Error::invalid(format!(
                "strike must be zero or more, got {strike}"
            )));
        }
        Ok(Self {
            terms: Terms::new(vec![first.into(), second.into()], expiry)?,
            kind,
            strike,
            is_best: true,
        })
    }

    /// One option bought on the lower of two prices. The strike can be zero.
    pub fn worst_of(
        first: impl Into<String>,
        second: impl Into<String>,
        kind: OptionKind,
        strike: f64,
        expiry: Date,
    ) -> Result<Self> {
        Ok(Self {
            is_best: false,
            ..Self::best_of(first, second, kind, strike, expiry)?
        })
    }

    /// One option bought on the highest of any number of prices, or on the lowest one if not
    /// `is_best`.
    ///
    /// For more than two there is no closed form: use the
    /// [`MonteCarloEngine`](crate::MonteCarloEngine).
    pub fn of_many(
        names: &[&str],
        kind: OptionKind,
        is_best: bool,
        strike: f64,
        expiry: Date,
    ) -> Result<Self> {
        let [first, second, ..] = names else {
            return Err(Error::invalid(
                "the best or worst price needs at least two underlyings",
            ));
        };
        let two = Self::best_of(*first, *second, kind, strike, expiry)?;
        let names = names.iter().map(|&name| name.to_owned()).collect();
        Ok(Self {
            terms: Terms::new(names, expiry)?,
            is_best,
            ..two
        })
    }

    /// Whether the higher price counts, rather than the lower one.
    pub fn is_best(&self) -> bool {
        self.is_best
    }
}

several_methods!(RainbowOption);

impl Several for RainbowOption {
    fn terms(&self) -> &Terms {
        &self.terms
    }

    fn volatility_strike(&self) -> Option<f64> {
        (self.strike > 0.0).then_some(self.strike)
    }

    fn worth(&self, joint: &Joint) -> Result<Worth> {
        if self.terms.names.len() != 2 {
            return Err(Error::Unsupported(
                "the best or worst of more than two prices needs the MonteCarloEngine".to_owned(),
            ));
        }
        Ok(joint::best_or_worst(
            joint,
            self.kind,
            self.is_best,
            self.strike,
        ))
    }

    fn amount(&self, prices: &[f64]) -> f64 {
        let best = |a: f64, b: f64| if self.is_best { a.max(b) } else { a.min(b) };
        let price = prices.iter().copied().reduce(best).unwrap_or(0.0);
        (self.kind.sign() * (price - self.strike)).max(0.0)
    }

    fn sorts(&self) -> bool {
        true
    }
}

/// How a [`SpreadOption`] is valued.
///
/// All of them are approximations unless the strike is zero, where each gives Margrabe's
/// exact formula.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum SpreadEngine {
    /// Integrates over the prices, as for a [`BasketOption`], which says how accurate
    /// that is.
    #[default]
    Choi,
    /// Bjerksund and Stensland's formula: what the option is worth if it is exercised
    /// by a simple rule that is close to the best one. Always a little too low, usually by
    /// less than 0.03 for prices of 100, but by more for high strikes and volatilities.
    BjerksundStensland,
    /// Kirk's formula, which takes the second price and the strike together to be
    /// lognormal. Common for energy, and least accurate if prices move closely together
    /// or the strike is large.
    Kirk,
}

/// An option on the difference between two prices.
///
/// A call pays $\max(S_1 - S_2 - K, 0)$ at expiry. The strike can be zero or negative.
/// Volatilities are read at the forward of each underlying unless
/// [`with_volatility_strikes`](Self::with_volatility_strikes) says otherwise.
///
/// ```
/// use oxi_ito::{Date, DayCount, DiscountCurve, Market, OptionKind, SpreadEngine, SpreadOption};
/// use oxi_ito::{Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let expiry = Date::new(2027, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("DIESEL", Underlying::new(110.0, "USD")?)
///     .with_underlying("CRUDE", Underlying::new(100.0, "USD")?)
///     .with_volatility("DIESEL", Volatility::flat(0.35)?)?
///     .with_volatility("CRUDE", Volatility::flat(0.30)?)?
///     .with_correlation("DIESEL", "CRUDE", 0.8)?;
///
/// let spread = SpreadOption::new("DIESEL", "CRUDE", OptionKind::Call, 5.0, expiry)?;
/// let npv = spread.price(&market)?.npv;
/// let quick = spread.with_engine(SpreadEngine::Kirk).price(&market)?.npv;
/// assert!((npv - quick).abs() < 0.05);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct SpreadOption {
    terms: Terms,
    kind: OptionKind,
    strike: f64,
    engine: SpreadEngine,
}

impl SpreadOption {
    /// One option bought, on the first price less the second.
    pub fn new(
        first: impl Into<String>,
        second: impl Into<String>,
        kind: OptionKind,
        strike: f64,
        expiry: Date,
    ) -> Result<Self> {
        Ok(Self {
            terms: Terms::new(vec![first.into(), second.into()], expiry)?,
            kind,
            strike: finite("strike", strike)?,
            engine: SpreadEngine::default(),
        })
    }

    /// Chooses how the option is valued.
    pub fn with_engine(mut self, engine: SpreadEngine) -> Self {
        self.engine = engine;
        self
    }

    /// How the option is valued.
    pub fn engine(&self) -> SpreadEngine {
        self.engine
    }
}

several_methods!(SpreadOption);

impl Several for SpreadOption {
    fn terms(&self) -> &Terms {
        &self.terms
    }

    fn volatility_strike(&self) -> Option<f64> {
        None
    }

    fn worth(&self, joint: &Joint) -> Result<Worth> {
        Ok(match self.engine {
            SpreadEngine::BjerksundStensland => {
                Spread::BjerksundStensland.worth(joint, self.kind, self.strike)
            }
            SpreadEngine::Choi if self.strike != 0.0 => {
                joint::basket(joint, self.kind, &[1.0, -1.0], self.strike)
            }
            // Exact without a strike.
            SpreadEngine::Choi | SpreadEngine::Kirk => {
                Spread::Kirk.worth(joint, self.kind, self.strike)
            }
        })
    }

    fn amount(&self, prices: &[f64]) -> f64 {
        (self.kind.sign() * (prices[0] - prices[1] - self.strike)).max(0.0)
    }
}

/// An option on a weighted sum of prices.
///
/// A call pays $\max(\sum_i w_i S_i - K, 0)$ at expiry. Weights can be negative, and so
/// can the strike.
///
/// The value comes from integrating over the factors that move the prices, by Choi's
/// method. That is an approximation. In tests with two and three prices near 100, it is
/// within 0.0005 of an independent integral for standard deviations of up to 60% at
/// expiry. It gets worse beyond that, up to about 0.03 at 150% if prices move in opposite
/// directions. With many different underlyings the number of points is limited, which costs
/// some accuracy too.
///
/// Volatilities are read at the forward of each underlying unless
/// [`with_volatility_strikes`](Self::with_volatility_strikes) says otherwise. No choice
/// of one strike for each gives a smile its full effect on a basket.
///
/// ```
/// use oxi_ito::{BasketOption, Date, DayCount, DiscountCurve, Market, OptionKind, Underlying};
/// use oxi_ito::Volatility;
///
/// let today = Date::new(2026, 3, 16)?;
/// let expiry = Date::new(2027, 3, 16)?;
/// let mut market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?);
/// for (name, volatility) in [("ACME", 0.25), ("BOLT", 0.35), ("CORE", 0.2)] {
///     market = market
///         .with_underlying(name, Underlying::new(100.0, "USD")?)
///         .with_volatility(name, Volatility::flat(volatility)?)?;
/// }
/// let market = market.with_correlations(&[
///     ("ACME", "BOLT", 0.6),
///     ("ACME", "CORE", 0.5),
///     ("BOLT", "CORE", 0.4),
/// ])?;
///
/// let weights = [("ACME", 0.5), ("BOLT", 0.3), ("CORE", 0.2)];
/// let basket = BasketOption::new(&weights, OptionKind::Call, 100.0, expiry)?;
/// let value = basket.price(&market)?;
/// assert_eq!(value.underlyings[1].name, "BOLT");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct BasketOption {
    terms: Terms,
    weights: Vec<f64>,
    kind: OptionKind,
    strike: f64,
}

impl BasketOption {
    /// One option bought, on underlyings with their weights.
    pub fn new(
        weights: &[(&str, f64)],
        kind: OptionKind,
        strike: f64,
        expiry: Date,
    ) -> Result<Self> {
        if weights.is_empty() {
            return Err(Error::invalid("a basket needs at least one underlying"));
        }
        for &(_, weight) in weights {
            finite("weight", weight)?;
        }
        let names = weights.iter().map(|w| w.0.to_owned()).collect();
        Ok(Self {
            terms: Terms::new(names, expiry)?,
            weights: weights.iter().map(|w| w.1).collect(),
            kind,
            strike: finite("strike", strike)?,
        })
    }

    /// Weights, in the order of the underlyings.
    pub fn weights(&self) -> &[f64] {
        &self.weights
    }
}

several_methods!(BasketOption);

impl Several for BasketOption {
    fn terms(&self) -> &Terms {
        &self.terms
    }

    fn volatility_strike(&self) -> Option<f64> {
        None
    }

    fn worth(&self, joint: &Joint) -> Result<Worth> {
        Ok(joint::basket(joint, self.kind, &self.weights, self.strike))
    }

    fn amount(&self, prices: &[f64]) -> f64 {
        let sum: f64 = prices.iter().zip(&self.weights).map(|(p, w)| p * w).sum();
        (self.kind.sign() * (sum - self.strike)).max(0.0)
    }
}
