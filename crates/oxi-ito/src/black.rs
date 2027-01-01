// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from F. Black, "The pricing of commodity
// contracts" (1976). The solver for volatility uses Newton's method on the
// logarithm of the price, starting at the inflection point as described in
// P. Jäckel, "By implication" (2006). Neither QuantLib's nor Jäckel's code was
// used as a source.

use oxi_ito_math::{exp, ln};
use std::f64::consts::PI;
use std::fmt;
use std::str::FromStr;

use oxi_ito_math::{Real, normal_cdf, normal_density};

use crate::{Error, Result};

/// The right an option gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OptionKind {
    /// To buy at the strike.
    Call,
    /// To sell at the strike.
    Put,
}

impl OptionKind {
    /// 1 for a call and -1 for a put.
    pub(crate) fn sign(self) -> f64 {
        match self {
            Self::Call => 1.0,
            Self::Put => -1.0,
        }
    }
}

impl fmt::Display for OptionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Call => "call",
            Self::Put => "put",
        })
    }
}

impl FromStr for OptionKind {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        match text.to_ascii_lowercase().as_str() {
            "call" => Ok(Self::Call),
            "put" => Ok(Self::Put),
            _ => Err(Error::invalid(format!(
                "an option is a \"call\" or a \"put\", not {text:?}"
            ))),
        }
    }
}

/// Black's formula, for a forward above zero and a strike and deviation of zero
/// or more.
///
/// The option that is out of the money is valued, and the other follows from
/// put-call parity, so no price falls below its intrinsic value.
#[inline]
pub(crate) fn black<T: Real>(
    kind: OptionKind,
    forward: T,
    strike: f64,
    deviation: T,
    discount: T,
) -> T {
    let in_the_money = kind.sign() * (forward.value() - strike) > 0.0;
    let intrinsic = if in_the_money {
        (forward - strike) * kind.sign()
    } else {
        T::from(0.0)
    };
    if deviation.value() == 0.0 || strike == 0.0 {
        return intrinsic * discount;
    }
    // Sign of the option that is out of the money. At the money it is the option itself,
    // whose value equals that of its counterpart while its slopes do not.
    let sign = if in_the_money {
        -kind.sign()
    } else {
        kind.sign()
    };
    let d1 = (forward / strike).ln() / deviation + deviation * 0.5;
    let d2 = d1 - deviation;
    let extra = (forward * (d1 * sign).normal_cdf() - (d2 * sign).normal_cdf() * strike) * sign;
    if extra.value() > 0.0 {
        (intrinsic + extra) * discount
    } else {
        intrinsic * discount
    }
}

pub(crate) fn check(name: &str, x: f64, zero_allowed: bool) -> Result<()> {
    if x.is_finite() && (x > 0.0 || zero_allowed && x == 0.0) {
        return Ok(());
    }
    let limit = if zero_allowed {
        "zero or more"
    } else {
        "above zero"
    };
    Err(Error::invalid(format!("{name} must be {limit}, got {x}")))
}

/// Price of a European option on a forward, by Black's formula.
///
/// `volatility` is per square root of a year, `years` the time to expiry and
/// `discount` the discount factor to payment:
///
/// $$ V = \pm D \left[ F\\,\Phi(\pm d_1) - K\\,\Phi(\pm d_2) \right], \quad
///    d_{1,2} = \frac{\ln(F / K)}{\sigma \sqrt{T}} \pm \frac{\sigma \sqrt{T}}{2} $$
///
/// ```
/// use oxi_ito::{OptionKind, black_price, black_volatility};
///
/// let price = black_price(OptionKind::Call, 102.0, 100.0, 0.2, 0.5, 0.98)?;
/// let volatility = black_volatility(OptionKind::Call, price, 102.0, 100.0, 0.5, 0.98)?;
/// assert!((volatility - 0.2).abs() < 1e-14);
/// # Ok::<(), oxi_ito::Error>(())
/// ```
pub fn black_price(
    kind: OptionKind,
    forward: f64,
    strike: f64,
    volatility: f64,
    years: f64,
    discount: f64,
) -> Result<f64> {
    check("forward", forward, false)?;
    check("strike", strike, true)?;
    check("volatility", volatility, true)?;
    check("time to expiry", years, true)?;
    check("discount factor", discount, false)?;
    let deviation = volatility * years.sqrt();
    Ok(black(kind, forward, strike, deviation, discount))
}

/// The volatility at which [`black_price`] gives a price.
///
/// Prices that no volatility gives are an [`Error::ImpossiblePrice`]. A price equal to the intrinsic
/// value gives zero. Deep in the money, a price holds few digits of time value,
/// so its volatility is no more accurate than those digits.
pub fn black_volatility(
    kind: OptionKind,
    price: f64,
    forward: f64,
    strike: f64,
    years: f64,
    discount: f64,
) -> Result<f64> {
    check("forward", forward, false)?;
    check("strike", strike, false)?;
    check("price", price, true)?;
    check("time to expiry", years, false)?;
    check("discount factor", discount, false)?;
    let paid = price / discount;
    let intrinsic = (kind.sign() * (forward - strike)).max(0.0);
    let extra = paid - intrinsic;
    let rounding = 4.0 * f64::EPSILON * (paid + intrinsic);
    if extra < -rounding {
        return Err(Error::ImpossiblePrice(format!(
            "price {price} is below the intrinsic value {}",
            intrinsic * discount
        )));
    }
    // Largest time value, reached as volatility grows without limit.
    let most = forward.min(strike);
    if extra >= most {
        return Err(Error::ImpossiblePrice(format!(
            "price {price} is not below {}, the most this option can be worth",
            (intrinsic + most) * discount
        )));
    }
    if extra <= 0.0 {
        return Ok(0.0);
    }
    let scale = (forward * strike).sqrt();
    let moneyness = -ln(forward / strike).abs();
    let deviation = deviation(extra / scale, moneyness).ok_or_else(|| {
        Error::NoConvergence(format!("no volatility found for a price of {price}"))
    })?;
    Ok(deviation / years.sqrt())
}

/// Solves `b(s) = target` for the option out of the money, where
/// `b(s) = exp(x/2) N(x/s + s/2) - exp(-x/2) N(x/s - s/2)` with `x <= 0`.
fn deviation(target: f64, x: f64) -> Option<f64> {
    let (up, down) = (exp(0.5 * x), exp(-0.5 * x));
    let value = |s: f64| up * normal_cdf(x / s + 0.5 * s) - down * normal_cdf(x / s - 0.5 * s);
    // What is missing from the largest value, computed without cancellation.
    let missing = |s: f64| up * normal_cdf(-x / s - 0.5 * s) + down * normal_cdf(x / s - 0.5 * s);

    // The price is steepest at `turn`. Below it the logarithm of the price is
    // solved, and above it that of the missing part. Both are concave there.
    let turn = (-2.0 * x).sqrt();
    let low = turn > 0.0 && target < value(turn);
    let goal = if low { ln(target) } else { ln(up - target) };
    let mut s = if low {
        turn
    } else {
        turn.max(target * (2.0 * PI).sqrt())
    };
    let (mut least, mut most) = (0.0f64, f64::INFINITY);
    for _ in 0..100 {
        let slope = up * normal_density(x / s + 0.5 * s);
        let (gap, step) = if low {
            let v = value(s);
            let gap = goal - ln(v);
            (gap, gap * v / slope)
        } else {
            let v = missing(s);
            let gap = ln(v) - goal;
            (gap, gap * v / slope)
        };
        if gap == 0.0 {
            return Some(s);
        }
        // A price too small to compute also means that `s` is too low.
        if gap > 0.0 || gap.is_nan() {
            least = s;
        } else {
            most = s;
        }
        let mut next = s + step;
        if !(next >= least && next <= most) {
            next = if most.is_finite() {
                0.5 * (least + most)
            } else {
                2.0 * s
            };
        }
        // Each step squares the relative error, so the next one would change
        // nothing.
        if (next - s).abs() <= 1e-9 * s {
            return Some(next);
        }
        s = next;
    }
    None
}

/// The normal distribution over its density.
pub(crate) fn mills(x: f64) -> f64 {
    if x > -25.0 {
        return normal_cdf(x) / normal_density(x);
    }
    let y = (x * x).recip();
    (1.0 - y * (1.0 - 3.0 * y * (1.0 - 5.0 * y * (1.0 - 7.0 * y * (1.0 - 9.0 * y))))) / -x
}

/// The same as [`deviation`] for the logarithm of `target`, which can be too small for a
/// floating-point number.
pub(crate) fn deviation_from_log(goal: f64, x: f64) -> Option<f64> {
    if goal > -500.0 {
        return deviation(exp(goal), x);
    }
    let mut s = -x / (-2.0 * goal).sqrt();
    for _ in 0..50 {
        let (h, t) = (x / s, 0.5 * s);
        let gap = mills(h + t) - mills(h - t);
        let found = ln(gap) - 0.5 * (h * h + t * t) - 0.5 * ln(2.0 * PI);
        let next = s + (goal - found) * gap;
        if (next - s).abs() <= 1e-12 * s {
            return Some(next);
        }
        s = next;
    }
    None
}

/// Derivatives of Black's formula for one option, before scaling by quantity.
pub(crate) struct Slopes {
    pub(crate) value: f64,
    /// With respect to the forward.
    pub(crate) forward: f64,
    /// Twice with respect to the forward.
    pub(crate) forward_twice: f64,
    /// With respect to the standard deviation.
    pub(crate) deviation: f64,
}

pub(crate) fn slopes(
    kind: OptionKind,
    forward: f64,
    strike: f64,
    deviation: f64,
    discount: f64,
) -> Slopes {
    let moneyness = ln(forward / strike);
    let d1 = if deviation > 0.0 {
        moneyness / deviation + 0.5 * deviation
    } else if moneyness == 0.0 {
        0.0
    } else {
        moneyness * f64::INFINITY
    };
    let density = discount * normal_density(d1);
    Slopes {
        value: black(kind, forward, strike, deviation, discount),
        forward: kind.sign() * discount * normal_cdf(kind.sign() * d1),
        forward_twice: if deviation > 0.0 {
            density / (forward * deviation)
        } else {
            0.0
        },
        deviation: density * forward,
    }
}
