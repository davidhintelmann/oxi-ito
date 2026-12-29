// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, by bisection and Newton's method between the zeros of
// neighbouring Hermite polynomials (M. Abramowitz and I. A. Stegun, "Handbook of
// Mathematical Functions" (1964), 22.7.14 and 25.4.46).

/// Points and weights of the Gauss-Hermite rule with `n` points, for expectations
/// over a standard normal variable.
///
/// The rule is exact for polynomials of degree below `2n`. Points are in ascending
/// order. `n` is meant to be below 100.
///
/// ```
/// let fourth: f64 = oxi_ito_math::gauss_hermite(3).iter().map(|(x, w)| w * x.powi(4)).sum();
/// assert!((fourth - 3.0).abs() < 1e-14);
/// ```
pub fn gauss_hermite(n: usize) -> Vec<(f64, f64)> {
    // Normalised polynomials of degree `n - 1` and `n`.
    let hermite = |n: usize, x: f64| {
        let (mut before, mut now) = (0.0, 1.0);
        for k in 1..=n {
            let k = k as f64;
            (before, now) = (now, (x * now - (k - 1.0).sqrt() * before) / k.sqrt());
        }
        (before, now)
    };
    let mut zeros: Vec<f64> = Vec::new();
    for degree in 1..=n {
        // Exactly one zero lies between any two of the degree before.
        let reach = 2.0 * (degree as f64).sqrt() + 1.0;
        let mut ends = vec![-reach];
        ends.extend(&zeros);
        ends.push(reach);
        zeros = ends
            .windows(2)
            .map(|pair| {
                let (mut low, mut high) = (pair[0], pair[1]);
                let rising = hermite(degree, high).1 > hermite(degree, low).1;
                for _ in 0..12 {
                    let middle = 0.5 * (low + high);
                    if (hermite(degree, middle).1 > 0.0) == rising {
                        high = middle;
                    } else {
                        low = middle;
                    }
                }
                let mut x = 0.5 * (low + high);
                for _ in 0..4 {
                    let (before, now) = hermite(degree, x);
                    x -= now / (before * (degree as f64).sqrt());
                }
                x
            })
            .collect();
        if degree % 2 == 1 {
            zeros[degree / 2] = 0.0;
        }
    }
    let weight = |&x: &f64| (x, 1.0 / (n as f64 * hermite(n, x).0.powi(2)));
    zeros.iter().map(weight).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_of_a_normal_variable_are_exact() {
        for n in 1..60 {
            let rule = gauss_hermite(n);
            assert!(rule.windows(2).all(|p| p[0].0 < p[1].0));
            let mut moment = 1.0;
            for half in 0..n.min(20) {
                let power = 2 * half as i32;
                let sum: f64 = rule.iter().map(|(x, w)| w * x.powi(power)).sum();
                assert!((sum / moment - 1.0).abs() < 1e-11, "{n} {power} {sum}");
                let odd: f64 = rule.iter().map(|(x, w)| w * x.powi(power + 1)).sum();
                assert!(
                    odd.abs() < 1e-11 * moment * f64::from(power + 1),
                    "{n} {odd}"
                );
                moment *= f64::from(power + 1);
            }
        }
    }
}
