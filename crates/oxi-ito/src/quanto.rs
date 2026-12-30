// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from E. Reiner, "Quanto mechanics" (1992), and E. G. Haug,
// "The complete guide to option pricing formulas" (2007), section 5.16.

//! Options paid in another currency than that of their underlying, at a fixed rate.

use oxi_ito_time::Date;

use crate::contract::{Contract, Formula, check_level};
use crate::follow::follow_curve;
use crate::underlying::Dividends;
use crate::{Currency, Error, Market, Result, Underlying};

/// The other currency and how amounts are converted to it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Quanto {
    pub(crate) currency: Currency,
    /// Name of the exchange rate between the two currencies.
    pub(crate) fx: String,
    /// Units of the currency paid for one unit of the underlying's.
    pub(crate) rate: f64,
}

/// What the exchange rate does to the growth of the underlying.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pull {
    /// Correlation with the price of the underlying's currency in that of the payout.
    correlation: f64,
    /// Whether the market quotes that price the other way round.
    sign: f64,
    fx_volatility: f64,
    fx_root: f64,
}

impl Pull {
    /// How much the logarithm of the forward falls for each unit of deviation of the price.
    pub(crate) fn size(&self) -> f64 {
        self.correlation * self.fx_volatility * self.fx_root
    }
}

impl Quanto {
    pub(crate) fn new(currency: Currency, fx: String, rate: f64) -> Result<Self> {
        Ok(Self {
            currency,
            fx,
            rate: check_level("the fixed exchange rate", rate)?,
        })
    }

    /// The exchange rate, and whether its base is the currency paid.
    fn side<'a>(&self, market: &'a Market) -> Result<(&'a Underlying, bool)> {
        let fx = market.underlying(&self.fx)?;
        let Some(pair) = fx.pair() else {
            return Err(Error::invalid(format!(
                "{:?} is not a currency pair, so it cannot convert to {}",
                self.fx, self.currency
            )));
        };
        if pair.base() == self.currency {
            Ok((fx, true))
        } else if pair.quote() == self.currency {
            Ok((fx, false))
        } else {
            Err(Error::invalid(format!(
                "{:?} does not convert to {}",
                self.fx, self.currency
            )))
        }
    }

    /// Curve of the currency paid.
    pub(crate) fn curve_name<'a>(&self, market: &'a Market) -> Result<&'a str> {
        let (fx, is_base) = self.side(market)?;
        Ok(match fx.dividends() {
            Dividends::Curve(name) if is_base => name,
            _ => fx.discount_curve(),
        })
    }

    pub(crate) fn pull(&self, market: &Market, name: &str, expiry: Date) -> Result<Pull> {
        let (fx, is_base) = self.side(market)?;
        if let (Some(own), Some(pair)) = (market.underlying(name)?.pair(), fx.pair()) {
            let priced = if is_base { pair.quote() } else { pair.base() };
            if own.quote() != priced {
                return Err(Error::invalid(format!(
                    "{name:?} is priced in {}, but {:?} converts {priced} to {}",
                    own.quote(),
                    self.fx,
                    self.currency
                )));
            }
        }
        let sign = if is_base { -1.0 } else { 1.0 };
        let correlation = sign * market.correlation(name, &self.fx)?;
        let years = market.volatility_years(&self.fx, expiry);
        let fx_volatility = if years > 0.0 {
            market.volatility(&self.fx, expiry, None)?
        } else {
            0.0
        };
        Ok(Pull {
            correlation,
            sign,
            fx_volatility,
            fx_root: years.max(0.0).sqrt(),
        })
    }
}

/// How the value of an option that is
/// [paid in another currency](crate::EuropeanOption::paid_in) depends on the exchange
/// rate, for the whole quantity.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct QuantoRisk {
    /// With respect to the volatility of the exchange rate, at its forward. Multiply by
    /// 0.01 for one percentage point.
    pub fx_vega: f64,
    /// With respect to the correlation of the underlying with the exchange rate, as the
    /// market has it.
    pub correlation: f64,
}

impl QuantoRisk {
    /// From the derivative with respect to [`Pull::size`].
    pub(crate) fn new(pull: &Pull, slope: f64) -> Self {
        Self {
            fx_vega: slope * pull.correlation * pull.fx_root,
            correlation: slope * pull.sign * pull.fx_volatility * pull.fx_root,
        }
    }
}

impl Contract {
    /// Units of the currency paid, for the whole quantity.
    pub(crate) fn units(&self) -> f64 {
        match &self.quanto {
            None => self.quantity,
            Some(quanto) => self.quantity * quanto.rate,
        }
    }

    pub(crate) fn pull(&self, market: &Market) -> Result<Option<Pull>> {
        let one = |q: &Quanto| q.pull(market, &self.underlying, self.expiry);
        self.quanto.as_ref().map(one).transpose()
    }

    /// An error if the option is paid in another currency.
    pub(crate) fn refuse_quanto(&self, what: &str) -> Result<()> {
        match &self.quanto {
            None => Ok(()),
            Some(q) => Err(Error::Unsupported(format!(
                "{what} is not defined for options paid in {} at a fixed rate",
                q.currency
            ))),
        }
    }

    /// Adds what the quotes of a curve do to the volatility of the exchange rate.
    pub(crate) fn follow_fx(
        &self,
        slopes: &mut [f64],
        market: &Market,
        curve: &str,
        risk: impl FnOnce() -> Result<QuantoRisk>,
    ) -> Result<()> {
        let Some(quanto) = &self.quanto else {
            return Ok(());
        };
        if !market.volatility_surface(&quanto.fx)?.has_smile() || self.expiry <= market.as_of() {
            return Ok(());
        }
        let vega = risk()?.fx_vega;
        let more = follow_curve(market, &quanto.fx, self.expiry, None, (0.0, vega), curve)?;
        slopes.iter_mut().zip(more).for_each(|(x, y)| *x += y);
        Ok(())
    }

    pub(crate) fn quanto_risk(
        &self,
        formula: &impl Formula,
        market: &Market,
    ) -> Result<QuantoRisk> {
        let Some(pull) = self.pull(market)?.filter(|_| self.expiry > market.as_of()) else {
            return Ok(QuantoRisk::default());
        };
        Ok(QuantoRisk::new(&pull, self.pull_slope(formula, market)?))
    }
}

/// The methods of an option that can be paid in another currency. `$risk` gives its
/// [`QuantoRisk`] in closed form.
macro_rules! quanto_methods {
    ($name:ident) => {
        crate::quanto::quanto_methods!($name, |x: &$name, market: &Market| {
            x.contract.quanto_risk(x, market)
        });
    };
    ($name:ident, $risk:expr) => {
        impl $name {
            /// Pays in another currency, at a rate fixed today: a quanto option.
            ///
            /// `rate` is the number of units of `currency` paid for each unit of the
            /// currency in which the underlying is priced. All amounts of the option are
            /// converted at this rate, and its value is in `currency`. It is discounted on
            /// the curve of `currency` that belongs to the exchange rate, unless
            /// [`with_discount_curve`](Self::with_discount_curve) names another.
            ///
            /// `fx` is the name under which the market has the exchange rate between the
            /// two currencies, as an [`Underlying::fx`](crate::Underlying::fx) in the
            /// market's quoting order, with a volatility and a
            /// [correlation](crate::Market::with_correlation) with the underlying.
            ///
            /// The price of the underlying then grows more slowly by the correlation of the
            /// underlying with the price of its currency in the one paid, times both
            /// volatilities. That of the exchange rate is taken at its forward.
            ///
            /// ```
            /// use oxi_ito::{Currency, Date, DayCount, DiscountCurve, EuropeanOption, Market};
            /// use oxi_ito::{OptionKind::Call, Underlying, Volatility};
            ///
            /// let today = Date::new(2026, 3, 16)?;
            /// let flat = |rate| DiscountCurve::flat(today, rate, DayCount::Actual365Fixed);
            /// let market = Market::new(today)
            ///     .with_curve("EUR", flat(0.021)?)
            ///     .with_curve("USD", flat(0.036)?)
            ///     .with_underlying("EURUSD", Underlying::fx("EURUSD".parse()?, 1.17, "EUR", "USD")?)
            ///     .with_volatility("EURUSD", Volatility::flat(0.075)?)?
            ///     .with_underlying("SPX", Underlying::new(6700.0, "USD")?)
            ///     .with_volatility("SPX", Volatility::flat(0.17)?)?
            ///     .with_correlation("SPX", "EURUSD", 0.2)?;
            ///
            /// // Pays one euro for each point of the index above the strike.
            /// let call = EuropeanOption::new("SPX", Call, 6800.0, Date::new(2026, 12, 18)?)?
            ///     .paid_in(Currency::Eur, "EURUSD", 1.0)?;
            /// let euros = call.price(&market)?.npv;
            /// assert!((euros - 448.474).abs() < 0.001);
            /// # Ok::<(), Box<dyn std::error::Error>>(())
            /// ```
            pub fn paid_in(
                mut self,
                currency: crate::Currency,
                fx: impl Into<String>,
                rate: f64,
            ) -> Result<Self> {
                let quanto = crate::quanto::Quanto::new(currency, fx.into(), rate)?;
                self.contract.quanto = Some(quanto);
                Ok(self)
            }

            /// The currency in which it is paid, the name of the exchange rate and the
            /// fixed rate, if they were given.
            pub fn payout(&self) -> Option<(crate::Currency, &str, f64)> {
                let quanto = self.contract.quanto.as_ref()?;
                Some((quanto.currency, &quanto.fx, quanto.rate))
            }

            /// How the value depends on the exchange rate, if the option is
            /// [paid in another currency](Self::paid_in). All zero otherwise.
            pub fn quanto_risk(&self, market: &Market) -> Result<crate::QuantoRisk> {
                match self.grid(market)? {
                    Some(engine) if self.contract.quanto.is_some() => {
                        crate::finite_difference::quanto_risk(self, &self.contract, engine, market)
                    }
                    _ => $risk(self, market),
                }
            }
        }
    };
}

pub(crate) use quanto_methods;
