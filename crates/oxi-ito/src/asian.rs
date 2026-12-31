// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. See average.rs for the methods and their sources.

use oxi_ito_math::{exp, ln};
use oxi_ito_time::Date;

use crate::average::{Expected, choi, geometric, turnbull_wakeman};
use crate::contract::{Contract, check_level, refuse_model};
use crate::course::{Average, Course};
use crate::finite_difference::{FiniteDifferenceEngine, Gridded, Part};
use crate::path::{self, Outlook, Path, Point, growth, path_methods};
use crate::rest::rest_variance;
use crate::{Error, Market, OptionKind, OptionValue, PricingEngine, Result};
use oxi_ito_math::{Dual, Real};

/// An option on the average price over given dates, paid at expiry.
///
/// Prices on dates before the market date come from
/// [`Market::with_past_prices`]. Today's price is the spot price, unless it is among
/// them.
///
/// ```
/// use oxi_ito::{AsianOption, Calendar, Date, DayCount, DiscountCurve, EuropeanOption};
/// use oxi_ito::{Market, OptionKind::Call, Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
///
/// // The average close of the last weeks before expiry.
/// let (first, expiry) = (Date::new(2026, 11, 2)?, Date::new(2026, 12, 18)?);
/// let dates: Vec<Date> = Calendar::Nyse.business_days(first, expiry).collect();
/// let option = AsianOption::new("ACME", Call, 100.0, expiry, &dates)?;
/// let ordinary = EuropeanOption::new("ACME", Call, 100.0, expiry)?;
/// assert!(option.price(&market)?.npv < ordinary.price(&market)?.npv);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct AsianOption {
    contract: Contract,
    kind: OptionKind,
    /// None if the average is the strike.
    strike: Option<f64>,
    dates: Vec<Date>,
    geometric: bool,
    engine: AsianEngine,
}

impl AsianOption {
    /// One option bought, on the arithmetic average.
    ///
    /// Dates must not repeat or lie after expiry. They can be in any order.
    pub fn new(
        underlying: impl Into<String>,
        kind: OptionKind,
        strike: f64,
        expiry: Date,
        dates: &[Date],
    ) -> Result<Self> {
        let strike = Some(check_level("strike", strike)?);
        Self::checked(underlying, kind, strike, expiry, dates)
    }

    /// One option bought, whose strike is the arithmetic average. A call pays what the price
    /// at expiry is above it, and a put what it is below it.
    ///
    /// There is no formula: use the [`MonteCarloEngine`](crate::MonteCarloEngine).
    pub fn floating(
        underlying: impl Into<String>,
        kind: OptionKind,
        expiry: Date,
        dates: &[Date],
    ) -> Result<Self> {
        Self::checked(underlying, kind, None, expiry, dates)
    }

    fn checked(
        underlying: impl Into<String>,
        kind: OptionKind,
        strike: Option<f64>,
        expiry: Date,
        dates: &[Date],
    ) -> Result<Self> {
        let mut dates = dates.to_vec();
        dates.sort_unstable();
        let Some(&last) = dates.last() else {
            return Err(Error::invalid("an average needs at least one date"));
        };
        if let Some(pair) = dates.windows(2).find(|p| p[0] == p[1]) {
            return Err(Error::invalid(format!(
                "the date {} is given twice",
                pair[0]
            )));
        }
        if last > expiry {
            return Err(Error::invalid(format!(
                "the average ends on {last}, after the expiry {expiry}"
            )));
        }
        Ok(Self {
            contract: Contract::new(underlying, expiry),
            kind,
            strike,
            dates,
            geometric: false,
            engine: AsianEngine::default(),
        })
    }

    /// Uses the geometric average: the n-th root of the product of n prices.
    pub fn with_geometric_average(mut self) -> Self {
        self.geometric = true;
        self
    }

    /// Chooses how arithmetic averages are valued.
    pub fn with_engine(mut self, engine: AsianEngine) -> Self {
        self.engine = engine;
        self
    }

    /// Whether this is a call or a put.
    pub fn kind(&self) -> OptionKind {
        self.kind
    }

    /// The strike, unless it is the average.
    pub fn strike(&self) -> Option<f64> {
        self.strike
    }

    /// The strike, for methods that need one.
    fn fixed(&self) -> Result<f64> {
        self.strike.ok_or_else(|| {
            Error::Unsupported(
                "an option whose strike is the average needs the MonteCarloEngine".to_owned(),
            )
        })
    }

    /// The dates whose prices are averaged, in order.
    pub fn dates(&self) -> &[Date] {
        &self.dates
    }

    /// Whether the average is geometric.
    pub fn is_geometric(&self) -> bool {
        self.geometric
    }

    /// How arithmetic averages are valued.
    pub fn engine(&self) -> AsianEngine {
        self.engine
    }

    fn last_date(&self) -> Date {
        self.dates[self.dates.len() - 1]
    }

    /// Whether cash dividends change any price that is averaged.
    fn sees_cash(&self, market: &Market) -> Result<bool> {
        let underlying = market.underlying(&self.contract.underlying)?;
        let mut paid = underlying.cash_dividends_between(market.as_of(), self.last_date());
        Ok(paid.next().is_some())
    }

    /// The grid to use, if there is one or if only a grid will do.
    fn grid(&self, market: &Market) -> Result<Option<FiniteDifferenceEngine>> {
        // Once all prices are known, the average is certain.
        if self.last_date() <= market.as_of() {
            return Ok(None);
        }
        if self.contract.engine.is_some() {
            return Ok(self.contract.engine);
        }
        if !self.sees_cash(market)? {
            return Ok(None);
        }
        let name = &self.contract.underlying;
        let quoted = market.volatility_surface(name)?.has_smile();
        let closed = quoted && !self.geometric;
        Ok((!closed).then(FiniteDifferenceEngine::default))
    }

    pub(crate) fn known<'a>(&'a self, market: &'a Market) -> Result<Vec<f64>> {
        let past = self.dates.iter().take_while(|&&d| d <= market.as_of());
        let name = &self.contract.underlying;
        let mut known = Vec::new();
        for &date in past {
            known.extend(market.past_price(name, date)?);
        }
        Ok(known)
    }
}

path_methods!(
    AsianOption,
    grid,
    "engine that suits it: the [`FiniteDifferenceEngine`](crate::FiniteDifferenceEngine) if it \
     was chosen, or if there are cash dividends and either the average is geometric or \
     volatility is the same at all strikes, and the [`AsianEngine`] it holds otherwise"
);

impl Gridded for AsianOption {
    fn parts(&self) -> Vec<Part> {
        Vec::new()
    }

    fn course(&self, market: &Market) -> Result<Option<Course>> {
        let known = self.known(market)?;
        let as_of = market.as_of().unix_days();
        let rest = self.dates[known.len()..].iter();
        Ok(Some(Course::Average(Average {
            kind: self.kind,
            strike: self.fixed()?,
            geometric: self.geometric,
            count: self.dates.len() as f64,
            known: if self.geometric {
                known.iter().map(|p| ln(*p)).sum()
            } else {
                known.iter().sum()
            },
            days: rest.map(|d| d.unix_days() - as_of).collect(),
        })))
    }

    /// Each date has a volatility of its own.
    fn single_strike(&self) -> Option<f64> {
        None
    }
}

impl Path for AsianOption {
    fn contract(&self) -> &Contract {
        &self.contract
    }

    fn outlook(&self, market: &Market) -> Result<Outlook> {
        let name = &self.contract.underlying;
        let as_of = market.as_of();
        if self.last_date() > as_of {
            refuse_model(
                market,
                name,
                "options on averages need the MonteCarloEngine",
            )?;
        }
        if self.sees_cash(market)? {
            return self.outlook_with_cash(market);
        }
        let fixed = self.fixed()?;
        let known = self.known(market)?;
        let rest = &self.dates[known.len()..];
        let count = self.dates.len() as f64;
        let mut forwards = Vec::with_capacity(rest.len());
        for &date in rest {
            forwards.push(market.option_forward(name, date)?);
        }

        // What the prices still to come must average for the option to be at the money.
        // Quoted volatilities belong to such strikes, not to what is left to pay.
        let seen = known
            .iter()
            .chain(forwards.iter().take(rest.partition_point(|&d| d <= as_of)));
        let left = count - seen.clone().count() as f64;
        let strike = if self.geometric {
            let logs: f64 = seen.map(|p| ln(*p)).sum();
            exp((count * ln(fixed) - logs) / left)
        } else {
            (count * fixed - seen.sum::<f64>()) / left
        };
        let strike = if strike.is_finite() { strike } else { 0.0 };

        let mut volatilities = vec![0.0; rest.len()];
        let mut variances = vec![0.0; rest.len()];
        let mut before = 0.0;
        // With so much paid in already that exercise is certain, volatility has no effect.
        for (i, &date) in rest.iter().enumerate().filter(|_| strike > 0.0) {
            if date > as_of {
                volatilities[i] = market.volatility(name, date, Some(strike))?;
                variances[i] = volatilities[i].powi(2) * market.volatility_years(name, date);
            }
            if variances[i] < before * (1.0 - 1e-12) {
                return Err(Error::invalid(format!(
                    "total variance at a strike of {strike} falls between {} and {date}, so no \
                     prices on these dates fit the volatilities of {name:?}",
                    rest[i - 1]
                )));
            }
            variances[i] = variances[i].max(before);
            before = variances[i];
        }

        let sign = self.kind.sign();
        let Expected {
            value,
            forwards: slopes,
            variances: moves,
            curvature,
        } = if self.geometric {
            let logs = known.iter().map(|p| ln(*p)).sum();
            geometric(sign, &forwards, &variances, logs, fixed, count)
        } else {
            let left = fixed - known.iter().sum::<f64>() / count;
            match self.engine {
                AsianEngine::Choi => choi(sign, &forwards, &variances, left, count),
                AsianEngine::TurnbullWakeman => {
                    turnbull_wakeman(sign, &forwards, &variances, left, count)
                }
            }
        };
        let points = (rest.iter().enumerate())
            .map(|(i, &date)| Point {
                date,
                strike,
                carry: slopes[i] * forwards[i],
                variance: moves[i],
                volatility: volatilities[i],
            })
            .filter(|p| p.strike > 0.0 || p.variance == 0.0)
            .collect();
        Ok(Outlook {
            value,
            curvature,
            points,
            ..Outlook::default()
        })
    }
}

/// A price still to come, split as in [`crate::rest`].
struct Later {
    date: Date,
    growth: f64,
    /// Value today of the dividends paid after it.
    later: f64,
    /// Volatility and total variance as quoted.
    volatility: f64,
    variance: f64,
}

impl AsianOption {
    fn expected(&self, sign: f64, f: &[f64], w: &[f64], strike: f64) -> Expected {
        let count = self.dates.len() as f64;
        match self.engine {
            AsianEngine::Choi => choi(sign, f, w, strike, count),
            AsianEngine::TurnbullWakeman => turnbull_wakeman(sign, f, w, strike, count),
        }
    }

    /// The value of dividends still to come is known, so it only lowers the strike. The
    /// rest of the price is lognormal, with the variance at which it gives options the
    /// values quoted for the whole price.
    fn outlook_with_cash(&self, market: &Market) -> Result<Outlook> {
        let fixed = self.fixed()?;
        let name = &self.contract.underlying;
        let (underlying, as_of) = (market.underlying(name)?, market.as_of());
        if self.geometric || !market.volatility_surface(name)?.has_smile() {
            return Err(Error::Unsupported(
                "with cash dividends, options on a geometric average and those at one volatility \
                 for all strikes need the FiniteDifferenceEngine"
                    .to_owned(),
            ));
        }
        let mut paid = Vec::new();
        for (date, amount) in underlying.cash_dividends_between(as_of, self.last_date()) {
            paid.push((date, amount / growth(market, underlying, date)?));
        }
        let all: f64 = paid.iter().map(|p| p.1).sum();
        let known = self.known(market)?;
        let rest = &self.dates[known.len()..];
        let count = self.dates.len() as f64;
        let spot = underlying.spot();

        // As without dividends, all volatilities are those at the average still needed.
        let today = rest.first() == Some(&as_of);
        let seen = known.iter().sum::<f64>() + if today { spot } else { 0.0 };
        let left = (rest.len() - usize::from(today)) as f64;
        let place = (count * fixed - seen) / left;
        let mut parts = Vec::with_capacity(rest.len());
        for &date in rest {
            let years = market.volatility_years(name, date);
            let volatility = if date > as_of && place > 0.0 {
                market.volatility(name, date, Some(place))?
            } else {
                0.0
            };
            let later = paid.iter().filter(|p| p.0 > date).map(|p| p.1);
            parts.push(Later {
                date,
                growth: growth(market, underlying, date)?,
                later: later.sum(),
                volatility,
                variance: volatility * volatility * years,
            });
        }

        let (sign, strike) = (self.kind.sign(), fixed - known.iter().sum::<f64>() / count);
        // Value and derivatives: for each date, with respect to the logarithm of the growth
        // up to it, the rest of the price, its known part and the quoted variance.
        let solve = |spot: f64| -> Result<(f64, Vec<[f64; 3]>)> {
            if spot <= all {
                return Err(crate::rest::too_much(name));
            }
            let (mut f, mut w, mut own) = (Vec::new(), Vec::new(), Vec::new());
            let (mut strike, mut before) = (strike, 0.0);
            for p in &parts {
                let (risky, floor) = ((spot - all) * p.growth, p.later * p.growth);
                strike -= floor / count;
                let found = rest_variance(
                    Dual::<3>::variable(risky, 0),
                    Dual::variable(floor, 1),
                    place.into(),
                    Dual::variable(p.variance, 2),
                );
                // Where options are worth nothing, variance does not matter either.
                let found = found.filter(|_| place > 0.0).unwrap_or(before.into());
                if found.value() < before * (1.0 - 1e-9) {
                    return Err(Error::invalid(format!(
                        "total variance at a strike of {place} falls before {}, so no prices \
                         fit the volatilities of {name:?}",
                        p.date
                    )));
                }
                before = found.value().max(before);
                f.push(risky);
                w.push(before);
                own.push(found.slopes());
            }
            let e = self.expected(sign, &f, &w, strike);
            // The value is proportional to forwards and strike together.
            let by_strike = if strike > 0.0 {
                let assets: f64 = e.forwards.iter().zip(&f).map(|(d, f)| d * f).sum();
                (e.value - assets) / strike
            } else {
                -sign.max(0.0)
            };
            let one = |i: usize| {
                let [risky, floor, variance] = own[i].map(|x| x * e.variances[i]);
                let growth = parts[i].growth;
                [
                    (e.forwards[i] + risky) * growth,
                    (floor - by_strike / count) * growth,
                    variance,
                ]
            };
            Ok((e.value, (0..f.len()).map(one).collect()))
        };
        let (value, slopes) = solve(spot)?;
        let mut result = Outlook {
            value,
            ..Outlook::default()
        };
        for (p, [risky, floor, variance]) in parts.iter().zip(&slopes) {
            result.points.push(Point {
                date: p.date,
                strike: place,
                carry: risky * (spot - all) + floor * p.later,
                variance: if p.date > as_of { *variance } else { 0.0 },
                volatility: p.volatility,
            });
        }
        for &(date, amount) in &paid {
            let mut carry = 0.0;
            for (p, [risky, floor, _]) in parts.iter().zip(&slopes) {
                carry += risky * amount;
                if date > p.date {
                    carry -= floor * amount;
                }
            }
            result.points.push(Point::growth(date, carry));
        }
        // Delta is exact, so its differences are accurate.
        let step = 2e-3 * (spot - all);
        let delta = |spot: f64| Ok::<_, Error>(solve(spot)?.1.iter().map(|s| s[0]).sum::<f64>());
        let change = delta(spot + step)? - delta(spot - step)?;
        result.curvature = change / (2.0 * step) * spot * spot;
        Ok(result)
    }
}

/// Values options on averages.
///
/// # Model
///
/// The price on each date is lognormal around its forward, with the volatility quoted
/// for that date. Volatilities are taken at one strike: the average that the prices still
/// to come need for the option to be at the money.
///
/// Geometric averages of such prices are lognormal too, so their options are worth
/// [Black's formula](crate::black_price). Arithmetic averages have no closed form:
///
/// - [`Choi`](Self::Choi) splits the prices into independent factors. It solves the one
///   that moves the average most in closed form and integrates over the others.
/// - [`TurnbullWakeman`](Self::TurnbullWakeman) takes the average to be lognormal, with
///   the mean and variance that it really has.
///
/// # Assumptions
///
/// - A smile enters only through the volatilities at that strike. For all of it, use a
///   [`FiniteDifferenceEngine`] with local volatility.
/// - Total variance at that strike must not fall from one date to the next, which is an
///   [`Error::InvalidInput`].
/// - With cash dividends, volatilities must be quoted by strike. The known value of the
///   dividends then only lowers the strike of an arithmetic average. In other cases
///   options use the [`FiniteDifferenceEngine`] by themselves.
///
/// # Tolerance
///
/// `Choi` is within 0.00001 of an independent method for a price of 100 and total
/// variances up to 0.36, which is a volatility of 60% for one year. `TurnbullWakeman` is
/// off by 0.05 for a volatility of 25% and by 0.4 for one of 60%, but it takes
/// microseconds where `Choi` takes up to milliseconds. Gamma, vega and the sensitivities of
/// `Choi` are derivatives of the exact value, and as accurate as the price.
///
/// # References
///
/// Choi (2018), "Sum of all Black-Scholes-Merton models". Turnbull and Wakeman (1991), "A
/// quick algorithm for pricing European average options". Levy (1992), "Pricing European
/// average rate currency options". QuantLib's counterparts are `ChoiAsianEngine`,
/// `TurnbullWakemanAsianEngine` and `AnalyticDiscreteGeometricAveragePriceAsianEngine`.
///
/// # Example
///
/// See [`AsianOption`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum AsianEngine {
    /// Integration over factors, accurate and the default.
    #[default]
    Choi,
    /// A lognormal approximation, fast.
    TurnbullWakeman,
}

impl PricingEngine<AsianOption> for AsianEngine {
    type Output = OptionValue;

    fn price(&self, option: &AsianOption, market: &Market) -> Result<OptionValue> {
        path::price(&option.clone().with_engine(*self), market)
    }
}
