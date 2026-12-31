// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Complex numbers, alone or with derivatives.

use std::ops::{Add, Div, Mul, Neg, Sub};

use oxi_ito_math::{atan, exp, hypot, ln, sin_cos};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Complex {
    pub(crate) re: f64,
    pub(crate) im: f64,
}

impl Complex {
    pub(crate) const ZERO: Self = Self::new(0.0, 0.0);
    const ONE: Self = Self::new(1.0, 0.0);

    pub(crate) const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    pub(crate) fn size(self) -> f64 {
        hypot(self.re, self.im)
    }

    fn scale(self, by: f64) -> Self {
        Self::new(self.re * by, self.im * by)
    }

    fn exp(self) -> Self {
        let size = exp(self.re);
        if self.im == 0.0 || size == 0.0 {
            return Self::new(size, 0.0);
        }
        let (sin, cos) = sin_cos(self.im);
        Self::new(size * cos, size * sin)
    }

    /// Principal logarithm.
    fn ln(self) -> Self {
        use std::f64::consts::{FRAC_PI_2, PI};
        let Self { re, im } = self;
        let angle = if im.abs() <= re.abs() {
            let base = atan(im / re);
            if re >= 0.0 {
                base
            } else if im >= 0.0 {
                base + PI
            } else {
                base - PI
            }
        } else {
            FRAC_PI_2.copysign(im) - atan(re / im)
        };
        Self::new(ln(self.size()), angle)
    }

    /// The root whose real part is not negative.
    fn sqrt(self) -> Self {
        if self == Self::ZERO {
            return self;
        }
        let large = (0.5 * (self.size() + self.re.abs())).sqrt();
        let small = 0.5 * self.im.abs() / large;
        let (re, im) = if self.re >= 0.0 {
            (large, small)
        } else {
            (small, large)
        };
        Self::new(re, im.copysign(self.im))
    }
}

impl Add for Complex {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
}

impl Sub for Complex {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
}

impl Neg for Complex {
    type Output = Self;
    fn neg(self) -> Self {
        Self::new(-self.re, -self.im)
    }
}

impl Mul for Complex {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
}

impl Div for Complex {
    type Output = Self;
    fn div(self, o: Self) -> Self {
        // Scaled by the larger part, so that no square overflows.
        if o.re.abs() >= o.im.abs() {
            let ratio = o.im / o.re;
            let below = o.re + o.im * ratio;
            Self::new(
                (self.re + self.im * ratio) / below,
                (self.im - self.re * ratio) / below,
            )
        } else {
            let ratio = o.re / o.im;
            let below = o.re * ratio + o.im;
            Self::new(
                (self.re * ratio + self.im) / below,
                (self.im * ratio - self.re) / below,
            )
        }
    }
}

/// A complex number with its derivatives in `N` real directions. Functions of it have to be
/// analytic.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Jet<const N: usize> {
    pub(crate) value: Complex,
    pub(crate) slope: [Complex; N],
}

impl<const N: usize> Jet<N> {
    pub(crate) fn constant(value: Complex) -> Self {
        Self {
            value,
            slope: [Complex::ZERO; N],
        }
    }

    pub(crate) fn real(value: f64) -> Self {
        Self::constant(Complex::new(value, 0.0))
    }

    /// An independent real variable.
    pub(crate) fn variable(value: f64, direction: usize) -> Self {
        let mut own = Self::real(value);
        if let Some(slope) = own.slope.get_mut(direction) {
            *slope = Complex::ONE;
        }
        own
    }

    #[inline]
    fn chain(self, value: Complex, once: Complex) -> Self {
        Self {
            value,
            slope: self.slope.map(|s| s * once),
        }
    }

    pub(crate) fn scale(self, by: f64) -> Self {
        Self {
            value: self.value.scale(by),
            slope: self.slope.map(|s| s.scale(by)),
        }
    }

    /// Adds a real number.
    pub(crate) fn plus(mut self, x: f64) -> Self {
        self.value.re += x;
        self
    }

    pub(crate) fn exp(self) -> Self {
        let e = self.value.exp();
        self.chain(e, e)
    }

    pub(crate) fn ln(self) -> Self {
        self.chain(self.value.ln(), Complex::ONE / self.value)
    }

    pub(crate) fn sqrt(self) -> Self {
        let root = self.value.sqrt();
        self.chain(root, Complex::new(0.5, 0.0) / root)
    }

    /// `(1 - exp(-x)) / x`, which is 1 at zero.
    pub(crate) fn fading(self) -> Self {
        if self.value.size() < 0.5 {
            // Its series, from the last term to the first.
            let mut sum = Self::real(1.0);
            for k in (2..=17).rev() {
                sum = (self * sum).scale(-1.0 / f64::from(k)).plus(1.0);
            }
            sum
        } else {
            (-(-self).exp()).plus(1.0) / self
        }
    }

    /// `ln(1 + x) / x`, which is 1 at zero.
    pub(crate) fn rising(self) -> Self {
        if self.value.size() < 0.25 {
            // The series of 2 atanh(t) / x with t = x / (2 + x).
            let below = self.plus(2.0);
            let t = self / below;
            let square = t * t;
            let mut sum = Self::real(1.0 / 21.0);
            for k in (0..10).rev() {
                sum = (sum * square).plus(1.0 / f64::from(2 * k + 1));
            }
            sum.scale(2.0) / below
        } else {
            let whole = self.plus(1.0);
            whole.chain(whole.value.ln(), Complex::ONE / whole.value) / self
        }
    }
}

impl<const N: usize> Add for Jet<N> {
    type Output = Self;
    #[inline]
    fn add(self, o: Self) -> Self {
        Self {
            value: self.value + o.value,
            slope: std::array::from_fn(|i| self.slope[i] + o.slope[i]),
        }
    }
}

impl<const N: usize> Sub for Jet<N> {
    type Output = Self;
    #[inline]
    fn sub(self, o: Self) -> Self {
        Self {
            value: self.value - o.value,
            slope: std::array::from_fn(|i| self.slope[i] - o.slope[i]),
        }
    }
}

impl<const N: usize> Neg for Jet<N> {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Self {
            value: -self.value,
            slope: self.slope.map(|s| -s),
        }
    }
}

impl<const N: usize> Mul for Jet<N> {
    type Output = Self;
    #[inline]
    #[allow(clippy::suspicious_arithmetic_impl)] // The product rule.
    fn mul(self, o: Self) -> Self {
        Self {
            value: self.value * o.value,
            slope: std::array::from_fn(|i| self.slope[i] * o.value + self.value * o.slope[i]),
        }
    }
}

impl<const N: usize> Div for Jet<N> {
    type Output = Self;
    #[inline]
    fn div(self, o: Self) -> Self {
        let below = Complex::ONE / o.value;
        let value = self.value * below;
        Self {
            value,
            slope: std::array::from_fn(|i| (self.slope[i] - value * o.slope[i]) * below),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Complex, b: Complex, tolerance: f64) {
        assert!(
            (a - b).size() <= tolerance * b.size().max(1.0),
            "{a:?} {b:?}"
        );
    }

    #[test]
    fn functions_undo_each_other() {
        for re in [-3.0, -0.4, 0.0, 0.7, 5.0] {
            for im in [-2.5, -0.1, 0.3, 4.0] {
                let z = Complex::new(re, im);
                near(z.sqrt() * z.sqrt(), z, 1e-15);
                assert!(z.sqrt().re >= 0.0);
                near(z.ln().exp(), z, 1e-15);
                near(
                    z / Complex::new(1.5, -0.2) * Complex::new(1.5, -0.2),
                    z,
                    1e-15,
                );
            }
        }
    }

    /// Both ways to compute each function meet, and derivatives match differences.
    #[test]
    fn small_and_large_arguments_agree() {
        for size in [0.2499999, 0.2500001, 0.4999999, 0.5000001, 1e-9, 2.0] {
            for angle in [0.3, 1.4, 2.9] {
                let (sin, cos) = sin_cos(angle);
                let at = |extra: f64| {
                    let mut z = Jet::<1>::variable(size * cos + extra, 0);
                    z.value.im = size * sin;
                    z
                };
                let z = at(0.0);
                // The defining equations, without dividing.
                near(
                    z.fading().value * z.value,
                    Complex::ONE - (-z.value).exp(),
                    1e-15,
                );
                near(
                    (z.rising().value * z.value).exp(),
                    Complex::ONE + z.value,
                    1e-15,
                );
                let h = 1e-5;
                for f in [Jet::fading, Jet::rising, Jet::sqrt] {
                    let change = f(at(h)).value - f(at(-h)).value;
                    if size > 0.1 {
                        near(f(z).slope[0], change.scale(0.5 / h), 1e-8);
                    }
                }
            }
        }
    }
}
