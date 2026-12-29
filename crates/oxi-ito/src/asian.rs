// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. See average.rs for the methods and their sources.

use oxi_ito_time::Date;

use crate::average::{Expected, choi, geometric, turnbull_wakeman};
use crate::contract::{Contract, check_level};
use crate::path::{self, Outlook, Path, Point, path_methods};
use crate::{Error, Market, OptionKind, OptionValue, PricingEngine, Result};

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
    strike: f64,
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
            strike: check_level("strike", strike)?,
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

    /// The strike.
    pub fn strike(&self) -> f64 {
        self.strike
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

    fn known<'a>(&'a self, market: &'a Market) -> Result<Vec<f64>> {
        let past = self.dates.iter().take_while(|&&d| d <= market.as_of());
        let name = &self.contract.underlying;
        let mut known = Vec::new();
        for &date in past {
            known.extend(market.past_price(name, date)?);
        }
        Ok(known)
    }
}

path_methods!(AsianOption, "[`AsianEngine`] it holds");

impl Path for AsianOption {
    fn contract(&self) -> &Contract {
        &self.contract
    }

    fn outlook(&self, market: &Market) -> Result<Outlook> {
        let name = &self.contract.underlying;
        let as_of = market.as_of();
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
            let logs: f64 = seen.map(|p| p.ln()).sum();
            ((count * self.strike.ln() - logs) / left).exp()
        } else {
            (count * self.strike - seen.sum::<f64>()) / left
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
            let logs = known.iter().map(|p| p.ln()).sum();
            geometric(sign, &forwards, &variances, logs, self.strike, count)
        } else {
            let left = self.strike - known.iter().sum::<f64>() / count;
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
            spot: 0.0,
            curvature,
            points,
        })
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
/// - A smile enters only through the volatilities at that strike.
/// - Total variance at that strike must not fall from one date to the next, which is an
///   [`Error::InvalidInput`].
/// - Cash dividends before expiry are not supported.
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
