// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, derived from the reflection principle for Brownian
// motion with drift: J. M. Harrison, "Brownian Motion and Stochastic Flow
// Systems" (1985), chapter 1, and for two barriers N. Kunitomo and M. Ikeda,
// "Pricing options with curved boundaries" (1992), with flat boundaries.

use std::sync::LazyLock;

use oxi_ito_math::{Real, gauss_legendre};

/// The logarithm of a price, moving from zero over one unit of time between levels
/// that may absorb it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Walk<T> {
    /// Logarithm of the forward over the spot price.
    pub(crate) carry: T,
    /// Standard deviation at the end.
    pub(crate) deviation: T,
    /// Level below the start, so negative.
    pub(crate) lower: Option<T>,
    /// Level above the start.
    pub(crate) upper: Option<T>,
}

/// Which level is touched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edge {
    Lower,
    Upper,
}

/// `exp(a) * N(b)`, for products that stay moderate even if `exp(a)` overflows.
pub(crate) fn weighted_cdf<T: Real>(a: T, b: T) -> T {
    if a.value() < 300.0 || b.value() > -5.0 {
        return a.exp() * b.normal_cdf();
    }
    // The tail of the normal distribution is its density over a continued fraction.
    let x = -b;
    let mut fraction = x;
    for k in (1..40).rev() {
        fraction = x + T::from(f64::from(k)) / fraction;
    }
    (a - x * x * 0.5).exp() / fraction * (0.5 * std::f64::consts::FRAC_1_PI).sqrt()
}

/// Points for integrals over time, on 0 to 1, closest together at the start.
fn time_points() -> &'static [(f64, f64)] {
    static POINTS: LazyLock<Vec<(f64, f64)>> = LazyLock::new(|| {
        let place = |(x, w): (f64, f64)| {
            let x = 0.5 * (x + 1.0);
            (x * x * x * x, 2.0 * w * (x * x * x))
        };
        gauss_legendre(80).into_iter().map(place).collect()
    });
    &POINTS
}

/// Most images on each side. Only levels less than a thousandth of the deviation
/// apart would need more.
const MOST_IMAGES: f64 = 2e4;

impl<T: Real> Walk<T> {
    /// Whether nothing is random, so that the price moves straight to its end.
    fn is_certain(&self) -> bool {
        self.deviation.value() < 1e-12
    }

    /// Whether a level is touched at the start.
    pub(crate) fn starts_outside(&self) -> bool {
        self.lower.is_some_and(|l| l.value() >= 0.0) || self.upper.is_some_and(|u| u.value() <= 0.0)
    }

    /// Images of the start that together keep the density at zero on the levels, as
    /// shifts with their signs.
    fn images(&self, mut add: impl FnMut(T, f64)) {
        match (self.lower, self.upper) {
            (None, None) => add(0.0.into(), 1.0),
            (Some(level), None) | (None, Some(level)) => {
                add(0.0.into(), 1.0);
                add(level * 2.0, -1.0);
            }
            (Some(lower), Some(upper)) => {
                let width = upper - lower;
                let reach = 9.0 * self.deviation.value() / width.value();
                let most = (0.5 * reach + 1.0).ceil().min(MOST_IMAGES) as i32;
                for n in -most..=most {
                    let shift = width * f64::from(2 * n);
                    add(shift, 1.0);
                    add(shift + lower * 2.0, -1.0);
                }
            }
        }
    }

    /// Probability that no level is touched and that the walk ends between two
    /// values. With `in_shares`, each end is weighted by the price there over the
    /// start.
    ///
    /// The values must not lie beyond the levels, and `None` needs a side without
    /// a level.
    pub(crate) fn survival(&self, from: Option<T>, to: Option<T>, in_shares: bool) -> T {
        let zero = T::from(0.0);
        if self.starts_outside()
            || matches!((from, to), (Some(a), Some(b)) if a.value() >= b.value())
        {
            return zero;
        }
        let scale = if in_shares {
            self.carry.exp()
        } else {
            1.0.into()
        };
        if self.is_certain() {
            let end = self.carry.value();
            // Levels absorb, but the ends of a payoff do not.
            let absorbed = self.lower.is_some_and(|l| end <= l.value())
                || self.upper.is_some_and(|u| end >= u.value());
            let inside = from.is_none_or(|a| end > a.value()) && to.is_none_or(|b| end < b.value());
            return if inside && !absorbed { scale } else { zero };
        }
        let s = self.deviation;
        if let (Some(lower), Some(upper)) = (self.lower, self.upper)
            && s.value() > 13.0 * (upper - lower).value()
        {
            // Below the smallest number a computer holds.
            return zero;
        }
        let variance = s * s;
        let half = variance * if in_shares { 0.5 } else { -0.5 };
        let drift = self.carry + half;
        let pull = drift / variance;
        let mut total = zero;
        self.images(|shift, sign| {
            let weight = pull * shift;
            let mean = shift + drift;
            let low = from.map(|a| (a - mean) / s);
            let high = to.map(|b| (b - mean) / s);
            // Work in the tail where the probabilities are small.
            let part = match (low, high) {
                (None, None) => weight.exp(),
                (Some(a), None) => weighted_cdf(weight, -a),
                (None, Some(b)) => weighted_cdf(weight, b),
                (Some(a), Some(b)) if a.value() + b.value() > 0.0 => {
                    weighted_cdf(weight, -a) - weighted_cdf(weight, -b)
                }
                (Some(a), Some(b)) => weighted_cdf(weight, b) - weighted_cdf(weight, a),
            };
            total += part * sign;
        });
        total * scale
    }

    /// Value of one unit paid when a level is touched before the other level and
    /// before the end, if a unit at the end is worth `exp(-interest)`.
    ///
    /// The walk must start between the levels.
    pub(crate) fn touch(&self, edge: Edge, interest: T) -> T {
        let zero = T::from(0.0);
        let level = match edge {
            Edge::Lower => self.lower,
            Edge::Upper => self.upper,
        };
        let Some(level) = level else {
            return zero;
        };
        if self.is_certain() {
            let share = level / self.carry;
            return if share.value() > 0.0 && share.value() <= 1.0 {
                (-interest * share).exp()
            } else {
                zero
            };
        }
        let s = self.deviation;
        // Distance and drift towards the level, and the way to the other level and
        // back, in deviations.
        let sign = if edge == Edge::Lower { -1.0 } else { 1.0 };
        let distance = level * sign / s;
        let drift = (self.carry / s - s * 0.5) * sign;
        let round = match (self.lower, self.upper) {
            (Some(l), Some(u)) => Some((u - l) * 2.0 / s),
            _ => None,
        };
        let square = drift * drift + interest * 2.0;
        if square.value() > 1e-4 {
            return first_passage(distance, drift, round, square.sqrt());
        }
        // Interest rates are too negative for that formula. Integrate by parts
        // instead: the probability of a touch so far, times the interest.
        let mut total = (-interest).exp() * first_passage(distance, drift, round, drift);
        for &(time, weight) in time_points() {
            let root = time.sqrt();
            let drift = drift * root;
            let touched = first_passage(distance / root, drift, round.map(|r| r / root), drift);
            total += (-interest * time).exp() * touched * interest * weight;
        }
        total
    }
}

/// Expectation of `exp(-k t)` over first touches at times `t` up to 1, where `rate`
/// is the square root of `drift^2 + 2 k`.
fn first_passage<T: Real>(distance: T, drift: T, round: Option<T>, rate: T) -> T {
    let tilt = drift * distance;
    let image =
        |z: T| weighted_cdf(tilt - rate * z, rate - z) + weighted_cdf(tilt + rate * z, -rate - z);
    let mut total = image(distance);
    if let Some(round) = round {
        let reach = (rate.value().abs() + 9.0 + distance.value()) / round.value();
        for n in 1..=(reach + 1.0).ceil().min(MOST_IMAGES) as i32 {
            let shift = round * f64::from(n);
            total += image(shift + distance) - image(shift - distance);
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Chances found by stepping the density on a fine grid would be slow, so these
    /// compare with the eigenfunctions of the interval, which converge where
    /// images do not and the other way round.
    fn by_sines(walk: &Walk<f64>, interest: f64) -> (f64, [f64; 2]) {
        use std::f64::consts::PI;
        let (l, u) = (walk.lower.unwrap(), walk.upper.unwrap());
        let (w, x, s) = (u - l, -l, walk.deviation);
        let m = walk.carry - 0.5 * s * s;
        let pull = m / (s * s);
        let mut alive = 0.0;
        // Touches at any time, less those after the end.
        let square = pull * pull + 2.0 * interest / (s * s);
        let ratio = |a: f64, b: f64| {
            if square > 0.0 {
                (a * square.sqrt()).sinh() / (b * square.sqrt()).sinh()
            } else {
                (a * (-square).sqrt()).sin() / (b * (-square).sqrt()).sin()
            }
        };
        let mut low = (pull * l).exp() * ratio(w - x, w);
        let mut high = (pull * u).exp() * ratio(x, w);
        for k in 1..400 {
            let a = f64::from(k) * PI / w;
            let decay = 0.5 * s * s * (a * a + pull * pull);
            let sine = (a * x).sin() * 2.0 / w;
            let side = if k % 2 == 0 { -1.0 } else { 1.0 };
            let kept = (-decay).exp();
            // Integral of the k-th term over the interval.
            let whole = a * ((pull * l).exp() + side * (pull * u).exp()) / (a * a + pull * pull);
            alive += sine * kept * whole;
            let late = sine * kept * (-interest).exp() * 0.5 * s * s * a / (decay + interest);
            low -= (pull * l).exp() * late;
            high -= (pull * u).exp() * side * late;
        }
        (alive, [low, high])
    }

    proptest! {
        #[test]
        fn two_levels_match_an_independent_series(
            lower in -1.0f64..-0.05, upper in 0.05f64..1.0, deviation in 0.15f64..1.0,
            carry in -0.2f64..0.2, interest in -0.1f64..0.2,
        ) {
            let walk = Walk { carry, deviation, lower: Some(lower), upper: Some(upper) };
            // The series divides by this sine if rates are negative enough.
            let square = (carry / deviation - 0.5 * deviation).powi(2) + 2.0 * interest;
            let angle = (upper - lower) / deviation * (-square).max(0.0).sqrt();
            prop_assume!(square >= 0.0 || angle.sin().abs() > 0.05);
            let (alive, [low, high]) = by_sines(&walk, interest);
            // The sines grow without limit where a rate is too negative.
            prop_assume!(low.is_finite() && high.is_finite() && low.abs() < 2.0 && high.abs() < 2.0);
            let ours = walk.survival(Some(lower), Some(upper), false);
            prop_assert!((ours - alive).abs() < 1e-12, "{} is not {}", ours, alive);
            let ours = [Edge::Lower, Edge::Upper].map(|e| walk.touch(e, interest));
            prop_assert!((ours[0] - low).abs() < 1e-11, "{} is not {}", ours[0], low);
            prop_assert!((ours[1] - high).abs() < 1e-11, "{} is not {}", ours[1], high);
        }

        /// Whatever happens, exactly one of the outcomes does.
        #[test]
        fn outcomes_add_up(
            lower in prop::option::of(-1.0f64..-0.001), upper in prop::option::of(0.001f64..1.0),
            deviation in 0.0005f64..3.0, carry in -0.5f64..0.5,
        ) {
            let walk = Walk { carry, deviation, lower, upper };
            let total = walk.survival(lower, upper, false)
                + walk.touch(Edge::Lower, 0.0) + walk.touch(Edge::Upper, 0.0);
            prop_assert!((total - 1.0).abs() < 1e-11, "{}", total);
        }
    }
}
