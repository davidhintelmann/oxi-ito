// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from F. Black and M. Scholes, "The pricing of
// options and corporate liabilities" (1973), and R. C. Merton, "Theory of
// rational option pricing" (1973).

use oxi_ito_time::Date;

use crate::black::{black, slopes};
use crate::curve::View;
use crate::engine::{PricingEngine, gradient};
use crate::error::finite;
use crate::underlying::Dividends;
use crate::{Error, Market, OptionKind, Result, Underlying, black_volatility};

/// An option that can be exercised only on its expiry date.
///
/// It holds no market data. The [`Market`] must have an [`Underlying`] and a
/// [`Volatility`](crate::Volatility) under the name given here.
///
/// ```
/// use oxi_ito::{Date, DayCount, DiscountCurve, EuropeanOption, Market, OptionKind::Call};
/// use oxi_ito::{Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?.with_dividend_yield(0.01)?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
///
/// let option = EuropeanOption::new("ACME", Call, 105.0, Date::new(2026, 12, 18)?)?;
/// let value = option.price(&market)?;
/// assert!(value.npv > 0.0 && value.delta < 1.0);
/// let volatility = option.implied_volatility(&market, value.npv)?;
/// assert!((volatility - 0.25).abs() < 1e-12);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct EuropeanOption {
    underlying: String,
    kind: OptionKind,
    strike: f64,
    expiry: Date,
    quantity: f64,
    discount_curve: Option<String>,
}

impl EuropeanOption {
    /// One option bought.
    pub fn new(
        underlying: impl Into<String>,
        kind: OptionKind,
        strike: f64,
        expiry: Date,
    ) -> Result<Self> {
        if !(strike > 0.0 && strike.is_finite()) {
            return Err(Error::invalid(format!(
                "strike must be above zero, got {strike}"
            )));
        }
        Ok(Self {
            underlying: underlying.into(),
            kind,
            strike,
            expiry,
            quantity: 1.0,
            discount_curve: None,
        })
    }

    /// Sets the number of units of the underlying, negative for options sold.
    pub fn with_quantity(mut self, quantity: f64) -> Result<Self> {
        self.quantity = finite("quantity", quantity)?;
        Ok(self)
    }

    /// Discounts on a named curve, such as that of the collateral, instead of the
    /// curve on which the underlying grows.
    pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
        self.discount_curve = Some(name.into());
        self
    }

    /// Name of the underlying.
    pub fn underlying(&self) -> &str {
        &self.underlying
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
        self.expiry
    }

    /// Number of units of the underlying.
    pub fn quantity(&self) -> f64 {
        self.quantity
    }

    /// Name of the curve used for discounting, if not the underlying's own.
    pub fn discount_curve(&self) -> Option<&str> {
        self.discount_curve.as_deref()
    }

    /// Values the option with the [`BlackScholesEngine`].
    pub fn price(&self, market: &Market) -> Result<OptionValue> {
        BlackScholesEngine.price(self, market)
    }

    /// The volatility at which one option, bought, is worth `price`.
    ///
    /// Time to expiry is measured as the market's volatility for the underlying
    /// measures it, or in ACT/365F if it has none.
    pub fn implied_volatility(&self, market: &Market, price: f64) -> Result<f64> {
        if self.expiry <= market.as_of() {
            return Err(Error::OutOfRange(format!(
                "the option expired on {}, so its price implies no volatility",
                self.expiry
            )));
        }
        let forward = market.forward(&self.underlying, self.expiry)?;
        let discount = self.curve_name(market.underlying(&self.underlying)?);
        let discount = market.curve(discount)?.discount(self.expiry)?;
        let years = market.volatility_years(&self.underlying, self.expiry);
        black_volatility(self.kind, price, forward, self.strike, years, discount)
    }

    /// Exact derivatives of the NPV with respect to each quote of a curve.
    ///
    /// Entries are per unit of quote, in quote order. The curve must have been
    /// built from quotes. It is followed wherever the option uses it: for the
    /// growth of the underlying, its dividends, or discounting.
    pub fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
        if self.expiry < market.as_of() {
            return Ok(vec![0.0; market.quote_count(curve)?]);
        }
        let underlying = market.underlying(&self.underlying)?;
        let deviation = self.deviation(market)?.0;
        let growth = underlying.discount_curve();
        let dividends = match underlying.dividends() {
            Dividends::Yield(_) => growth,
            Dividends::Curve(name) => name,
        };
        let names = [growth, dividends, self.curve_name(underlying)];
        let mut times = [0.0; 3];
        for (time, name) in times.iter_mut().zip(names) {
            *time = market.curve(name)?.time(self.expiry);
        }
        gradient(market, curve, names, |views| {
            let at = |i: usize| -> Result<_> { View::discount(&views[i], times[i]) };
            let kept = match underlying.dividends() {
                Dividends::Yield(_) => underlying.dividend_discount(market, self.expiry)?.into(),
                Dividends::Curve(_) => at(1)?,
            };
            let forward = kept / at(0)? * underlying.spot();
            let value = black(self.kind, forward, self.strike, deviation.into(), at(2)?);
            Ok(value * self.quantity)
        })
    }

    fn curve_name<'a>(&'a self, underlying: &'a Underlying) -> &'a str {
        self.discount_curve
            .as_deref()
            .unwrap_or(underlying.discount_curve())
    }

    /// Standard deviation of the logarithm of the price at expiry, and the
    /// years until then.
    fn deviation(&self, market: &Market) -> Result<(f64, f64)> {
        let volatility = market.volatility(&self.underlying, self.expiry)?;
        let years = market.volatility_years(&self.underlying, self.expiry);
        Ok((volatility * years.sqrt(), years))
    }
}

/// The value of an option and its Greeks, for the whole quantity.
///
/// Greeks are derivatives per unit: multiply [`vega`](Self::vega) and
/// [`rho`](Self::rho) by 0.01 for one percentage point, and
/// [`theta`](Self::theta) by 1/365 for one day.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub struct OptionValue {
    /// Net present value.
    pub npv: f64,
    /// With respect to the spot price.
    pub delta: f64,
    /// Of delta, with respect to the spot price.
    pub gamma: f64,
    /// With respect to volatility.
    pub vega: f64,
    /// With respect to the passing of time, per year, if nothing else changes.
    pub theta: f64,
    /// With respect to interest rates: one shift in the curve on which the
    /// underlying grows and in the discount curve.
    pub rho: f64,
    /// With respect to the dividend yield, or to a shift in the dividend curve.
    pub dividend_rho: f64,
}

/// Values European options in closed form.
///
/// # Model
///
/// The price of the underlying is lognormal at expiry, around the forward
///
/// $$ F = S \frac{P_q(T)}{P_r(T)} $$
///
/// where $S$ is the spot price, $P_r$ the discount factors of the curve on which the
/// underlying grows and $P_q$ those of its dividends. The option is worth
/// [Black's formula](crate::black_price) on $F$, discounted on the option's
/// curve.
///
/// # Assumptions
///
/// - Dividends are paid continuously, at a yield.
/// - The option pays on its expiry date.
/// - On the expiry date itself the option is worth its intrinsic value, and theta
///   is zero. After it, everything is zero.
///
/// # Method
///
/// Closed form. The option out of the money is computed, and its counterpart comes
/// from put-call parity. Theta follows from the Black-Scholes equation, with the
/// average rates and volatility up to expiry.
///
/// # References
///
/// Black and Scholes (1973), "The pricing of options and corporate liabilities".
/// Merton (1973), "Theory of rational option pricing". Black (1976), "The pricing
/// of commodity contracts".
///
/// # QuantLib counterpart
///
/// `AnalyticEuropeanEngine` with a `BlackScholesMertonProcess`.
///
/// # Tolerance
///
/// Matches QuantLib 1.44.1 within 1e-12 of the spot price, and Greeks within
/// 1e-12 of their natural size.
///
/// # Example
///
/// See [`EuropeanOption`].
#[derive(Debug, Clone, Copy, Default)]
pub struct BlackScholesEngine;

impl PricingEngine<EuropeanOption> for BlackScholesEngine {
    type Output = OptionValue;

    fn price(&self, option: &EuropeanOption, market: &Market) -> Result<OptionValue> {
        let expiry = option.expiry;
        if expiry < market.as_of() {
            return Ok(OptionValue::default());
        }
        let underlying = market.underlying(&option.underlying)?;
        let spot = underlying.spot();
        let growth = market.curve(underlying.discount_curve())?;
        let kept = underlying.dividend_discount(market, expiry)?;
        let forward = spot * kept / growth.discount(expiry)?;
        let curve = market.curve(option.curve_name(underlying))?;
        let discount = curve.discount(expiry)?;
        let (deviation, years) = option.deviation(market)?;

        let s = slopes(option.kind, forward, option.strike, deviation, discount);
        let quantity = option.quantity;
        let carry = forward / spot;
        let delta = s.forward * carry;
        let gamma = s.forward_twice * carry * carry;
        let theta = if years > 0.0 {
            let growth_part = carry.ln() * spot * delta;
            let spread_part = 0.5 * deviation * deviation * spot * spot * gamma;
            -(discount.ln() * s.value + growth_part + spread_part) / years
        } else {
            0.0
        };
        let to_forward = s.forward * forward;
        Ok(OptionValue {
            npv: quantity * s.value,
            delta: quantity * delta,
            gamma: quantity * gamma,
            vega: quantity * s.deviation * years.sqrt(),
            theta: quantity * theta,
            rho: quantity * (growth.time(expiry) * to_forward - curve.time(expiry) * s.value),
            dividend_rho: -quantity * underlying.dividend_years(market, expiry)? * to_forward,
        })
    }
}
