// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation of the quadratic-exponential scheme with martingale correction of
// L. Andersen, "Simple and efficient simulation of the Heston stochastic volatility model"
// (2008).

//! Steps of a price with a random variance in a simulation.

use oxi_ito_math::{exp, ln, normal_cdf};

use crate::plane::Swing;

/// Below this the variance is not random, because formulas divide by it.
const CALM: f64 = 1e-6;

/// Where the scheme changes from the square of a normal draw to an exponential distribution, by
/// the squared deviation over the squared mean.
const BORDER: f64 = 1.5;

/// A step over a fixed time.
#[derive(Debug, Clone)]
pub(crate) struct Leap {
    /// The next variance averages `level * (1 - kept) + v * kept`.
    kept: f64,
    base: f64,
    /// Its variance is `noise.0 + noise.1 * v`.
    noise: (f64, f64),
    /// The logarithm of the price moves by these times one, the variances before and after,
    /// and, for the variance of what is left to chance, times both.
    drift: f64,
    before: f64,
    after: f64,
    spread: f64,
    correlation: f64,
    /// Weight of the draw that only the variance has.
    own: f64,
    is_calm: bool,
    /// Variance of the logarithm to expect over the step.
    pub(crate) expected: f64,
}

impl Leap {
    pub(crate) fn new(swing: &Swing<f64>, years: f64, expected: f64) -> Self {
        let Swing {
            speed,
            level,
            size,
            correlation,
            ..
        } = *swing;
        let kept = exp(-speed * years);
        let gone = 1.0 - kept;
        let square = size * size / speed;
        let is_calm = size < CALM;
        let lean = if is_calm { 0.0 } else { correlation / size };
        let half = 0.5 * years * (speed * lean - 0.5);
        Self {
            kept,
            base: level * gone,
            noise: (0.5 * level * square * gone * gone, square * kept * gone),
            drift: -lean * speed * level * years,
            before: half - lean,
            after: half + lean,
            spread: 0.5
                * years
                * if is_calm {
                    1.0
                } else {
                    1.0 - correlation * correlation
                },
            correlation,
            own: (1.0 - correlation * correlation).max(0.0).sqrt(),
            is_calm,
            expected,
        }
    }

    /// Whether the average of the price is its forward from every variance.
    pub(crate) fn is_fair(&self) -> bool {
        self.after + 0.5 * self.spread <= 0.0
    }

    /// The logarithm of the price over its forward and the variance after the step, from those
    /// before, a normal draw of the price and one of the variance alone.
    #[inline]
    pub(crate) fn step(&self, x: f64, v: f64, price: f64, own: f64) -> (f64, f64) {
        let mean = self.base + v * self.kept;
        if self.is_calm || mean <= 0.0 {
            let total = self.spread * (v + mean);
            let total = if self.is_calm { total } else { 0.0 };
            return (x - 0.5 * total + total.sqrt() * price, mean);
        }
        let draw = self.correlation * price + self.own * own;
        let rest = self.own * price - self.correlation * own;
        // The average of the exponential of `lift` times the next variance.
        let lift = self.after + 0.5 * self.spread;
        let ratio = (self.noise.0 + self.noise.1 * v) / (mean * mean);
        let (next, average) = if ratio <= BORDER {
            let twice = 2.0 / ratio.max(1e-300);
            let square = twice - 1.0 + (twice * (twice - 1.0)).sqrt();
            let scale = mean / (1.0 + square);
            let root = square.sqrt() + draw;
            let left = 1.0 - 2.0 * lift * scale;
            let average = (left > 0.0).then(|| lift * square * scale / left - 0.5 * ln(left));
            (scale * root * root, average)
        } else {
            let zero = (ratio - 1.0) / (ratio + 1.0);
            let rate = (1.0 - zero) / mean;
            let above = normal_cdf(-draw);
            let next = if above >= 1.0 - zero {
                0.0
            } else {
                ln((1.0 - zero) / above) / rate
            };
            let average = (lift < rate).then(|| ln(zero + rate * (1.0 - zero) / (rate - lift)));
            (next, average)
        };
        // Without an average, the drift of the model itself.
        let drift = average.map_or(self.drift + self.before * v, |average| {
            -average - 0.5 * self.spread * v
        });
        let total = self.spread * (v + next);
        (x + drift + self.after * next + total.sqrt() * rest, next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxi_ito_math::inverse_normal_cdf;

    /// Averages over an even grid of both draws.
    fn averages(leap: &Leap, v: f64) -> [f64; 3] {
        const COUNT: usize = 1500;
        let draws: Vec<f64> = (0..COUNT)
            .map(|i| inverse_normal_cdf((i as f64 + 0.5) / COUNT as f64))
            .collect();
        let mut sums = [0.0; 3];
        for &a in &draws {
            for &b in &draws {
                let (x, next) = leap.step(0.0, v, a, b);
                sums = [sums[0] + exp(x), sums[1] + next, sums[2] + next * next];
            }
        }
        sums.map(|x| x / (COUNT * COUNT) as f64)
    }

    #[test]
    fn steps_have_the_right_averages() {
        let swing = |size, correlation| Swing {
            now: 0.04,
            speed: 1.5,
            level: 0.05,
            size,
            correlation,
        };
        for (size, correlation) in [(0.3, -0.7), (1.0, -0.9), (0.6, 0.3), (1e-8, -0.5)] {
            let leap = Leap::new(&swing(size, correlation), 0.05, 0.0);
            for v in [0.0, 0.001, 0.04, 0.3] {
                let [price, first, second] = averages(&leap, v);
                let mean = leap.base + leap.kept * v;
                let spread = leap.noise.0 + leap.noise.1 * v;
                assert!((price - 1.0).abs() < 2e-4, "{size} {v}: price {price}");
                assert!(
                    (first - mean).abs() < 2e-3 * mean,
                    "{size} {v}: {first} {mean}"
                );
                let found = second - first * first;
                assert!(
                    (found - spread).abs() < 0.02 * spread + 1e-11,
                    "{size} {v}: {found} {spread}"
                );
            }
        }
    }
}
