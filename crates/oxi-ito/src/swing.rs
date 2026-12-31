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
    years: f64,
    /// Correlation over the volatility of variance, and that times the speed and years, for a
    /// leverage other than one.
    lean: (f64, f64),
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
            years,
            lean: (lean, lean * speed * years),
            own: (1.0 - correlation * correlation).max(0.0).sqrt(),
            is_calm,
            expected,
        }
    }

    /// The same step for a price that moves by a multiple of the volatility.
    #[inline]
    fn scaled(&self, leverage: f64) -> Self {
        let square = leverage * leverage;
        let half = 0.5 * (self.lean.1 * leverage - 0.5 * self.years * square);
        Self {
            drift: self.drift * leverage,
            before: half - self.lean.0 * leverage,
            after: half + self.lean.0 * leverage,
            spread: self.spread * square,
            ..*self
        }
    }

    /// [`step`](Self::step) for a price whose volatility is multiplied by a leverage that depends
    /// on its logarithm.
    ///
    /// On a scale of places on which the leverage is one, noise only adds up, and the drift is
    /// $-\tfrac12 (L + L') v$. The average of that before and after the step is used, so errors
    /// fall with the square of the length of steps as far as they come from the leverage.
    #[inline]
    pub(crate) fn step_with(
        &self,
        leverage: &Leverage,
        x: f64,
        v: f64,
        price: f64,
        own: f64,
    ) -> (f64, f64) {
        let guess = 0.5 * (v + self.base + v * self.kept) * self.years;
        // Tables are not exact, so moves are those from where they put the price now. Errors
        // would otherwise add up over the steps.
        let place = leverage.place(x);
        let here = leverage.from(place);
        let lever = leverage.around(place, here, guess).0;
        let (moved, next) = self.scaled(lever).step(x, v, price, own);
        let variance = 0.5 * (v + next) * self.years;
        let noise = (moved - x) / lever + 0.5 * lever * variance;
        let fall = |place: f64, x: f64| {
            let (lever, bend) = leverage.around(place, x, variance);
            0.5 * lever * variance + bend / lever
        };
        let first = fall(place, here);
        let end = place + noise - first;
        let last = fall(end, leverage.from(end));
        // Each counts as much as the variance that belongs to it.
        let share = if v + next > 0.0 {
            next / (v + next)
        } else {
            0.5
        };
        let end = place + noise - first * (1.0 - share) - last * share;
        (x + leverage.from(end) - here, next)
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

/// A leverage by the logarithm of the price, and places on a scale on which it is one.
#[derive(Debug, Clone)]
pub(crate) struct Leverage {
    places: Even,
    logarithms: Even,
}

impl Leverage {
    /// From positive leverages at evenly spaced logarithms.
    pub(crate) fn new(start: f64, step: f64, levers: &[f64]) -> Self {
        let mut places = Vec::with_capacity(levers.len());
        let mut place = 0.0;
        places.push(place);
        for pair in levers.windows(2) {
            place += step * 0.5 * (pair[0].recip() + pair[1].recip());
            places.push(place);
        }
        let places = Even::new(start, step, places);
        // The inverse, on twice as many places.
        let count = 2 * levers.len();
        let width = place / count as f64;
        let mut k = 0;
        let inverse = (0..=count).map(|i| {
            let y = width * i as f64;
            while k + 2 < places.values.len() && places.values[k + 1] < y {
                k += 1;
            }
            let (low, high) = (places.values[k], places.values[k + 1]);
            start + step * (k as f64 + ((y - low) / (high - low)).min(1.0))
        });
        let logarithms = Even::new(0.0, width, inverse.collect());
        Self { places, logarithms }
    }

    /// The leverage at a logarithm.
    pub(crate) fn at(&self, x: f64) -> f64 {
        let step = self.places.density.recip();
        2.0 * step / (self.place(x + step) - self.place(x - step))
    }

    /// The average leverage around a place for moves with some variance, and how much further
    /// they go up than down.
    #[inline]
    fn around(&self, place: f64, x: f64, variance: f64) -> (f64, f64) {
        let root = variance.max(1e-12).sqrt();
        let (up, down) = (self.from(place + root), self.from(place - root));
        (0.5 * (up - down) / root, 0.5 * (up + down) - x)
    }

    #[inline]
    fn place(&self, x: f64) -> f64 {
        self.places.at(x)
    }

    #[inline]
    fn from(&self, place: f64) -> f64 {
        self.logarithms.at(place)
    }
}

/// A function given at evenly spaced points, with straight lines between and beyond them.
#[derive(Debug, Clone)]
struct Even {
    start: f64,
    density: f64,
    values: Vec<f64>,
}

impl Even {
    fn new(start: f64, step: f64, values: Vec<f64>) -> Self {
        Self {
            start,
            density: step.recip(),
            values,
        }
    }

    #[inline]
    fn at(&self, x: f64) -> f64 {
        let place = (x - self.start) * self.density;
        let i = (place.max(0.0) as usize).min(self.values.len() - 2);
        let (low, high) = (self.values[i], self.values[i + 1]);
        low + (high - low) * (place - i as f64)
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
    fn places_and_logarithms_are_opposites() {
        let levers: Vec<f64> = (0..=100)
            .map(|i| 0.5 + (i as f64 * 0.1).sin().abs())
            .collect();
        let leverage = Leverage::new(-1.0, 0.02, &levers);
        for x in [-1.5, -0.99, -0.3, 0.0, 0.41, 1.0, 1.7] {
            let back = leverage.from(leverage.place(x));
            assert!((back - x).abs() < 1e-3, "{x} {back}");
        }
        assert!((leverage.at(0.0) - levers[50]).abs() < 0.03);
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
