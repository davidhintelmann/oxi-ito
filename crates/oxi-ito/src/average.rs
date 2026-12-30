// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. The arithmetic average as a lognormal variable follows
// S. Turnbull and L. Wakeman, "A quick algorithm for pricing European average options"
// (1991), with two moments as in E. Levy, "Pricing European average rate currency
// options" (1992). The integral over factors follows J. Choi, "Sum of all
// Black-Scholes-Merton models: an efficient pricing method for spread, basket, and
// Asian options" (2018), with factors found by repeated projection.

//! Expected payoffs of options on averages, with their derivatives.
//!
//! Prices on the dates are lognormal, with forwards `f` and total variances `w` that do
//! not fall over time. The covariance of two logarithms is the variance of the earlier.

use oxi_ito_math::{cos, exp, exp_m1, ln, ln_1p};
use std::sync::OnceLock;

use oxi_ito_math::{gauss_hermite, normal_cdf, normal_density};

/// Expected payoff and its derivatives.
#[derive(Debug, Clone, Default)]
pub(crate) struct Expected {
    pub(crate) value: f64,
    /// With respect to each forward.
    pub(crate) forwards: Vec<f64>,
    /// With respect to each total variance.
    pub(crate) variances: Vec<f64>,
    /// Second derivative with respect to a factor on all forwards at once.
    pub(crate) curvature: f64,
}

/// Black's formula without discounting: the value, and its derivatives with respect to
/// the forward, the variance, and twice the forward.
pub(crate) fn black_slopes(sign: f64, forward: f64, strike: f64, variance: f64) -> [f64; 4] {
    if variance <= 1e-24 {
        let inside = sign * (forward - strike) > 0.0;
        return if inside {
            [sign * (forward - strike), sign, 0.0, 0.0]
        } else {
            [0.0; 4]
        };
    }
    let deviation = variance.sqrt();
    let d1 = ln(forward / strike) / deviation + 0.5 * deviation;
    let (asset, cash) = (normal_cdf(sign * d1), normal_cdf(sign * (d1 - deviation)));
    let density = normal_density(d1);
    [
        (sign * (forward * asset - strike * cash)).max(0.0),
        sign * asset,
        0.5 * forward * density / deviation,
        density / (forward * deviation),
    ]
}

/// Payoff that is exercised for certain, or never, whatever the volatility.
fn certain(sign: f64, forwards: &[f64], strike: f64, count: f64) -> Expected {
    let n = forwards.len();
    let inside = sign * (forwards.iter().sum::<f64>() / count - strike) > 0.0;
    let (value, slope) = if inside {
        let average = forwards.iter().sum::<f64>() / count;
        (sign * (average - strike), sign / count)
    } else {
        (0.0, 0.0)
    };
    Expected {
        value,
        forwards: vec![slope; n],
        variances: vec![0.0; n],
        curvature: 0.0,
    }
}

/// Sum of what follows each entry.
fn after(values: &[f64]) -> Vec<f64> {
    let mut rest = 0.0;
    let mut result: Vec<f64> = (values.iter().rev())
        .map(|v| {
            let now = rest;
            rest += v;
            now
        })
        .collect();
    result.reverse();
    result
}

/// Geometric average of `count` prices, of which the known ones have logarithms that
/// add up to `known`.
pub(crate) fn geometric(
    sign: f64,
    f: &[f64],
    w: &[f64],
    known: f64,
    strike: f64,
    count: f64,
) -> Expected {
    let n = f.len();
    let logs: f64 = f.iter().zip(w).map(|(f, w)| ln(*f) - 0.5 * w).sum();
    // How often the variance up to a date enters that of the sum.
    let times = |i: usize| (2 * (n - 1 - i) + 1) as f64 / (count * count);
    let variance: f64 = w.iter().enumerate().map(|(i, w)| w * times(i)).sum();
    let forward = exp((known + logs) / count + 0.5 * variance);
    let [value, delta, vega, gamma] = black_slopes(sign, forward, strike, variance);
    let slope = delta * forward;
    let power = n as f64 / count;
    Expected {
        value,
        forwards: f.iter().map(|f| slope / (count * f)).collect(),
        variances: (0..n)
            .map(|i| 0.5 * slope * (times(i) - 1.0 / count) + vega * times(i))
            .collect(),
        curvature: gamma * (forward * power).powi(2) + slope * power * (power - 1.0),
    }
}

/// Sum of prices over `count`, taken to be lognormal with the right mean and variance.
/// Prices without variance only lower the strike.
pub(crate) fn turnbull_wakeman(
    sign: f64,
    f: &[f64],
    w: &[f64],
    strike: f64,
    count: f64,
) -> Expected {
    let fixed = w.partition_point(|&w| w <= 0.0);
    let known = f[..fixed].iter().sum::<f64>() / count;
    let left = strike - known;
    if left <= 0.0 || fixed == f.len() {
        return certain(sign, f, strike, count);
    }
    let w = &w[fixed..];
    let a: Vec<f64> = f[fixed..].iter().map(|f| f / count).collect();
    let rest = after(&a);
    let mean: f64 = a.iter().sum();
    // The second moment less the square of the first.
    let excess: f64 = (0..a.len())
        .map(|i| exp_m1(w[i]) * a[i] * (a[i] + 2.0 * rest[i]))
        .sum();
    let second = mean * mean + excess;
    let variance = ln_1p(excess / (mean * mean));
    let [value, delta, vega, gamma] = black_slopes(sign, mean, left, variance);
    // The value is proportional to the mean and the strike together.
    let by_known = (delta * mean - value) / left;
    let mut forwards = vec![by_known / count; fixed];
    let mut variances = vec![0.0; fixed];
    let mut earlier = 0.0;
    for i in 0..a.len() {
        let growth = exp(w[i]);
        let slope = 2.0 * (growth * (a[i] + rest[i]) + earlier) / second - 2.0 / mean;
        forwards.push((delta + vega * slope) / count);
        variances.push(vega * growth * a[i] * (a[i] + 2.0 * rest[i]) / second);
        earlier += growth * a[i];
    }
    Expected {
        value,
        forwards,
        variances,
        curvature: gamma * (mean * (1.0 + known / left)).powi(2),
    }
}

/// Most factors that are integrated numerically.
const FACTORS: usize = 8;
/// Aim for the error of leaving out a factor or a point, relative to the price.
const TOLERANCE: f64 = 1e-6;
/// Most points for one factor.
const POINTS: usize = 24;
/// Products of weights below this are left out.
const LEAST: f64 = 1e-10;

fn rule(n: usize) -> &'static [(f64, f64)] {
    static RULES: OnceLock<Vec<Vec<(f64, f64)>>> = OnceLock::new();
    &RULES.get_or_init(|| (0..=POINTS).map(gauss_hermite).collect())[n]
}

/// Loadings of independent normal factors that add up to the logarithms.
struct Factors {
    /// The factor that moves the sum the most, solved in closed form.
    first: Vec<f64>,
    /// Others with their number of points, from the most important on.
    others: Vec<(Vec<f64>, usize)>,
}

impl Factors {
    fn new(a: &[f64], w: &[f64]) -> Self {
        let n = a.len();
        let mut found: Vec<Vec<f64>> = Vec::new();
        // Covariance of the logarithms not yet explained, times a vector.
        let covariance = |found: &[Vec<f64>], x: &[f64]| {
            let rest = after(x);
            let (mut before, mut total) = (0.0, 0.0);
            let mut y: Vec<f64> = (0..n)
                .map(|k| {
                    total += (w[k] - before) * (rest[k] + x[k]);
                    before = w[k];
                    total
                })
                .collect();
            for v in found {
                let along: f64 = v.iter().zip(x).map(|(v, x)| v * x).sum();
                y.iter_mut().zip(v).for_each(|(y, v)| *y -= along * v);
            }
            y
        };
        // The factor along which a combination of the logarithms moves.
        let loading = |found: &[Vec<f64>], x: &[f64]| {
            let mut y = covariance(found, x);
            let size: f64 = y.iter().zip(x).map(|(y, x)| y * x).sum();
            let scale = if size > 0.0 { size.sqrt().recip() } else { 0.0 };
            y.iter_mut().for_each(|y| *y *= scale);
            y
        };
        let first = loading(&found, a);
        found.push(first.clone());
        let mean: f64 = a.iter().sum();
        let weighted = |v: &[f64], u: &[f64]| -> f64 {
            (0..n).map(|i| a[i] * v[i] * u[i]).sum::<f64>() / mean
        };
        let deviation = weighted(&first, &vec![1.0; n]);
        let mut others = Vec::new();
        while found.len() < n.min(FACTORS + 1) {
            // A few steps of the power method are enough: any direction gives a valid
            // factor, and good ones explain more.
            let k = found.len() as f64;
            let mut x: Vec<f64> = (0..n)
                .map(|i| a[i] * cos((i as f64 + 0.5) / n as f64 * k * std::f64::consts::PI))
                .collect();
            for _ in 0..6 {
                let y = covariance(&found, &x);
                x = y.iter().zip(a).map(|(y, a)| y * a * a).collect();
                let size = x.iter().fold(0.0f64, |m, x| m.max(x.abs()));
                if size <= 0.0 {
                    break;
                }
                x.iter_mut().for_each(|x| *x /= size);
            }
            let next = loading(&found, &x);
            // How far the factor bends the sum, on its own and with the first.
            let own = 0.5 * weighted(&next, &next) / deviation;
            let joint = weighted(&next, &first).abs() / deviation;
            let bend = own.max(joint);
            if bend.is_nan() || bend * bend <= TOLERANCE {
                break;
            }
            let points = (0.5 * ln(TOLERANCE) / ln(bend.min(0.9))).ceil() as usize + 1;
            others.push((next.clone(), points.clamp(2, POINTS)));
            found.push(next);
        }
        Self { first, others }
    }

    /// Calls `f` with the amounts at each point of the other factors and its weight.
    fn visit(&self, a: &[f64], f: &mut impl FnMut(&[f64], f64)) {
        fn descend(
            others: &[(Vec<f64>, usize)],
            a: &[f64],
            weight: f64,
            f: &mut impl FnMut(&[f64], f64),
        ) {
            let Some(((loadings, points), rest)) = others.split_first() else {
                return f(a, weight);
            };
            let mut moved = vec![0.0; a.len()];
            for &(z, share) in rule(*points) {
                if weight * share < LEAST {
                    continue;
                }
                for i in 0..a.len() {
                    moved[i] = a[i] * exp(loadings[i] * (z - 0.5 * loadings[i]));
                }
                descend(rest, &moved, weight * share, f);
            }
        }
        descend(&self.others, a, 1.0, f);
    }
}

/// Sum of prices over `count`, by integration over the factors that move them.
pub(crate) fn choi(sign: f64, f: &[f64], w: &[f64], strike: f64, count: f64) -> Expected {
    let n = f.len();
    if strike <= 0.0 || w.last().is_none_or(|&w| w <= 1e-24) {
        return certain(sign, f, strike, count);
    }
    let a: Vec<f64> = f.iter().map(|f| f / count).collect();
    let factors = Factors::new(&a, w);
    let first = &factors.first;
    let mut result = Expected {
        forwards: vec![0.0; n],
        variances: vec![0.0; n],
        ..Expected::default()
    };
    let mut amounts = vec![0.0; n];
    let mut guess = 0.0;
    factors.visit(&a, &mut |a, weight| {
        // The sum rises and is convex in the first factor.
        let mut z: f64 = guess;
        let mut slope = 0.0;
        for _ in 0..100 {
            let mut total = 0.0;
            slope = 0.0;
            for i in 0..n {
                amounts[i] = a[i] * exp(first[i] * (z - 0.5 * first[i]));
                total += amounts[i];
                slope += amounts[i] * first[i];
            }
            // In the logarithm the sum is almost a straight line. Far out, prices that
            // are already known can keep the sum above the strike.
            let step = ln(total / strike) * total / slope;
            z = (z - step.clamp(-10.0, 10.0)).clamp(-60.0, 60.0);
            if step.abs() < 1e-9 || z.abs() >= 60.0 {
                break;
            }
        }
        guess = z;
        let mut value = -strike * normal_cdf(-sign * z);
        for i in 0..n {
            let chance = normal_cdf(sign * (first[i] - z));
            value += a[i] * chance;
            result.forwards[i] += weight * sign * chance * a[i] / f[i];
        }
        result.value += weight * sign * value;
        // Second derivatives of the payoff are a spike where the sum is the strike.
        let spike = weight * normal_density(z) / slope;
        if spike > 0.0 {
            let mut rest = 0.0;
            for i in (0..n).rev() {
                result.variances[i] += 0.5 * spike * amounts[i] * (amounts[i] + 2.0 * rest);
                rest += amounts[i];
            }
            result.curvature += spike * strike * strike;
        }
    });
    result.value = result.value.max(0.0);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected payoff by stepping back through the dates. The strike less the prices so
    /// far, over the present price, is all that matters, so one dimension is enough.
    fn by_steps(f: &[f64], w: &[f64], strike: f64) -> f64 {
        let n = f.len();
        let (size, top) = (1500, 3.0 * n as f64);
        // Points are dense where little is left to pay.
        let place = |i: usize| top * (i as f64 / size as f64).powi(2);
        let rule = oxi_ito_math::gauss_legendre(20);
        let mut future = vec![0.0; size + 1];
        // Expected sum of later prices over the present one.
        let mut linear = 0.0;
        for step in (0..n).rev() {
            let (f0, w0) = if step == 0 {
                (1.0, 0.0)
            } else {
                (f[step - 1], w[step - 1])
            };
            let (growth, variance) = (f[step] / f0, w[step] - w0);
            let deviation = variance.sqrt();
            let at = |y: f64| {
                if y <= 0.0 {
                    return linear - y;
                }
                let x = (y / top).sqrt() * size as f64;
                if x >= size as f64 {
                    return 0.0;
                }
                let i = (x as usize).clamp(1, size - 2);
                let t = x - i as f64;
                let v = &future[i - 1..i + 3];
                v[0] * (-t * (t - 1.0) * (t - 2.0) / 6.0)
                    + v[1] * ((t + 1.0) * (t - 1.0) * (t - 2.0) / 2.0)
                    + v[2] * (-(t + 1.0) * t * (t - 2.0) / 2.0)
                    + v[3] * ((t + 1.0) * t * (t - 1.0) / 6.0)
            };
            // The kink lies where the next price equals what is left, so split there.
            let value = |y: f64| {
                let kink = ((y / growth).max(1e-300).ln() + 0.5 * variance) / deviation;
                let kink = kink.clamp(-9.0, 9.0);
                let mut total = 0.0;
                let ends = [-9.0, 0.5 * (kink - 9.0), kink, 0.5 * (kink + 9.0), 9.0];
                for (from, to) in ends.windows(2).map(|e| (e[0], e[1])) {
                    let half: f64 = 0.5 * (to - from);
                    for &(x, weight) in &rule {
                        let z = 0.5 * (from + to) + half * x;
                        let ratio = growth * (deviation * z - 0.5 * variance).exp();
                        total += half * weight * normal_density(z) * ratio * at(y / ratio - 1.0);
                    }
                }
                total
            };
            if step == 0 {
                return value(strike);
            }
            future = (0..=size).map(|i| value(place(i))).collect();
            linear = growth * (1.0 + linear);
        }
        0.0
    }

    fn dates(n: usize, first: f64, total: f64) -> (Vec<f64>, Vec<f64>) {
        let time = |i: usize| first + (1.0 - first) * (i + 1) as f64 / n as f64;
        (
            (0..n).map(|i| (0.03 * time(i)).exp()).collect(),
            (0..n).map(|i| total * time(i)).collect(),
        )
    }

    #[test]
    fn averages_match_an_independent_method() {
        let mut worst = [0.0f64; 2];
        for (n, first, total) in [
            (4, 0.0, 0.04),
            (12, 0.0, 0.0625),
            (12, 0.7, 0.0625),
            (20, 0.0, 0.36),
        ] {
            let (f, w) = dates(n, first, total);
            for strike in [0.7, 0.95, 1.05, 1.5] {
                let exact = by_steps(&f, &w, strike * n as f64) / n as f64;
                let found = choi(1.0, &f, &w, strike, n as f64);
                let rough = turnbull_wakeman(1.0, &f, &w, strike, n as f64);
                worst[0] = worst[0].max((found.value - exact).abs());
                worst[1] = worst[1].max((rough.value - exact).abs());
            }
        }
        assert!(worst[0] < 1.5e-6 && worst[1] < 5e-3, "{worst:?}");
    }

    #[test]
    fn slopes_match_differences() {
        type Method = fn(f64, &[f64], &[f64], f64) -> Expected;
        let methods: [(Method, f64); 3] = [
            (|s, f, w, k| geometric(s, f, w, 0.3, k, 9.0), 1e-8),
            (|s, f, w, k| turnbull_wakeman(s, f, w, k, 9.0), 1e-8),
            (|s, f, w, k| choi(s, f, w, k, 9.0), 1e-5),
        ];
        let (f, w) = dates(7, 0.1, 0.09);
        for (method, limit) in methods {
            for sign in [1.0, -1.0] {
                for strike in [0.6, 0.78, 0.95] {
                    let base = method(sign, &f, &w, strike);
                    let near = |a: f64, b: f64| assert!((a - b).abs() < limit, "{a} {b}");
                    for i in 0..f.len() {
                        let bump = |f: &[f64], h: f64| {
                            let mut f = f.to_vec();
                            f[i] += h;
                            f
                        };
                        let h = 1e-4;
                        let change = method(sign, &bump(&f, h), &w, strike).value
                            - method(sign, &bump(&f, -h), &w, strike).value;
                        near(change / (2.0 * h), base.forwards[i]);
                        let change = method(sign, &f, &bump(&w, h), strike).value
                            - method(sign, &f, &bump(&w, -h), strike).value;
                        near(change / (2.0 * h), base.variances[i]);
                    }
                    let all = |h: f64| {
                        let f: Vec<f64> = f.iter().map(|f| f * (1.0 + h)).collect();
                        method(sign, &f, &w, strike).value
                    };
                    let bend = (all(1e-3) + all(-1e-3) - 2.0 * base.value) / 1e-6;
                    assert!((bend - base.curvature).abs() < 1e-4 * (1.0 + bend.abs()));
                }
            }
        }
    }

    #[test]
    fn daily_averages_agree_with_monthly_ones_in_the_limit() {
        let value = |n| {
            let (f, w) = dates(n, 0.0, 0.0625);
            choi(1.0, &f, &w, 1.0, n as f64).value
        };
        let [a, b, c] = [value(63), value(126), value(252)];
        // The gap to continuous averaging halves each time.
        assert!(((a - b) / (b - c) - 2.0).abs() < 0.02, "{a} {b} {c}");
    }
}
