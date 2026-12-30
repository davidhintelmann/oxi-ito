// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from D. B. Owen, "Tables for computing bivariate normal
// probabilities" (1956).

use crate::{asin, exp};
use std::f64::consts::PI;
use std::sync::OnceLock;

use crate::{gauss_legendre, normal_cdf};

fn rule() -> &'static [(f64, f64)] {
    static RULE: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
    RULE.get_or_init(|| gauss_legendre(24))
}

/// Owen's integral up to `a`, from 0 to 1.
fn owen_near(h: f64, a: f64) -> f64 {
    // Beyond this, the integrand is below 1e-17 of its first value.
    let end = a.min(9.0 / h.abs().max(1e-300));
    let half = 0.5 * end;
    let one = |&(x, weight): &(f64, f64)| {
        let square = (half * (1.0 + x)).powi(2);
        weight * exp(-0.5 * h * h * (1.0 + square)) / (1.0 + square)
    };
    half * rule().iter().map(one).sum::<f64>() / (2.0 * PI)
}

/// Owen's T: the chance of `x > h` and `0 < y < a x` for independent normal variables.
fn owen(h: f64, a: f64) -> f64 {
    let (h, size) = (h.abs(), a.abs());
    let value = if size <= 1.0 {
        owen_near(h, size)
    } else {
        // Seen from the other axis, the slope is below 1.
        let across = h * size;
        let (own, other) = (normal_cdf(-h), normal_cdf(-across));
        0.5 * (own + other) - own * other - owen_near(across, 1.0 / size)
    };
    value.copysign(a)
}

/// Probability that one standard normal variable is below `x` and another, with the given
/// correlation, is below `y`.
///
/// The error is about 1e-16 for correlations from -1 to 1. Arguments can be infinite.
///
/// ```
/// use oxi_ito_math::bivariate_normal_cdf;
///
/// // Both are negative in a share of cases that depends on the angle between them.
/// let angle = f64::acos(-0.5);
/// let expected = angle / std::f64::consts::TAU;
/// assert!((bivariate_normal_cdf(0.0, 0.0, 0.5) - expected).abs() < 1e-15);
/// ```
pub fn bivariate_normal_cdf(x: f64, y: f64, correlation: f64) -> f64 {
    if x.is_nan() || y.is_nan() || correlation.is_nan() {
        return f64::NAN;
    }
    if x == f64::NEG_INFINITY || y == f64::NEG_INFINITY {
        return 0.0;
    }
    if x == f64::INFINITY || y == f64::INFINITY {
        return normal_cdf(x.min(y));
    }
    if correlation >= 1.0 {
        return normal_cdf(x.min(y));
    }
    if correlation <= -1.0 {
        return (normal_cdf(x) - normal_cdf(-y)).max(0.0);
    }
    let root = ((1.0 - correlation) * (1.0 + correlation)).sqrt();
    if x == 0.0 && y == 0.0 {
        return 0.25 + asin(correlation) / (2.0 * PI);
    }
    // One term for each variable. At zero the slope is infinite, and T a quarter.
    let term = |own: f64, other: f64| {
        let along = other - correlation * own;
        if own == 0.0 {
            0.25f64.copysign(along)
        } else {
            owen(own, along / (own * root))
        }
    };
    let opposite = if x * y < 0.0 || x * y == 0.0 && x + y < 0.0 {
        0.5
    } else {
        0.0
    };
    let sum = 0.5 * (normal_cdf(x) + normal_cdf(y)) - term(x, y) - term(y, x) - opposite;
    sum.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::normal_density;
    use proptest::prelude::*;

    /// The definition: an integral over the first variable.
    fn by_integral(x: f64, y: f64, correlation: f64) -> f64 {
        let root = (1.0 - correlation * correlation).sqrt();
        // The integrand moves fastest where the other variable crosses its limit.
        let turn = (y / correlation).clamp(-9.0, x.max(-9.0));
        let width = 8.0 * root / correlation.abs().max(0.1);
        let mut stops = vec![-9.0, turn - width, turn, turn + width, x];
        stops.retain(|&s| (-9.0..=x).contains(&s));
        stops.sort_by(f64::total_cmp);
        let rule = gauss_legendre(20);
        let mut total = 0.0;
        for pair in stops.windows(2) {
            let half = (pair[1] - pair[0]) / 40.0;
            for k in 0..20 {
                let middle = pair[0] + half * f64::from(2 * k + 1);
                for &(u, weight) in &rule {
                    let z = middle + half * u;
                    let inner = normal_cdf((y - correlation * z) / root);
                    total += half * weight * normal_density(z) * inner;
                }
            }
        }
        total
    }

    proptest! {
        #[test]
        fn matches_its_definition(x in -5.0f64..5.0, y in -5.0f64..5.0, r in -0.9999f64..0.9999) {
            prop_assume!(r.abs() > 1e-3);
            let found = bivariate_normal_cdf(x, y, r);
            prop_assert!((found - by_integral(x, y, r)).abs() < 1e-14);
            prop_assert!((found - bivariate_normal_cdf(y, x, r)).abs() < 1e-15);
        }
    }

    #[test]
    fn limits() {
        let inf = f64::INFINITY;
        for (x, y) in [(0.3, -1.2), (0.0, 0.7), (-0.4, 0.0), (0.0, 0.0), (2.0, 2.0)] {
            let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-15, "{a} is not {b}");
            near(
                bivariate_normal_cdf(x, y, 0.0),
                normal_cdf(x) * normal_cdf(y),
            );
            assert_eq!(bivariate_normal_cdf(x, y, 1.0), normal_cdf(x.min(y)));
            assert_eq!(bivariate_normal_cdf(x, inf, 0.3), normal_cdf(x));
            assert_eq!(bivariate_normal_cdf(-inf, y, 0.3), 0.0);
            // All four quadrants together.
            let all = [(x, y, 0.6), (x, -y, -0.6), (-x, y, -0.6), (-x, -y, 0.6)];
            near(
                all.iter()
                    .map(|q| bivariate_normal_cdf(q.0, q.1, q.2))
                    .sum(),
                1.0,
            );
        }
        assert!(bivariate_normal_cdf(f64::NAN, 0.0, 0.5).is_nan());
    }
}
