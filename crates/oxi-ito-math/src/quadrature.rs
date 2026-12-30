// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, by Newton's method on the three-term recurrence of
// Legendre polynomials (M. Abramowitz and I. A. Stegun, "Handbook of Mathematical
// Functions" (1964), 22.7.10 and 25.4.29).

use crate::cos;
use std::f64::consts::PI;

/// Points and weights of the Gauss-Legendre rule with `n` points on -1 to 1.
///
/// The rule is exact for polynomials of degree below `2n`. Points are in
/// ascending order.
///
/// ```
/// let area: f64 = oxi_ito_math::gauss_legendre(5).iter().map(|(x, w)| w * x.powi(8)).sum();
/// assert!((area - 2.0 / 9.0).abs() < 1e-15);
/// ```
pub fn gauss_legendre(n: usize) -> Vec<(f64, f64)> {
    let size = n as f64;
    // The polynomial and its derivative.
    let legendre = |x: f64| {
        let (mut before, mut now) = (1.0, x);
        for k in 2..=n {
            let k = k as f64;
            (before, now) = (now, ((2.0 * k - 1.0) * x * now - (k - 1.0) * before) / k);
        }
        (now, size * (before - x * now) / (1.0 - x * x))
    };
    let mut rule = Vec::with_capacity(n);
    for i in 0..n {
        let mut x = -cos(PI * (i as f64 + 0.75) / (size + 0.5));
        for _ in 0..8 {
            let (value, slope) = legendre(x);
            x -= value / slope;
        }
        if 2 * i + 1 == n {
            x = 0.0;
        }
        let slope = legendre(x).1;
        rule.push((x, 2.0 / ((1.0 - x * x) * slope * slope)));
    }
    rule
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrates_polynomials_exactly() {
        for n in 1..100 {
            let rule = gauss_legendre(n);
            assert!(rule.windows(2).all(|p| p[0].0 < p[1].0));
            for degree in [0, 1, 2, n, 2 * n - 1] {
                if degree >= 2 * n {
                    continue;
                }
                let area: f64 = rule.iter().map(|(x, w)| w * x.powi(degree as i32)).sum();
                let expected = if degree % 2 == 0 {
                    2.0 / (degree as f64 + 1.0)
                } else {
                    0.0
                };
                assert!((area - expected).abs() < 1e-14, "{n} points, x^{degree}");
            }
        }
        assert!(gauss_legendre(0).is_empty());
    }
}
