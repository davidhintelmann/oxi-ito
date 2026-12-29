// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation of the natural cubic spline, by elimination on
// its tridiagonal system.

use crate::Real;

/// A curve through given points: straight lines, or a natural cubic spline.
///
/// Both the positions and the heights of the points can carry derivatives.
/// Outside the points the curve is flat, or levels off gradually after
/// [`with_tails`](Self::with_tails).
///
/// ```
/// let points = vec![0.0, 1.0, 2.0];
/// let curve = oxi_ito_math::Spline::cubic(points, vec![0.0, 1.0, 0.0]);
/// assert_eq!(curve.value(0.5), 0.6875);
/// assert_eq!(curve.value(9.0), 0.0);
/// ```
#[derive(Debug, Clone)]
pub struct Spline<T> {
    x: Vec<T>,
    y: Vec<T>,
    /// Second derivatives at the points, or nothing for straight lines.
    bend: Vec<T>,
    tails: Option<Reach>,
}

/// How far the slope at an end of a [`Spline`] goes on: the distance, by the logarithm of
/// the position, over which it fades by a factor of $e$.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reach {
    /// The height at the end times a number.
    Height(f64),
    /// The square root of the height at the end times a number.
    Root(f64),
}

impl<T: Real> Spline<T> {
    /// Straight lines between points, which must be in increasing order.
    ///
    /// # Panics
    ///
    /// If there are no points, or not one height for each.
    pub fn linear(x: Vec<T>, y: Vec<T>) -> Self {
        assert!(!x.is_empty() && x.len() == y.len(), "one height per point");
        Self {
            x,
            y,
            bend: Vec::new(),
            tails: None,
        }
    }

    /// The natural cubic spline, which has no curvature at its ends.
    ///
    /// # Panics
    ///
    /// As [`linear`](Self::linear).
    pub fn cubic(x: Vec<T>, y: Vec<T>) -> Self {
        let mut curve = Self::linear(x, y);
        let (x, y) = (&curve.x, &curve.y);
        let n = x.len();
        if n < 3 {
            return curve;
        }
        let zero = T::from(0.0);
        // Eliminate downwards, keeping `bend[i] = right[i] - above[i] * bend[i + 1]`.
        let mut above = vec![zero; n];
        let mut right = vec![zero; n];
        for i in 1..n - 1 {
            let (before, after) = (x[i] - x[i - 1], x[i + 1] - x[i]);
            let turn = (y[i + 1] - y[i]) / after - (y[i] - y[i - 1]) / before;
            let pivot = (before + after) * 2.0 - before * above[i - 1];
            above[i] = after / pivot;
            right[i] = (turn * 6.0 - before * right[i - 1]) / pivot;
        }
        for i in (1..n - 1).rev() {
            right[i] = right[i] - above[i] * right[i + 1];
        }
        curve.bend = right;
        curve
    }

    /// Lets the curve level off beyond its ends instead of stopping abruptly.
    ///
    /// The slope with respect to the logarithm of the position goes on from each end
    /// and fades exponentially. The distance is shortened where the curve would
    /// otherwise more than double or halve. Positions and heights must be above zero.
    pub fn with_tails(mut self, reach: Reach) -> Self {
        self.tails = Some(reach);
        self
    }

    fn beyond(&self, end: usize, x: T) -> T {
        let height = self.y[end];
        let Some(reach) = self.tails.filter(|_| self.x.len() > 1) else {
            return height;
        };
        let mut reach = match reach {
            Reach::Height(scale) => height * scale,
            Reach::Root(scale) => (height * scale).sqrt(),
        };
        if reach.value() <= 0.0 {
            return height;
        }
        let (inner, outwards) = if end > 0 { (end - 1, 1.0) } else { (1, -1.0) };
        let width = self.x[end] - self.x[inner];
        let mut slope = (self.y[end] - self.y[inner]) / width;
        if let Some(&bend) = self.bend.get(inner) {
            slope += width * bend / 6.0;
        }
        let slope = slope * self.x[end] * outwards;
        let most = if slope.value() < 0.0 { -0.5 } else { 1.0 };
        if (slope * reach).value().abs() > (height * most).value().abs() {
            reach = height * most / slope;
        }
        let away = (x / self.x[end]).ln() * outwards;
        height + slope * reach * (-(-away / reach).exp() + 1.0)
    }

    /// Height at `x`.
    pub fn value(&self, x: T) -> T {
        let after = self.x.partition_point(|p| p.value() <= x.value());
        if after == 0 {
            return self.beyond(0, x);
        }
        if after == self.x.len() {
            return self.beyond(after - 1, x);
        }
        let before = after - 1;
        let width = self.x[after] - self.x[before];
        let share = (x - self.x[before]) / width;
        let rest = -share + 1.0;
        let line = self.y[before] * rest + self.y[after] * share;
        if self.bend.is_empty() {
            return line;
        }
        let (a, b) = (
            (rest * rest * rest - rest) * self.bend[before],
            (share * share * share - share) * self.bend[after],
        );
        line + (a + b) * width * width / 6.0
    }

    /// Positions of the points.
    pub fn points(&self) -> &[T] {
        &self.x
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Dual;

    #[test]
    fn tails_level_off_smoothly() {
        let (x, y) = (vec![80.0, 100.0, 120.0], vec![0.11, 0.08, 0.07]);
        for make in [Spline::linear, Spline::cubic] {
            let curve = make(x.clone(), y.clone()).with_tails(Reach::Height(3.0));
            for end in [80.0, 120.0] {
                let slope = |a: f64, b: f64| (curve.value(b) - curve.value(a)) / (b - a);
                let (before, after) = (slope(end - 1e-4, end), slope(end, end + 1e-4));
                assert!((before - after).abs() < 1e-6, "{before} {after}");
            }
            assert!(curve.value(60.0) > curve.value(70.0) && curve.value(1e-9) < 0.22 + 1e-12);
            assert!(curve.value(1e9) >= 0.035);
        }
        // One point says nothing about slopes.
        let single = Spline::linear(vec![1.0], vec![0.2]).with_tails(Reach::Height(3.0));
        assert_eq!(single.value(5.0), 0.2);
    }

    #[test]
    fn derivatives_match_differences() {
        let (x, y) = ([0.0, 1.0, 2.5, 3.0], [1.0, 3.0, 2.0, 2.5]);
        let make = |i: usize, h: f64, at: f64, kind: usize| {
            let (mut x, mut y, mut at) = (x.to_vec(), y.to_vec(), at);
            match i {
                0..4 => x[i] += h,
                4..8 => y[i - 4] += h,
                _ => at += h,
            }
            [Spline::linear, Spline::cubic][kind](x, y).value(at)
        };
        for at in [-1.0, 0.3, 1.7, 2.9, 4.0] {
            for kind in 0..2 {
                for i in 0..9 {
                    let lift = |j: usize, v: f64| Dual::<1>::new(v, [f64::from(u8::from(i == j))]);
                    let xs = (0..4).map(|j| lift(j, x[j])).collect();
                    let ys = (0..4).map(|j| lift(j + 4, y[j])).collect();
                    let curve = [Spline::linear, Spline::cubic][kind](xs, ys);
                    let value = curve.value(lift(8, at));
                    assert_eq!(value.value(), make(i, 0.0, at, kind));
                    let slope = (make(i, 1e-5, at, kind) - make(i, -1e-5, at, kind)) / 2e-5;
                    assert!((value.derivative(0) - slope).abs() < 1e-8);
                }
            }
        }
    }
}
