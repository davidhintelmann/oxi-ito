// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, by the error function of the `libm` crate.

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
}
