// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation of forward-mode automatic differentiation.

use crate::{exp, ln};
use std::fmt::Debug;
use std::ops::{Add, AddAssign, Div, Mul, MulAssign, Neg, Sub};

/// A number that pricing code can compute with.
pub trait Real:
    Copy
    + Debug
    + Send
    + Sync
    + From<f64>
    + Neg<Output = Self>
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Div<Output = Self>
    + Add<f64, Output = Self>
    + Sub<f64, Output = Self>
    + Mul<f64, Output = Self>
    + Div<f64, Output = Self>
    + AddAssign
    + MulAssign
    + 'static
{
    /// The number without its derivatives.
    fn value(self) -> f64;
    /// Exponential.
    fn exp(self) -> Self;
    /// Natural logarithm.
    fn ln(self) -> Self;
    /// Square root.
    fn sqrt(self) -> Self;
    /// Probability that a standard normal variable is below this number.
    fn normal_cdf(self) -> Self;
}

impl Real for f64 {
    fn value(self) -> f64 {
        self
    }
    fn exp(self) -> Self {
        crate::exp(self)
    }
    fn ln(self) -> Self {
        crate::ln(self)
    }
    fn sqrt(self) -> Self {
        f64::sqrt(self)
    }
    fn normal_cdf(self) -> Self {
        crate::normal_cdf(self)
    }
}

/// A value with its derivatives in `N` directions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dual<const N: usize> {
    value: f64,
    slope: [f64; N],
}

impl<const N: usize> Dual<N> {
    /// A value with the given derivatives.
    pub fn new(value: f64, slope: [f64; N]) -> Self {
        Self { value, slope }
    }

    /// An independent variable: derivative 1 in `direction`, 0 elsewhere.
    ///
    /// A direction of `N` or more has no effect.
    pub fn variable(value: f64, direction: usize) -> Self {
        Self {
            value,
            slope: std::array::from_fn(|i| f64::from(u8::from(i == direction))),
        }
    }

    /// Derivative in one direction.
    pub fn derivative(self, direction: usize) -> f64 {
        self.slope[direction]
    }

    /// Derivatives in every direction.
    pub fn slopes(self) -> [f64; N] {
        self.slope
    }

    /// Applies a function with known value and derivative.
    fn chain(self, value: f64, derivative: f64) -> Self {
        Self {
            value,
            slope: self.slope.map(|s| s * derivative),
        }
    }

    /// `a * self' + b * other'` for each direction.
    fn combine(self, other: Self, value: f64, a: f64, b: f64) -> Self {
        Self {
            value,
            slope: std::array::from_fn(|i| a * self.slope[i] + b * other.slope[i]),
        }
    }
}

impl<const N: usize> From<f64> for Dual<N> {
    fn from(value: f64) -> Self {
        Self {
            value,
            slope: [0.0; N],
        }
    }
}

impl<const N: usize> Real for Dual<N> {
    fn value(self) -> f64 {
        self.value
    }
    fn exp(self) -> Self {
        let e = exp(self.value);
        self.chain(e, e)
    }
    fn ln(self) -> Self {
        self.chain(ln(self.value), self.value.recip())
    }
    fn sqrt(self) -> Self {
        let root = self.value.sqrt();
        self.chain(root, 0.5 / root)
    }
    fn normal_cdf(self) -> Self {
        self.chain(
            crate::normal_cdf(self.value),
            crate::normal_density(self.value),
        )
    }
}

impl<const N: usize> Neg for Dual<N> {
    type Output = Self;
    fn neg(self) -> Self {
        self.chain(-self.value, -1.0)
    }
}

impl<const N: usize> Add for Dual<N> {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        self.combine(o, self.value + o.value, 1.0, 1.0)
    }
}

impl<const N: usize> Sub for Dual<N> {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        self.combine(o, self.value - o.value, 1.0, -1.0)
    }
}

impl<const N: usize> Mul for Dual<N> {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        self.combine(o, self.value * o.value, o.value, self.value)
    }
}

impl<const N: usize> Div for Dual<N> {
    type Output = Self;
    fn div(self, o: Self) -> Self {
        let q = self.value / o.value;
        self.combine(o, q, o.value.recip(), -q / o.value)
    }
}

impl<const N: usize> Add<f64> for Dual<N> {
    type Output = Self;
    fn add(self, o: f64) -> Self {
        Self {
            value: self.value + o,
            ..self
        }
    }
}

impl<const N: usize> Sub<f64> for Dual<N> {
    type Output = Self;
    fn sub(self, o: f64) -> Self {
        self + -o
    }
}

impl<const N: usize> Mul<f64> for Dual<N> {
    type Output = Self;
    fn mul(self, o: f64) -> Self {
        self.chain(self.value * o, o)
    }
}

impl<const N: usize> Div<f64> for Dual<N> {
    type Output = Self;
    fn div(self, o: f64) -> Self {
        self.chain(self.value / o, o.recip())
    }
}

impl<const N: usize> AddAssign for Dual<N> {
    fn add_assign(&mut self, o: Self) {
        *self = *self + o;
    }
}

impl<const N: usize> MulAssign for Dual<N> {
    fn mul_assign(&mut self, o: Self) {
        *self = *self * o;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn sample<T: Real>(x: T, y: T) -> T {
        let mut z = (x * y + 1.5).ln() / (y - x * 0.25) - (-x).exp() * 2.0;
        z += x / 3.0;
        z *= y - 0.5;
        z += (x - y * 0.5).normal_cdf() * (x + y).sqrt();
        z
    }

    proptest! {
        #[test]
        fn derivatives_match_differences(x in 0.1f64..3.0, y in 1.0f64..4.0) {
            let z = sample(Dual::<2>::variable(x, 0), Dual::variable(y, 1));
            prop_assert_eq!(z.value(), sample(x, y));
            let h = 1e-5;
            let dx = (sample(x + h, y) - sample(x - h, y)) / (2.0 * h);
            let dy = (sample(x, y + h) - sample(x, y - h)) / (2.0 * h);
            prop_assert!((z.derivative(0) - dx).abs() < 1e-5 * (1.0 + dx.abs()));
            prop_assert!((z.derivative(1) - dy).abs() < 1e-5 * (1.0 + dy.abs()));
        }
    }
}
