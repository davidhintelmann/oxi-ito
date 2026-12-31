// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from F. Black and M. Scholes, "The pricing of
// options and corporate liabilities" (1973), and R. C. Merton, "Theory of
// rational option pricing" (1973).

use oxi_ito_math::Real;
use oxi_ito_math::ln;
use oxi_ito_time::Date;

use crate::black::{black, slopes};
use crate::contract::{
    Contract, Exposure, Formula, Terms, check_level, contract_terms, option_values,
};
use crate::engine::PricingEngine;
use crate::finite_difference::{Gridded, Part, Profile, implied_volatility};
use crate::heston::Law;
use crate::quanto::quanto_methods;
use crate::{
    DeltaConvention, Error, FiniteDifferenceEngine, Market, OptionKind, Result, black_volatility,
};

/// An option that can be exercised only on its expiry date.
///
/// On an [`Underlying::fx`](crate::Underlying::fx), it is settled on its delivery date, the
/// [spot date](crate::FxPair::spot_date) of its expiry. Its strike and value are in
/// the quote currency, and its quantity in the base currency.
///
/// It holds no market data. The [`Market`] must have an [`Underlying`](crate::Underlying) and a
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
    contract: Contract,
    kind: OptionKind,
    strike: f64,
}

impl EuropeanOption {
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
    /// measures it, or in ACT/365F if it has none.
    pub fn implied_volatility(&self, market: &Market, price: f64) -> Result<f64> {
        self.contract.refuse_quanto("implied volatility")?;
        if let Some(engine) = self.contract.grid(market)? {
            return implied_volatility(self, &self.contract, engine, market, price);
        }
        if self.contract.expiry <= market.as_of() {
            return Err(Error::OutOfRange(format!(
                "the option expired on {}, so its price implies no volatility",
                self.contract.expiry
            )));
        }
        let underlying = market.underlying(&self.contract.underlying)?;
        let settlement = underlying.settlement(self.contract.expiry)?;
        let forward = market.forward(&self.contract.underlying, settlement)?;
        let discount = market.curve(self.contract.curve_name(market, underlying)?)?;
        let discount = discount.discount(settlement)?;
        let years = market.volatility_years(&self.contract.underlying, self.contract.expiry);
        black_volatility(self.kind, price, forward, self.strike, years, discount)
    }

    /// Value and first derivatives.
    fn exposure(&self, market: &Market) -> Result<Exposure> {
        let underlying = market.underlying(&self.contract.underlying)?;
        self.contract.refuse_cash(market, underlying)?;
        let forward = market.option_forward(&self.contract.underlying, self.contract.expiry)?;
        let curve = market.curve(self.contract.curve_name(market, underlying)?)?;
        let discount = curve.discount(underlying.settlement(self.contract.expiry)?)?;
        let years = market.volatility_years(&self.contract.underlying, self.contract.expiry);
        let deviation = self.volatility(market)? * years.sqrt();
        let s = slopes(self.kind, forward, self.strike, deviation, discount);
        let quantity = self.contract.quantity;
        Ok(Exposure {
            value: quantity * s.value,
            carry: quantity * s.forward * forward,
            interest: -quantity * s.value,
            vega: quantity * s.deviation * years.sqrt(),
            skew: 0.0,
        })
    }

    /// The delta of one option bought, measured as volatility quotes measure it.
    ///
    /// It uses the volatility at the option's strike.
    pub fn quoted_delta(&self, market: &Market, convention: DeltaConvention) -> Result<f64> {
        self.contract.refuse_quanto("a quoted delta")?;
        let underlying = market.underlying(&self.contract.underlying)?;
        self.contract.refuse_cash(market, underlying)?;
        let years = market.volatility_years(&self.contract.underlying, self.contract.expiry);
        let deviation = self.volatility(market)? * years.sqrt();
        if deviation <= 0.0 {
            return Err(Error::OutOfRange(format!(
                "an option that expires on {} at no volatility has no quoted delta",
                self.contract.expiry
            )));
        }
        let underlying = market.underlying(&self.contract.underlying)?;
        let settlement = underlying.settlement(self.contract.expiry)?;
        let forward = market.forward(&self.contract.underlying, settlement)?;
        let kept = underlying.dividend_discount(market, settlement)?;
        Ok(convention.delta(self.kind, ln(self.strike / forward), deviation, kept))
    }

    fn volatility(&self, market: &Market) -> Result<f64> {
        market.volatility(
            &self.contract.underlying,
            self.contract.expiry,
            Some(self.strike),
        )
    }
}

contract_terms!(EuropeanOption);
quanto_methods!(EuropeanOption);
option_values!(
    EuropeanOption,
    grid,
    |x: &EuropeanOption, market: &Market| BlackScholesEngine.price(x, market),
    |x: &EuropeanOption, market: &Market| {
        if x.contract.model(market).is_some() {
            return x.contract.npv(x, market);
        }
        Ok(BlackScholesEngine.price(x, market)?.npv)
    },
    |x: &EuropeanOption, market: &Market, curve: &str| {
        if x.contract.expiry < market.as_of() {
            return Ok(vec![0.0; market.quote_count(curve)?]);
        }
        if x.contract.quanto.is_some() || x.contract.model(market).is_some() {
            return x.contract.quote_sensitivities(x, market, curve);
        }
        (x.contract).follow_curve(&x.exposure(market)?, x.strike, market, curve)
    },
    |x: &EuropeanOption, market: &Market| {
        if x.contract.quanto.is_some() || x.contract.model(market).is_some() {
            return x.contract.volatility_sensitivities(x, market);
        }
        (x.contract).follow_volatility(x.strike, market, || x.exposure(market))
    },
    "[`BlackScholesEngine`], or with the \
     [`FiniteDifferenceEngine`](crate::FiniteDifferenceEngine) if it was chosen or the \
     underlying pays cash dividends, except under a [Heston model](crate::Heston)"
);

impl EuropeanOption {
    fn grid(&self, market: &Market) -> Result<Option<FiniteDifferenceEngine>> {
        let grid = self.contract.grid(market)?;
        Ok(grid.filter(|_| !self.contract.is_modelled(market)))
    }
}

/// Used if the option is paid in another currency, or under a model.
impl Formula for EuropeanOption {
    fn volatility_strike(&self, _: f64) -> f64 {
        self.strike
    }

    fn value<T: Real>(&self, terms: &Terms<T>) -> Result<T> {
        let forward = terms.spot * terms.carry.exp();
        let discount = (-terms.interest).exp();
        Ok(black(
            self.kind,
            forward,
            self.strike,
            terms.deviation,
            discount,
        ))
    }

    fn has_law(&self) -> bool {
        true
    }

    fn under<T: Real>(&self, forward: T, law: &Law<T>) -> Option<T> {
        Some(law.option(self.kind.sign(), forward, self.strike))
    }
}

impl Gridded for EuropeanOption {
    fn parts(&self) -> Vec<Part> {
        vec![Part::new(Profile::vanilla(self.kind, self.strike))]
    }

    fn single_strike(&self) -> Option<f64> {
        Some(self.strike)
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
    /// With respect to the spot price. Like the other Greeks, it takes the
    /// volatility at the option's strike as given, even if a smile would move. Under a
    /// [Heston model](crate::Heston) it takes the variance as given, so that the smile
    /// moves with the price.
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
/// - The option pays on its expiry date. On a currency it pays on the delivery
///   date, and $P_r$ and $P_q$ run from the pair's spot date to that date.
/// - On the expiry date itself the option is worth its intrinsic value, and theta
///   is zero. After it, everything is zero.
///
/// # Method
///
/// Closed form, at the volatility of the option's strike and expiry. The option out of the money is computed, and its counterpart comes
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
/// `AnalyticEuropeanEngine` with a `BlackScholesMertonProcess`, or with a
/// `GarmanKohlagenProcess` for currencies, which ignores spot and delivery dates.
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
        let expiry = option.contract.expiry;
        if expiry < market.as_of() {
            return Ok(OptionValue::default());
        }
        if option.contract.quanto.is_some() || option.contract.model(market).is_some() {
            return option.contract.price(option, market);
        }
        let underlying = market.underlying(&option.contract.underlying)?;
        option.contract.refuse_cash(market, underlying)?;
        let spot = underlying.spot();
        let growth = underlying.discount_curve();
        let (start, end) = (
            underlying.spot_date(market)?,
            underlying.settlement(expiry)?,
        );
        let kept = underlying.dividend_discount(market, end)?;
        let forward = spot * kept / underlying.discount_from_spot(market, growth, end)?;
        let curve = market.curve(option.contract.curve_name(market, underlying)?)?;
        let discount = curve.discount(end)?;
        let years = market.volatility_years(&option.contract.underlying, expiry);
        let deviation = option.volatility(market)? * years.sqrt();

        let s = slopes(option.kind, forward, option.strike, deviation, discount);
        let quantity = option.contract.quantity;
        let carry = forward / spot;
        let delta = s.forward * carry;
        let gamma = s.forward_twice * carry * carry;
        let theta = if years > 0.0 {
            // Rates apply up to delivery and volatility up to expiry.
            let to_expiry = f64::from(expiry.unix_days() - market.as_of().unix_days());
            let rate = |change: f64, from: Date| {
                let days = f64::from(end.unix_days() - from.unix_days());
                if days > 0.0 {
                    change * (to_expiry / days)
                } else {
                    0.0
                }
            };
            let discount_part = rate(ln(discount), market.as_of()) * s.value;
            let growth_part = rate(ln(carry), start) * spot * delta;
            let spread_part = 0.5 * deviation * deviation * spot * spot * gamma;
            -(discount_part + growth_part + spread_part) / years
        } else {
            0.0
        };
        let to_forward = s.forward * forward;
        let growth_years = underlying.years_from_spot(market, growth, end)?;
        Ok(OptionValue {
            npv: quantity * s.value,
            delta: quantity * delta,
            gamma: quantity * gamma,
            vega: quantity * s.deviation * years.sqrt(),
            theta: quantity * theta,
            rho: quantity * (growth_years * to_forward - curve.time(end) * s.value),
            dividend_rho: -quantity * underlying.dividend_years(market, end)? * to_forward,
        })
    }
}
