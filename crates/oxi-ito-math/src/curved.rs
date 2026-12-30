// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation of second-order automatic differentiation.

use crate::{exp, ln};
use std::ops::{Add, AddAssign, Div, Mul, MulAssign, Neg, Sub};

use crate::Real;

/// A value with its derivatives in `N` directions, and its second derivative in
/// the first of them.
///
/// ```
/// use oxi_ito_math::{Curved, Real};
///
/// let x = Curved::<2>::variable(3.0, 0);
/// let y = Curved::variable(2.0, 1);
/// let z = x * x * y;
/// assert_eq!((z.value(), z.slopes(), z.second()), (18.0, [12.0, 9.0], 4.0));
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Curved<const N: usize> {
    value: f64,
    slope: [f64; N],
    second: f64,
}

impl<const N: usize> Curved<N> {
    /// An independent variable: derivative 1 in `direction`, 0 elsewhere.
    ///
    /// A direction of `N` or more has no effect.
    pub fn variable(value: f64, direction: usize) -> Self {
        Self {
            value,
            slope: std::array::from_fn(|i| f64::from(u8::from(i == direction))),
            second: 0.0,
        }
    }

    /// Derivatives in every direction.
    pub fn slopes(self) -> [f64; N] {
        self.slope
    }

    /// Second derivative in the first direction.
    pub fn second(self) -> f64 {
        self.second
    }

    fn first(self) -> f64 {
        self.slope.first().copied().unwrap_or(0.0)
    }

    /// Applies a function with known value and first two derivatives.
    #[inline]
    fn chain(self, value: f64, once: f64, twice: f64) -> Self {
        Self {
            value,
            slope: self.slope.map(|s| s * once),
            second: self.second * once + self.first() * self.first() * twice,
        }
    }

    #[inline]
    fn scale(self, factor: f64) -> Self {
        Self {
            value: self.value * factor,
            slope: self.slope.map(|s| s * factor),
            second: self.second * factor,
        }
    }
}

impl<const N: usize> From<f64> for Curved<N> {
    fn from(value: f64) -> Self {
        Self {
            value,
            slope: [0.0; N],
            second: 0.0,
        }
    }
}

impl<const N: usize> Real for Curved<N> {
    fn value(self) -> f64 {
        self.value
    }
    fn exp(self) -> Self {
        let e = exp(self.value);
        self.chain(e, e, e)
    }
    fn ln(self) -> Self {
        let r = self.value.recip();
        self.chain(ln(self.value), r, -r * r)
    }
    fn sqrt(self) -> Self {
        let root = self.value.sqrt();
        let once = 0.5 / root;
        self.chain(root, once, -0.5 * once / self.value)
    }
    fn normal_cdf(self) -> Self {
        let density = crate::normal_density(self.value);
        self.chain(
            crate::normal_cdf(self.value),
            density,
            -self.value * density,
        )
    }
}

impl<const N: usize> Neg for Curved<N> {
    type Output = Self;
    fn neg(self) -> Self {
        self.scale(-1.0)
    }
}

impl<const N: usize> Add for Curved<N> {
    type Output = Self;
    #[inline]
    fn add(self, o: Self) -> Self {
        Self {
            value: self.value + o.value,
            slope: std::array::from_fn(|i| self.slope[i] + o.slope[i]),
            second: self.second + o.second,
        }
    }
}

impl<const N: usize> Sub for Curved<N> {
    type Output = Self;
    #[inline]
    fn sub(self, o: Self) -> Self {
        Self {
            value: self.value - o.value,
            slope: std::array::from_fn(|i| self.slope[i] - o.slope[i]),
            second: self.second - o.second,
        }
    }
}

impl<const N: usize> Mul for Curved<N> {
    type Output = Self;
    #[inline]
    fn mul(self, o: Self) -> Self {
        Self {
            value: self.value * o.value,
            slope: std::array::from_fn(|i| self.slope[i] * o.value + self.value * o.slope[i]),
            second: self.second * o.value + 2.0 * self.first() * o.first() + self.value * o.second,
        }
    }
}

impl<const N: usize> Div for Curved<N> {
    type Output = Self;
    #[inline]
    fn div(self, o: Self) -> Self {
        let r = o.value.recip();
        let value = self.value / o.value;
        let slope: [f64; N] = std::array::from_fn(|i| (self.slope[i] - value * o.slope[i]) * r);
        let first = slope.first().copied().unwrap_or(0.0);
        Self {
            value,
            slope,
            second: (self.second - 2.0 * first * o.first() - value * o.second) * r,
        }
    }
}

impl<const N: usize> Add<f64> for Curved<N> {
    type Output = Self;
    fn add(self, o: f64) -> Self {
        Self {
            value: self.value + o,
            ..self
        }
    }
}

impl<const N: usize> Sub<f64> for Curved<N> {
    type Output = Self;
    fn sub(self, o: f64) -> Self {
        Self {
            value: self.value - o,
            ..self
        }
    }
}

impl<const N: usize> Mul<f64> for Curved<N> {
    type Output = Self;
    fn mul(self, o: f64) -> Self {
        self.scale(o)
    }
}

impl<const N: usize> Div<f64> for Curved<N> {
    type Output = Self;
    fn div(self, o: f64) -> Self {
        Self {
            value: self.value / o,
            slope: self.slope.map(|s| s / o),
            second: self.second / o,
        }
    }
}

impl<const N: usize> AddAssign for Curved<N> {
    #[inline]
    fn add_assign(&mut self, o: Self) {
        *self = *self + o;
    }
}

impl<const N: usize> MulAssign for Curved<N> {
    #[inline]
    fn mul_assign(&mut self, o: Self) {
        *self = *self * o;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Dual;
    use proptest::prelude::*;

    fn sample<T: Real>(x: T, y: T) -> T {
        let mut z = (x * y + 1.5).ln() / (y - x * 0.25) - (-x).exp() * 2.0;
        z += x / 3.0;
        z *= y - 0.5;
        z += (x - y * 0.5).normal_cdf() * (x + y).sqrt() / (x * x + 1.0);
        z
    }

    proptest! {
        #[test]
        fn matches_dual_numbers_and_their_differences(x in 0.1f64..3.0, y in 1.0f64..4.0) {
            let z = sample(Curved::<2>::variable(x, 0), Curved::variable(y, 1));
            let first = |x: f64| sample(Dual::<2>::variable(x, 0), Dual::variable(y, 1));
            prop_assert_eq!(z.value(), sample(x, y));
            for (ours, theirs) in z.slopes().into_iter().zip(first(x).slopes()) {
                prop_assert!((ours - theirs).abs() < 1e-12 * (1.0 + theirs.abs()));
            }
            let h = 1e-5;
            let twice = (first(x + h).derivative(0) - first(x - h).derivative(0)) / (2.0 * h);
            prop_assert!((z.second() - twice).abs() < 1e-5 * (1.0 + twice.abs()));
        }
    }
}
