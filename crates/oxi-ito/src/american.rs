// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use oxi_ito_math::{Real, brent};
use oxi_ito_time::Date;

use crate::contract::{Contract, Formula, Terms, check_level, contract_terms, option_values};
use crate::early_exercise::{Grid, Put, american_put};
use crate::finite_difference::{Gridded, Part, Profile, Rights, implied_volatility};
use crate::quanto::quanto_methods;
use crate::{
    Error, FiniteDifferenceEngine, Market, OptionKind, OptionValue, PricingEngine, Result,
};

/// An option that can be exercised on any day up to its expiry date.
///
/// On an [`Underlying::fx`](crate::Underlying::fx), exercise is settled on the
/// [spot date](crate::FxPair::spot_date) of the day of exercise.
///
/// ```
/// use oxi_ito::{AmericanOption, Date, DayCount, DiscountCurve, EuropeanOption, Market};
/// use oxi_ito::{OptionKind::Put, Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
///
/// let expiry = Date::new(2026, 12, 18)?;
/// let option = AmericanOption::new("ACME", Put, 105.0, expiry)?;
/// let value = option.price(&market)?;
/// assert!(value.npv > EuropeanOption::new("ACME", Put, 105.0, expiry)?.price(&market)?.npv);
/// // Quotes of options on shares become volatilities.
/// assert!((option.implied_volatility(&market, value.npv)? - 0.25).abs() < 1e-9);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct AmericanOption {
    contract: Contract,
    kind: OptionKind,
    strike: f64,
}

impl AmericanOption {
    /// One option bought.
    pub fn new(
        underlying: impl Into<String>,
        kind: OptionKind,
        strike: f64,
        expiry: Date,
    ) -> Result<Self> {
        Ok(Self {
            contract: Contract::new(underlying, expiry),
            kind,
            strike: check_level("strike", strike)?,
        })
    }

    /// Whether this is a call or a put.
    pub fn kind(&self) -> OptionKind {
        self.kind
    }

    /// The strike.
    pub fn strike(&self) -> f64 {
        self.strike
    }

    /// The volatility at which one option, bought, is worth `price`.
    ///
    /// Time to expiry is measured as the market's volatility for the underlying
    /// measures it, or in ACT/365F if it has none. An option worth no more than
    /// exercising it at once implies no volatility, which is an
    /// [`Error::ImpossiblePrice`].
    pub fn implied_volatility(&self, market: &Market, price: f64) -> Result<f64> {
        let option = &self.contract;
        option.refuse_quanto("implied volatility")?;
        if let Some(engine) = self.grid(market)? {
            return implied_volatility(self, option, engine, market, price);
        }
        if option.expiry <= market.as_of() {
            return Err(Error::OutOfRange(format!(
                "the option expired on {}, so its price implies no volatility",
                option.expiry
            )));
        }
        if !price.is_finite() {
            return Err(Error::invalid(format!("price must be finite, got {price}")));
        }
        let (rates, initial) = option.rates(market)?;
        let years = market.volatility_years(&option.underlying, option.expiry);
        let value = |deviation: f64| -> Result<f64> {
            let terms = Terms { deviation, ..rates };
            Ok(initial * self.solve(&terms, Grid::standard())?)
        };
        let least = value(0.0)?;
        if price <= least {
            return Err(Error::ImpossiblePrice(format!(
                "price {price} is not above {least}, the value without any volatility"
            )));
        }
        let mut high = 0.5;
        while value(high)? < price {
            high *= 2.0;
            if high > 64.0 {
                return Err(Error::ImpossiblePrice(format!(
                    "price {price} is above what this option can be worth"
                )));
            }
        }
        // The value does not move until the volatility makes waiting worthwhile.
        let gap = |deviation| Ok::<_, Error>(value(deviation)? - price);
        let deviation = brent(gap, 0.0, high, 1e-12).map_err(|e| match e {
            oxi_ito_math::SolverError::Function(e) => e,
            other => Error::NoConvergence(other.to_string()),
        })?;
        Ok(deviation / years.sqrt())
    }

    fn solve<T: Real>(&self, terms: &Terms<T>, grid: &Grid) -> Result<T> {
        let relative = terms.spot / self.strike;
        // Of the discount factor and the carry, what is left is paid by the
        // underlying, even if the option is discounted on its own curve.
        let income = terms.interest - terms.carry;
        // A call is a put on the strike, paid in the underlying.
        let (put, scale) = match self.kind {
            OptionKind::Put => (
                Put {
                    spot: relative,
                    interest: terms.interest,
                    income,
                    deviation: terms.deviation,
                },
                T::from(self.strike),
            ),
            OptionKind::Call => (
                Put {
                    spot: T::from(1.0) / relative,
                    interest: income,
                    income: terms.interest,
                    deviation: terms.deviation,
                },
                terms.spot,
            ),
        };
        let now = (terms.spot - self.strike) * self.kind.sign();
        Ok(match american_put(&put, grid)? {
            Some(value) if (value * scale).value() > now.value() => value * scale,
            _ => now,
        })
    }
}

contract_terms!(AmericanOption);
quanto_methods!(AmericanOption);
option_values!(
    AmericanOption,
    grid,
    |x: &AmericanOption, market: &Market| x.contract.price(x, market),
    |x: &AmericanOption, market: &Market| x.contract.npv(x, market),
    |x: &AmericanOption, market: &Market, curve: &str| {
        x.contract.quote_sensitivities(x, market, curve)
    },
    |x: &AmericanOption, market: &Market| x.contract.volatility_sensitivities(x, market),
    "[`AmericanEngine`], or with the [`FiniteDifferenceEngine`](crate::FiniteDifferenceEngine) \
     if it was chosen, if the underlying pays cash dividends, or if rates give two exercise \
     boundaries"
);

impl AmericanOption {
    /// The grid to use, if there is one or if only a grid will do.
    fn grid(&self, market: &Market) -> Result<Option<FiniteDifferenceEngine>> {
        let chosen = self.contract.grid(market)?;
        if chosen.is_some() || self.contract.expiry <= market.as_of() {
            return Ok(chosen);
        }
        let terms = match &self.contract.quanto {
            None => self.contract.rates(market)?.0,
            Some(_) => self.contract.terms(self, market)?,
        };
        let income = terms.interest - terms.carry;
        let (earned, given_up) = match self.kind {
            OptionKind::Put => (terms.interest, income),
            OptionKind::Call => (income, terms.interest),
        };
        let two = earned < 0.0 && given_up < earned;
        Ok(two.then(FiniteDifferenceEngine::default))
    }
}

impl Gridded for AmericanOption {
    fn parts(&self) -> Vec<Part> {
        vec![Part::new(Profile::vanilla(self.kind, self.strike))]
    }

    fn rights(&self) -> Rights {
        Rights::Always
    }

    fn single_strike(&self) -> Option<f64> {
        Some(self.strike)
    }
}

impl Formula for AmericanOption {
    fn volatility_strike(&self, _: f64) -> f64 {
        self.strike
    }

    fn value<T: Real>(&self, terms: &Terms<T>) -> Result<T> {
        self.solve(terms, Grid::standard())
    }
}

/// An option solved on the fine grid.
struct Precise<'a>(&'a AmericanOption);

impl Formula for Precise<'_> {
    fn volatility_strike(&self, _: f64) -> f64 {
        self.0.strike
    }

    fn value<T: Real>(&self, terms: &Terms<T>) -> Result<T> {
        self.0.solve(terms, Grid::precise())
    }
}

/// Values American options by the method of Andersen, Lake and Offengenden.
///
/// # Model
///
/// The price moves as in the [`BlackScholesEngine`](crate::BlackScholesEngine). The
/// option is worth its European value and the interest gained by exercising early,
/// which for a put is
///
/// $$ \int_0^T \left[ r K e^{-r t} \Phi(-d_-) - q S e^{-q t} \Phi(-d_+) \right] dt $$
///
/// where $d_\pm$ measure the distance of $S$ from the price $B(T - t)$ below
/// which exercise is best.
///
/// # Assumptions
///
/// - Dividends are paid continuously, at a yield. Cash dividends need the
///   [`FiniteDifferenceEngine`].
/// - Rates and volatility are constant, at their averages up to expiry. The
///   volatility is that of the strike.
/// - Greeks take the volatility as given. Where exercise is best now, the option
///   is worth its payoff.
/// - If both rates are negative in such a way that exercise is best only between two
///   prices, the result is an [`Error::Unsupported`]. [`AmericanOption::price`] then
///   uses the [`FiniteDifferenceEngine`]. For a put, that needs a negative interest
///   rate and a dividend yield below it, and for a call the opposite.
///
/// # Method
///
/// The boundary $B$ is an interpolation between 12 times. Newton's method solves an
/// integral equation at all of them together, from Li's QD+ approximation. All
/// integrals are Gauss-Legendre sums. Derivatives are exact derivatives of these sums.
/// An American option that is never exercised early gets its European value.
///
/// # References
///
/// Andersen, Lake and Offengenden (2016), "High-performance American option
/// pricing". Li (2010), "Analytical approximations for the critical stock prices of
/// American options".
///
/// # QuantLib counterpart
///
/// `QdFpAmericanEngine`, with a grid that takes the square-root behaviour at both ends
/// of each integral into account.
///
/// # Tolerance
///
/// Within 1e-6 of the strike up to ten years, and within 1e-5 up to thirty. Typical
/// errors are below 1e-8. With [`precise`](AmericanEngine::precise), the limits are
/// 1e-8 and 1e-7. These were measured for rates up to 12% and volatilities from 5% to
/// 65%; values above 100% are less accurate.
///
/// # Example
///
/// See [`AmericanOption`].
#[derive(Debug, Clone, Copy, Default)]
pub struct AmericanEngine {
    precise: bool,
}

impl AmericanEngine {
    /// Uses a finer grid, for reference values.
    pub fn precise() -> Self {
        Self { precise: true }
    }
}

impl PricingEngine<AmericanOption> for AmericanEngine {
    type Output = OptionValue;

    fn price(&self, option: &AmericanOption, market: &Market) -> Result<OptionValue> {
        if self.precise {
            option.contract.price(&Precise(option), market)
        } else {
            option.contract.price(option, market)
        }
    }
}
