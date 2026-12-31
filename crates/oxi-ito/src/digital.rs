// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from M. Rubinstein and E. Reiner, "Unscrambling the
// binary code" (1991). The term for the slope of the smile is the derivative of
// Black's formula with respect to the strike.

use std::fmt;

use oxi_ito_math::Real;
use oxi_ito_time::Date;

use crate::contract::{Contract, Formula, Terms, check_level, option_methods};
use crate::error::finite;
use crate::finite_difference::{Gridded, Part, Profile};
use crate::heston::Law;
use crate::{Market, OptionKind, OptionValue, PricingEngine, Result};

/// What a digital or a touch option pays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Payout {
    /// An amount of money, in the currency of the underlying's price.
    Cash(f64),
    /// One unit of the underlying.
    Asset,
}

impl Payout {
    pub(crate) fn check(self) -> Result<Self> {
        if let Self::Cash(amount) = self {
            finite("payout", amount)?;
        }
        Ok(self)
    }
}

impl Payout {
    /// The amount by price, as a constant and a slope.
    pub(crate) fn line(self) -> (f64, f64) {
        match self {
            Self::Cash(amount) => (amount, 0.0),
            Self::Asset => (0.0, 1.0),
        }
    }
}

impl fmt::Display for Payout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cash(amount) => write!(f, "{amount}"),
            Self::Asset => f.write_str("asset"),
        }
    }
}

/// An option that pays a set amount, or the underlying, if its price is beyond the
/// strike at expiry.
///
/// A call pays above the strike and a put below. Also known as a binary option. For
/// one that pays when a level is touched, see [`TouchOption`](crate::TouchOption).
///
/// ```
/// use oxi_ito::{Date, DayCount, DigitalOption, DiscountCurve, Market, OptionKind, Payout};
/// use oxi_ito::{Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
///
/// let expiry = Date::new(2026, 12, 18)?;
/// let pays = |kind| DigitalOption::new("ACME", kind, 105.0, expiry, Payout::Cash(100.0));
/// let above = pays(OptionKind::Call)?.price(&market)?.npv;
/// let below = pays(OptionKind::Put)?.price(&market)?.npv;
/// // One of the two pays.
/// let certain = 100.0 * market.curve("USD")?.discount(expiry)?;
/// assert!((above + below - certain).abs() < 1e-12);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct DigitalOption {
    contract: Contract,
    kind: OptionKind,
    strike: f64,
    payout: Payout,
}

impl DigitalOption {
    /// One option bought.
    pub fn new(
        underlying: impl Into<String>,
        kind: OptionKind,
        strike: f64,
        expiry: Date,
        payout: Payout,
    ) -> Result<Self> {
        Ok(Self {
            contract: Contract::new(underlying, expiry),
            kind,
            strike: check_level("strike", strike)?,
            payout: payout.check()?,
        })
    }

    /// Whether it pays above the strike or below it.
    pub fn kind(&self) -> OptionKind {
        self.kind
    }

    /// The strike.
    pub fn strike(&self) -> f64 {
        self.strike
    }

    /// What it pays.
    pub fn payout(&self) -> Payout {
        self.payout
    }
}

option_methods!(DigitalOption);

impl Gridded for DigitalOption {
    fn parts(&self) -> Vec<Part> {
        let (paid, nothing) = (self.payout.line(), (0.0, 0.0));
        vec![Part::new(match self.kind {
            OptionKind::Call => Profile::split(self.strike, nothing, paid),
            OptionKind::Put => Profile::split(self.strike, paid, nothing),
        })]
    }

    fn single_strike(&self) -> Option<f64> {
        // Its value depends on the slope of a smile, which one volatility leaves out.
        None
    }
}

impl Formula for DigitalOption {
    fn volatility_strike(&self, _: f64) -> f64 {
        self.strike
    }

    fn needs_skew(&self) -> bool {
        true
    }

    fn value<T: Real>(&self, terms: &Terms<T>) -> Result<T> {
        let sign = self.kind.sign();
        let discount = (-terms.interest).exp();
        let forward = terms.spot * terms.carry.exp();
        let s = terms.deviation;
        let unit = if s.value() == 0.0 {
            if sign * (forward.value() - self.strike) <= 0.0 {
                return Ok(0.0.into());
            }
            match self.payout {
                Payout::Cash(amount) => amount.into(),
                Payout::Asset => forward,
            }
        } else {
            let d1 = (forward / self.strike).ln() / s + s * 0.5;
            let d2 = d1 - s;
            // Black's formula, differentiated through the volatility of the smile.
            let density = (d2 * d2 * -0.5).exp() * (0.5 * std::f64::consts::FRAC_1_PI).sqrt();
            let slope = density * terms.skew * (self.strike * sign);
            match self.payout {
                Payout::Cash(amount) => ((d2 * sign).normal_cdf() - slope) * amount,
                Payout::Asset => forward * (d1 * sign).normal_cdf() - slope * self.strike,
            }
        };
        Ok(unit * discount)
    }

    fn has_law(&self) -> bool {
        true
    }

    fn under<T: Real>(&self, forward: T, law: &Law<T>) -> Option<T> {
        let sign = self.kind.sign();
        let chance = law.chance(sign, forward, self.strike);
        Some(match self.payout {
            Payout::Cash(amount) => chance * amount,
            Payout::Asset => chance * self.strike + law.option(sign, forward, self.strike) * sign,
        })
    }
}

/// Values digital options in closed form.
///
/// # Model
///
/// The price is lognormal at expiry, with the volatility $\sigma(K)$ of the strike.
/// A cash payout of one is worth
///
/// $$ V = -\frac{d}{dK} C(K, \sigma(K)) = D \left[ \Phi(d_2)
///    - K \sqrt{T}\\, \varphi(d_2)\\, \sigma'(K) \right] $$
///
/// for a call, where $C$ is [Black's formula](crate::black_price). A put pays when
/// the call does not. An option that pays the underlying is an ordinary option and
/// $K$ in cash.
///
/// # Assumptions
///
/// - The slope $\sigma'(K)$ is taken between strikes 0.01% to either side. On a
///   quoted strike where straight lines meet, that is the average of both slopes.
/// - Greeks take the volatility and its slope at the strike as given.
/// - Under a [Heston model](crate::Heston), the probability of a payment is that of the
///   model, and Greeks take the variance as given.
/// - On the expiry date itself the option pays if the spot price is beyond the
///   strike.
///
/// # Method
///
/// Closed form.
///
/// # References
///
/// Rubinstein and Reiner (1991), "Unscrambling the binary code".
///
/// # QuantLib counterpart
///
/// `AnalyticEuropeanEngine` with a `CashOrNothingPayoff` or an
/// `AssetOrNothingPayoff`, which ignores the slope of the smile.
///
/// # Tolerance
///
/// Without a smile, matches QuantLib 1.44.1 within 1e-12 of the payout.
///
/// # Example
///
/// See [`DigitalOption`].
#[derive(Debug, Clone, Copy, Default)]
pub struct DigitalEngine;

impl PricingEngine<DigitalOption> for DigitalEngine {
    type Output = OptionValue;

    fn price(&self, option: &DigitalOption, market: &Market) -> Result<OptionValue> {
        option.contract.price(option, market)
    }
}
