// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, by the error function of the `libm` crate. The
// inverse starts from formula 26.2.23 of M. Abramowitz and I. A. Stegun,
// "Handbook of Mathematical Functions" (1964).

use std::f64::consts::{FRAC_1_SQRT_2, PI};

/// Probability that a standard normal variable is below `x`.
///
/// Accurate relative to its own size far into the lower tail:
///
/// ```
/// let p = oxi_ito_math::normal_cdf(-20.0);
/// assert!((p / 2.753_624_118_606_233_7e-89 - 1.0).abs() < 1e-12);
/// ```
pub fn normal_cdf(x: f64) -> f64 {
    0.5 * libm::erfc(-x * FRAC_1_SQRT_2)
}

/// Density of a standard normal variable at `x`.
pub fn normal_density(x: f64) -> f64 {
    (-0.5 * x * x).exp() / (2.0 * PI).sqrt()
}

/// The number below which a standard normal variable falls with probability `p`.
///
/// Returns NaN unless `p` lies between 0 and 1.
///
/// ```
/// let x = oxi_ito_math::inverse_normal_cdf(0.975);
/// assert!((x - 1.959_963_984_540_054).abs() < 1e-14);
/// ```
pub fn inverse_normal_cdf(p: f64) -> f64 {
    if p > 0.5 {
        return -inverse_normal_cdf(1.0 - p);
    }
    if p == 0.0 {
        return f64::NEG_INFINITY;
    }
    if p.is_nan() || p < 0.0 {
        return f64::NAN;
    }
    // Good to three digits; each correction triples the number of digits.
    let t = (-2.0 * p.ln()).sqrt();
    let top = 2.515_517 + t * (0.802_853 + t * 0.010_328);
    let bottom = 1.0 + t * (1.432_788 + t * (0.189_269 + t * 0.001_308));
    let mut x = top / bottom - t;
    for _ in 0..3 {
        let gap = (normal_cdf(x) - p) / normal_density(x);
        x -= gap / (1.0 + 0.5 * x * gap);
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        // Abramowitz and Stegun, table 26.1.
        for (x, p) in [
            (0.0, 0.5),
            (1.0, 0.841_344_746_068_543),
            (2.0, 0.977_249_868_051_821),
            (3.0, 0.998_650_101_968_370),
        ] {
            assert!((normal_cdf(x) - p).abs() < 1e-15);
            assert!((normal_cdf(-x) - (1.0 - p)).abs() < 1e-15);
        }
        assert_eq!(normal_cdf(f64::NEG_INFINITY), 0.0);
        assert_eq!(normal_cdf(f64::INFINITY), 1.0);
        assert_eq!(normal_density(f64::INFINITY), 0.0);
    }

    #[test]
    fn inverse() {
        for i in 1..2000 {
            let x = -37.0 + f64::from(i) * 0.02;
            let back = inverse_normal_cdf(normal_cdf(x));
            // Above zero, the probability itself holds fewer digits.
            let lost = 1e-16 / normal_density(x).max(1e-300);
            let allowed = if x > 0.0 { 2.0 * lost } else { 0.0 } + 1e-13;
            assert!((back - x).abs() < allowed, "{x} came back as {back}");
        }
        assert!(inverse_normal_cdf(0.5).abs() < 1e-16);
        assert_eq!(inverse_normal_cdf(0.0), f64::NEG_INFINITY);
        assert_eq!(inverse_normal_cdf(1.0), f64::INFINITY);
        assert!(inverse_normal_cdf(-0.1).is_nan() && inverse_normal_cdf(1.1).is_nan());
        assert!(inverse_normal_cdf(f64::NAN).is_nan());
    }
}
