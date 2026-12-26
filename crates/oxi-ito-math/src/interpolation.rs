// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation.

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
}

impl std::fmt::Display for InterpolationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Shape => "need at least two nodes and one value per time",
            Self::Order => "times must be finite and strictly increasing",
            Self::Value => "values must be positive and finite",
        })
    }
}

impl std::error::Error for InterpolationError {}

/// Straight lines through the logarithms of positive values.
///
/// Applied to discount factors, this gives constant forward rates between
/// nodes. Outside the nodes the nearest segment continues.
#[derive(Debug, Clone, PartialEq)]
pub struct LogLinear<T> {
    times: Vec<f64>,
    logs: Vec<T>,
}

impl<T: Real> LogLinear<T> {
    /// Builds an interpolation through `(times[i], values[i])`.
    pub fn new(times: Vec<f64>, values: &[T]) -> Result<Self, InterpolationError> {
        if times.len() < 2 || times.len() != values.len() {
            return Err(InterpolationError::Shape);
        }
        let ordered = times.windows(2).all(|w| w[0] < w[1]);
        if !ordered || times.iter().any(|t| !t.is_finite()) {
            return Err(InterpolationError::Order);
        }
        let positive = |v: &T| v.value() > 0.0 && v.value().is_finite();
        if !values.iter().all(positive) {
            return Err(InterpolationError::Value);
        }
        let logs = values.iter().map(|v| v.ln()).collect();
        Ok(Self { times, logs })
    }

    /// Starts an interpolation from one node, to be extended with
    /// [`push_log`](Self::push_log). With one node the value is constant.
    pub fn start(time: f64, value: T) -> Result<Self, InterpolationError> {
        if !time.is_finite() {
            return Err(InterpolationError::Order);
        }
        if !(value.value() > 0.0 && value.value().is_finite()) {
            return Err(InterpolationError::Value);
        }
        Ok(Self {
            times: vec![time],
            logs: vec![value.ln()],
        })
    }

    /// Adds a node after the last one, given the logarithm of its value.
    pub fn push_log(&mut self, time: f64, log: T) -> Result<(), InterpolationError> {
        if !time.is_finite() || self.times.last().is_some_and(|&last| time <= last) {
            return Err(InterpolationError::Order);
        }
        self.times.push(time);
        self.logs.push(log);
        Ok(())
    }

    /// Replaces the logarithm of the last node's value.
    pub fn set_last_log(&mut self, log: T) {
        if let Some(last) = self.logs.last_mut() {
            *last = log;
        }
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
    pub fn value(&self, t: f64) -> T {
        self.log_value(t).exp()
    }

    /// Logarithm of the interpolated value at `t`.
    pub fn log_value(&self, t: f64) -> T {
        if self.times.len() == 1 {
            return self.logs[0];
        }
        // First node after `t`, kept inside the available segments.
        let hi = self
            .times
            .partition_point(|&x| x <= t)
            .clamp(1, self.times.len() - 1);
        let lo = hi - 1;
        let weight = (t - self.times[lo]) / (self.times[hi] - self.times[lo]);
        self.logs[lo] * (1.0 - weight) + self.logs[hi] * weight
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_through_nodes_with_constant_forwards() {
        let curve = LogLinear::new(vec![0.0, 1.0, 3.0], &[1.0, 0.95, 0.80]).unwrap();
        for (t, v) in [(0.0, 1.0), (1.0, 0.95), (3.0, 0.80)] {
            assert!((curve.value(t) - v).abs() < 1e-15);
        }
        let forward = |a: f64, b: f64| (curve.log_value(a) - curve.log_value(b)) / (b - a);
        assert!((forward(1.1, 1.2) - forward(2.7, 3.9)).abs() < 1e-14);
    }

    #[test]
    fn rejects_bad_nodes() {
        let build = |t: &[f64], v: &[f64]| LogLinear::new(t.to_vec(), v).unwrap_err();
        assert_eq!(build(&[0.0], &[1.0]), InterpolationError::Shape);
        assert_eq!(build(&[0.0, 0.0], &[1.0, 1.0]), InterpolationError::Order);
        assert_eq!(
            build(&[0.0, f64::NAN], &[1.0, 1.0]),
            InterpolationError::Order
        );
        assert_eq!(build(&[0.0, 1.0], &[1.0, 0.0]), InterpolationError::Value);
    }
}
