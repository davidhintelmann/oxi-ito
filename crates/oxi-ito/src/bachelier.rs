// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from L. Bachelier, "Théorie de la spéculation"
// (1900). The solver for volatility uses Newton's method on the logarithm of the
// price, and was derived for this library.

use std::f64::consts::{LN_2, PI};

use oxi_ito_math::{Real, exp, ln, normal_cdf, normal_density};

use crate::black::{Slopes, check};
use crate::error::finite;
use crate::{Error, OptionKind, Result};

/// Bachelier's formula, for a deviation of zero or more.
///
/// The option that is out of the money is valued, and the other follows from
/// put-call parity, so no price falls below its intrinsic value.
#[inline]
pub(crate) fn bachelier<T: Real>(
    kind: OptionKind,
    forward: T,
    strike: f64,
    deviation: T,
    discount: T,
) -> T {
    let gain = (forward - strike) * kind.sign();
    let in_the_money = gain.value() > 0.0;
    let intrinsic = if in_the_money { gain } else { T::from(0.0) };
    if deviation.value() == 0.0 {
        return intrinsic * discount;
    }
    let out = if in_the_money { -gain } else { gain };
    let d = out / deviation;
    let density = (d * d * -0.5).exp() / (2.0 * PI).sqrt();
    let extra = out * d.normal_cdf() + deviation * density;
    if extra.value() > 0.0 {
        (intrinsic + extra) * discount
    } else {
        intrinsic * discount
    }
}

/// Derivatives of Bachelier's formula for one option.
pub(crate) fn slopes(
    kind: OptionKind,
    forward: f64,
    strike: f64,
    deviation: f64,
    discount: f64,
) -> Slopes {
    let away = forward - strike;
    let d = if deviation > 0.0 {
        away / deviation
    } else if away == 0.0 {
        0.0
    } else {
        away * f64::INFINITY
    };
    let density = discount * normal_density(d);
    Slopes {
        value: bachelier(kind, forward, strike, deviation, discount),
        forward: kind.sign() * discount * normal_cdf(kind.sign() * d),
        forward_twice: if deviation > 0.0 {
            density / deviation
        } else {
            0.0
        },
        deviation: density,
    }
}

/// Price of a European option on a forward, by Bachelier's formula.
///
/// The forward moves by normally distributed amounts, so it and the strike can be
/// negative. `volatility` is in units of the forward per square root of a year: 0.008 is
/// 80 basis points for a rate. `years` is the time to expiry and `discount` the discount
/// factor to payment:
///
/// $$ V = D \left[ \pm (F - K)\\,\Phi(\pm d) + \sigma \sqrt{T}\\,\varphi(d) \right], \quad
///    d = \frac{F - K}{\sigma \sqrt{T}} $$
///
/// ```
/// use oxi_ito::{OptionKind, bachelier_price, bachelier_volatility};
///
/// let price = bachelier_price(OptionKind::Call, -0.002, 0.001, 0.008, 2.0, 0.99)?;
/// let volatility = bachelier_volatility(OptionKind::Call, price, -0.002, 0.001, 2.0, 0.99)?;
/// assert!((volatility - 0.008).abs() < 1e-15);
/// # Ok::<(), oxi_ito::Error>(())
/// ```
pub fn bachelier_price(
    kind: OptionKind,
    forward: f64,
    strike: f64,
    volatility: f64,
    years: f64,
    discount: f64,
) -> Result<f64> {
    finite("forward", forward)?;
    finite("strike", strike)?;
    check("volatility", volatility, true)?;
    check("time to expiry", years, true)?;
    check("discount factor", discount, false)?;
    let deviation = volatility * years.sqrt();
    Ok(bachelier(kind, forward, strike, deviation, discount))
}

/// The volatility at which [`bachelier_price`] gives a price.
///
/// A price below the intrinsic value is an [`Error::ImpossiblePrice`], and one equal to it
/// gives zero. Deep in the money, a price holds few digits of time value, so its volatility
/// is no more accurate than those digits.
pub fn bachelier_volatility(
    kind: OptionKind,
    price: f64,
    forward: f64,
    strike: f64,
    years: f64,
    discount: f64,
) -> Result<f64> {
    finite("forward", forward)?;
    finite("strike", strike)?;
    check("price", price, true)?;
    check("time to expiry", years, false)?;
    check("discount factor", discount, false)?;
    let paid = price / discount;
    let intrinsic = (kind.sign() * (forward - strike)).max(0.0);
    let extra = paid - intrinsic;
    if extra < -4.0 * f64::EPSILON * (paid + intrinsic) {
        return Err(Error::ImpossiblePrice(format!(
            "price {price} is below the intrinsic value {}",
            intrinsic * discount
        )));
    }
    if extra <= 0.0 {
        return Ok(0.0);
    }
    let away = (forward - strike).abs();
    let deviation = if away == 0.0 {
        extra * (2.0 * PI).sqrt()
    } else {
        let found = distance(ln(extra / away));
        away / found.ok_or_else(|| {
            Error::NoConvergence(format!("no volatility found for a price of {price}"))
        })?
    };
    Ok(deviation / years.sqrt())
}

/// Solves `ln(n(u) / u - N(-u)) = target` for `u`, the distance from the forward to the strike in
/// deviations.
///
/// By the logarithm of `u` the left side is concave and falls, so Newton's method never passes the
/// solution when it starts above it.
fn distance(target: f64) -> Option<f64> {
    // Above the solution, because `N(-u)` is not negative.
    let mut u = exp(-target - 0.5 * (LN_2 + ln(PI)));
    if target < -0.5 {
        // Above it too, because the left side is below `-u^2 / 2` if `u` is above 1.
        u = u.min((-2.0 * target).sqrt());
    }
    for _ in 0..100 {
        let density = normal_density(u);
        let height = density - u * normal_cdf(-u);
        if height <= 0.0 || height.is_nan() {
            return None;
        }
        let step = (ln(height / u) - target) * height / density;
        u *= exp(step);
        if step.abs() <= 1e-9 {
            return Some(u);
        }
    }
    None
}
