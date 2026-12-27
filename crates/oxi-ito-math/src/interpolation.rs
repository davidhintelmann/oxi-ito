// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: the natural spline and Hyman filter in
// ql/math/interpolations/cubicinterpolation.hpp
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2001, 2002, 2003 Nicolas Di Césaré
// Copyright (C) 2004, 2008, 2009, 2011 Ferdinando Ametrano
// Copyright (C) 2009 Sylvain Bertrand
// Copyright (C) 2013 Peter Caspers
// Copyright (C) 2016 Nicholas Bertocchi
// The rest is an independent implementation.

use std::fmt;
use std::str::FromStr;

use crate::Real;

/// Interpolation nodes are unusable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterpolationError {
    /// Fewer than two nodes, or a different number of times and values.
    Shape,
    /// Times are not finite and strictly increasing.
    Order,
    /// A value is not positive and finite, so it has no logarithm.
    Value,
    /// Zero rates need a first node at time 0 with value 1.
    Origin,
}

impl fmt::Display for InterpolationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Shape => "need at least two nodes and one value per time",
            Self::Order => "times must be finite and strictly increasing",
            Self::Value => "values must be positive and finite",
            Self::Origin => "zero rates need a first node at time 0 with value 1",
        })
    }
}

impl std::error::Error for InterpolationError {}

/// How discount factors are filled in between nodes.
///
/// Written as `flat_forward`, `linear_zero` or `monotone_cubic`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Interpolation {
    /// Constant forward rates between nodes, the same as straight lines through
    /// the logarithms of discount factors. Each quote moves only nearby rates.
    #[default]
    FlatForward,
    /// Straight lines through continuously compounded zero rates. Forward rates
    /// jump at nodes.
    LinearZero,
    /// A natural cubic spline through the logarithms of discount factors, with
    /// Hyman's filter to keep them monotone. Forward rates are continuous, but
    /// each quote moves the whole curve a little.
    MonotoneCubic,
}

impl Interpolation {
    /// Whether the curve up to a node is independent of later nodes.
    pub fn is_local(self) -> bool {
        self != Self::MonotoneCubic
    }
}

impl fmt::Display for Interpolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::FlatForward => "flat_forward",
            Self::LinearZero => "linear_zero",
            Self::MonotoneCubic => "monotone_cubic",
        })
    }
}

/// A name is not one of the interpolations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownInterpolation(String);

impl fmt::Display for UnknownInterpolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "unknown interpolation {:?}; use flat_forward, linear_zero or monotone_cubic",
            self.0
        )
    }
}

impl std::error::Error for UnknownInterpolation {}

impl FromStr for Interpolation {
    type Err = UnknownInterpolation;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        [Self::FlatForward, Self::LinearZero, Self::MonotoneCubic]
            .into_iter()
            .find(|i| i.to_string() == text)
            .ok_or_else(|| UnknownInterpolation(text.to_owned()))
    }
}

/// Positive values, such as discount factors, interpolated between nodes.
///
/// After the last node the last slope of the logarithm continues.
#[derive(Debug, Clone, PartialEq)]
pub struct Nodes<T> {
    kind: Interpolation,
    times: Vec<f64>,
    logs: Vec<T>,
    /// Slope of the logarithm at each node; used by the cubic only.
    slopes: Vec<T>,
}

fn check_times(times: &[f64]) -> Result<(), InterpolationError> {
    let ordered = times.windows(2).all(|w| w[0] < w[1]);
    if ordered && times.iter().all(|t| t.is_finite()) {
        Ok(())
    } else {
        Err(InterpolationError::Order)
    }
}

impl<T: Real> Nodes<T> {
    /// Interpolates through `(times[i], values[i])`.
    pub fn new(
        kind: Interpolation,
        times: Vec<f64>,
        values: &[T],
    ) -> Result<Self, InterpolationError> {
        let positive = |v: &T| v.value() > 0.0 && v.value().is_finite();
        if !values.iter().all(positive) {
            return Err(InterpolationError::Value);
        }
        Self::from_logs(kind, times, values.iter().map(|v| v.ln()).collect())
    }

    /// Interpolates through nodes given by the logarithms of their values.
    pub fn from_logs(
        kind: Interpolation,
        times: Vec<f64>,
        logs: Vec<T>,
    ) -> Result<Self, InterpolationError> {
        if times.len() < 2 || times.len() != logs.len() {
            return Err(InterpolationError::Shape);
        }
        check_times(&times)?;
        if kind == Interpolation::LinearZero && (times[0] != 0.0 || logs[0].value() != 0.0) {
            return Err(InterpolationError::Origin);
        }
        let slopes = match kind {
            Interpolation::MonotoneCubic => monotone_slopes(&times, &logs),
            _ => Vec::new(),
        };
        Ok(Self {
            kind,
            times,
            logs,
            slopes,
        })
    }

    /// Starts from a value of 1 at time 0, to be extended with
    /// [`push_log`](Self::push_log).
    ///
    /// Needs an interpolation that [is local](Interpolation::is_local); others
    /// become [`Interpolation::FlatForward`].
    pub fn start(kind: Interpolation) -> Self {
        Self {
            kind: if kind.is_local() {
                kind
            } else {
                Interpolation::FlatForward
            },
            times: vec![0.0],
            logs: vec![T::from(0.0)],
            slopes: Vec::new(),
        }
    }

    /// Adds a node after the last one, given the logarithm of its value.
    pub fn push_log(&mut self, time: f64, log: T) -> Result<(), InterpolationError> {
        if !time.is_finite() || self.times.last().is_some_and(|&last| time <= last) {
            return Err(InterpolationError::Order);
        }
        self.times.push(time);
        self.logs.push(log);
        if self.kind == Interpolation::MonotoneCubic {
            self.slopes = monotone_slopes(&self.times, &self.logs);
        }
        Ok(())
    }

    /// Replaces the logarithm of the last node's value.
    pub fn set_last_log(&mut self, log: T) {
        if let Some(last) = self.logs.last_mut() {
            *last = log;
        }
        if self.kind == Interpolation::MonotoneCubic {
            self.slopes = monotone_slopes(&self.times, &self.logs);
        }
    }

    /// How values are filled in between nodes.
    pub fn kind(&self) -> Interpolation {
        self.kind
    }

    /// Logarithms of the node values.
    pub fn logs(&self) -> &[T] {
        &self.logs
    }

    /// Node times.
    pub fn times(&self) -> &[f64] {
        &self.times
    }

    /// Interpolated value at `t`.
    #[inline]
    pub fn value(&self, t: f64) -> T {
        self.log_value(t).exp()
    }

    /// Logarithm of the interpolated value at `t`.
    #[inline]
    pub fn log_value(&self, t: f64) -> T {
        if self.kind != Interpolation::FlatForward {
            return self.curved(t);
        }
        if self.times.len() == 1 {
            return self.logs[0];
        }
        self.straight(self.segment(t), t)
    }

    /// First node after `t`, kept inside the available segments.
    #[inline]
    fn segment(&self, t: f64) -> usize {
        let after = self.times.partition_point(|&x| x <= t);
        after.clamp(1, self.times.len() - 1)
    }

    #[inline]
    fn straight(&self, hi: usize, t: f64) -> T {
        let lo = hi - 1;
        let weight = (t - self.times[lo]) / (self.times[hi] - self.times[lo]);
        self.logs[lo] * (1.0 - weight) + self.logs[hi] * weight
    }

    /// Kept out of line so that flat forwards, the usual case, stay fast.
    #[cold]
    #[inline(never)]
    fn curved(&self, t: f64) -> T {
        if self.times.len() == 1 {
            return self.logs[0];
        }
        let hi = self.segment(t);
        let lo = hi - 1;
        let (start, end) = (self.times[lo], self.times[hi]);
        let width = end - start;
        if self.kind == Interpolation::LinearZero {
            // The zero rate is constant up to the first node after time 0.
            if lo == 0 {
                return self.straight(hi, t);
            }
            let (from, to) = (self.logs[lo] / start, self.logs[hi] / end);
            let slope = (to - from) / width;
            return if t > end {
                self.logs[hi] + (to + slope * end) * (t - end)
            } else {
                (from + slope * (t - start)) * t
            };
        }
        if t > end {
            return self.logs[hi] + self.slopes[hi] * (t - end);
        }
        let x = t - start;
        let secant = (self.logs[hi] - self.logs[lo]) / width;
        let (a, b) = (self.slopes[lo], self.slopes[hi]);
        let square = (secant * 3.0 - b - a * 2.0) / width;
        let cube = (a + b - secant * 2.0) / (width * width);
        self.logs[lo] + (a + (square + cube * x) * x) * x
    }
}

/// `x` cut to the range from -`limit` to `limit`, or 0 if its sign differs from
/// that of `direction`.
fn limited<T: Real>(x: T, direction: T, limit: T) -> T {
    if x.value() * direction.value() <= 0.0 {
        return T::from(0.0);
    }
    if x.value().abs() <= limit.value() {
        x
    } else if x.value() > 0.0 {
        limit
    } else {
        -limit
    }
}

fn abs<T: Real>(x: T) -> T {
    if x.value() < 0.0 { -x } else { x }
}

fn min<T: Real>(a: T, b: T) -> T {
    if b.value() < a.value() { b } else { a }
}

fn max<T: Real>(a: T, b: T) -> T {
    if b.value() > a.value() { b } else { a }
}

/// Slopes of a natural cubic spline, limited so that the curve stays monotone
/// wherever the nodes are.
///
/// J. M. Hyman, "Accurate monotonicity preserving cubic interpolation", 1983,
/// with the extension by Dougherty, Edelman and Hyman, 1989.
fn monotone_slopes<T: Real>(times: &[f64], values: &[T]) -> Vec<T> {
    let last = times.len() - 1;
    let width: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).collect();
    let secant: Vec<T> = (0..last)
        .map(|i| (values[i + 1] - values[i]) / width[i])
        .collect();

    // Tridiagonal equations for the slopes, solved by elimination. Only the
    // right-hand side depends on the values.
    let mut upper = vec![0.0; last + 1];
    let mut slopes = Vec::with_capacity(last + 1);
    upper[0] = 0.5;
    slopes.push(secant[0] * 1.5);
    for i in 1..=last {
        let (low, mid, high, right) = if i < last {
            let (before, after) = (width[i - 1], width[i]);
            let right = secant[i - 1] * (3.0 * after) + secant[i] * (3.0 * before);
            (after, 2.0 * (before + after), before, right)
        } else {
            (1.0, 2.0, 0.0, secant[last - 1] * 3.0)
        };
        let pivot = mid - low * upper[i - 1];
        upper[i] = high / pivot;
        let above = slopes[i - 1];
        slopes.push((right - above * low) / pivot);
    }
    for i in (0..last).rev() {
        let below = slopes[i + 1];
        slopes[i] = slopes[i] - below * upper[i];
    }

    slopes[0] = limited(slopes[0], secant[0], abs(secant[0]) * 3.0);
    slopes[last] = limited(slopes[last], secant[last - 1], abs(secant[last - 1]) * 3.0);
    let same_sign = |a: T, b: T| a.value() * b.value() > 0.0;
    for i in 1..last {
        let (before, after) = (width[i - 1], width[i]);
        let (left, right) = (secant[i - 1], secant[i]);
        let middle = (left * after + right * before) / (before + after);
        let mut limit = min(min(abs(left), abs(right)), abs(middle)) * 3.0;
        if i > 1 {
            let bend = left - secant[i - 2];
            if same_sign(bend, right - left) {
                let far = width[i - 2];
                let edge = (left * (2.0 * before + far) - secant[i - 2] * before) / (far + before);
                if same_sign(middle, edge) && same_sign(middle, bend) {
                    limit = max(limit, min(abs(middle), abs(edge)) * 1.5);
                }
            }
        }
        if i + 1 < last {
            let bend = right - left;
            if same_sign(bend, secant[i + 1] - right) {
                let far = width[i + 1];
                let edge = (right * (2.0 * after + far) - secant[i + 1] * after) / (after + far);
                if same_sign(middle, edge) && same_sign(-middle, bend) {
                    limit = max(limit, min(abs(middle), abs(edge)) * 1.5);
                }
            }
        }
        slopes[i] = limited(slopes[i], middle, limit);
    }
    slopes
}

#[cfg(test)]
mod tests {
    use super::*;
    use Interpolation::{FlatForward, LinearZero, MonotoneCubic};

    #[test]
    fn every_kind_passes_through_nodes_and_extends_smoothly() {
        let times = vec![0.0, 1.0, 3.0, 4.0];
        let values = [1.0, 0.95, 0.80, 0.79];
        for kind in [FlatForward, LinearZero, MonotoneCubic] {
            let curve = Nodes::new(kind, times.clone(), &values).unwrap();
            for (&t, v) in times.iter().zip(values) {
                assert!((curve.value(t) - v).abs() < 1e-15, "{kind} at {t}");
            }
            let slope = |a: f64, b: f64| (curve.log_value(b) - curve.log_value(a)) / (b - a);
            assert!((slope(4.0 - 1e-6, 4.0) - slope(4.0, 9.0)).abs() < 1e-6);
            assert!((slope(4.0, 5.0) - slope(8.0, 9.0)).abs() < 1e-13);
        }
    }

    #[test]
    fn kinds_keep_their_promises() {
        let build = |kind| Nodes::new(kind, vec![0.0, 1.0, 3.0], &[1.0, 0.95, 0.80]).unwrap();
        let flat = build(FlatForward);
        let forward = |a: f64, b: f64| (flat.log_value(a) - flat.log_value(b)) / (b - a);
        assert!((forward(1.1, 1.2) - forward(2.7, 3.9)).abs() < 1e-14);
        let linear = build(LinearZero);
        let zero = |t: f64| -linear.log_value(t) / t;
        assert!((zero(2.0) - f64::midpoint(zero(1.0), zero(3.0))).abs() < 1e-15);
        assert!((zero(0.1) - zero(1.0)).abs() < 1e-15);
    }

    #[test]
    fn the_cubic_stays_monotone() {
        // A step, which an unfiltered spline would overshoot.
        let logs = vec![0.0, -0.01, -0.02, -1.0, -1.01, -1.02];
        let times = (0..6).map(f64::from).collect();
        let curve = Nodes::from_logs(MonotoneCubic, times, logs).unwrap();
        let points: Vec<f64> = (0..=500)
            .map(|i| curve.value(f64::from(i) / 100.0))
            .collect();
        assert!(points.windows(2).all(|w| w[1] <= w[0]));
    }

    #[test]
    fn rejects_bad_nodes() {
        let build = |t: &[f64], v: &[f64]| Nodes::new(LinearZero, t.to_vec(), v).unwrap_err();
        assert_eq!(build(&[0.0], &[1.0]), InterpolationError::Shape);
        assert_eq!(build(&[0.0, 0.0], &[1.0, 1.0]), InterpolationError::Order);
        assert_eq!(
            build(&[0.0, f64::NAN], &[1.0, 1.0]),
            InterpolationError::Order
        );
        assert_eq!(build(&[0.0, 1.0], &[1.0, 0.0]), InterpolationError::Value);
        assert_eq!(build(&[1.0, 2.0], &[1.0, 0.9]), InterpolationError::Origin);
        for kind in [FlatForward, LinearZero, MonotoneCubic] {
            assert_eq!(kind.to_string().parse(), Ok(kind));
        }
        assert!("cubic".parse::<Interpolation>().is_err());
    }
}
