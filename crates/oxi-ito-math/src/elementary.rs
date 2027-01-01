// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. Tables with short series follow P. T. P. Tang,
// "Table-driven implementation of the exponential function in IEEE floating-point
// arithmetic" (1989) and "Table-driven implementation of the logarithm function in IEEE
// floating-point arithmetic" (1990).

//! Functions that give the same result to the last bit on every platform.
//!
//! Those of the standard library come from the operating system, and may differ in the
//! last digit. These use only operations whose rounding is fixed by IEEE 754. Their
//! tables are computed by the compiler, which does not use the machine's arithmetic.

pub use libm::{asin, atan, cos, hypot, log1p as ln_1p, sin, sincos as sin_cos, sinh};

/// A number as a sum of two, for about 32 digits. Only used to compute tables.
#[derive(Clone, Copy)]
pub(crate) struct Pair(pub(crate) f64, pub(crate) f64);

impl Pair {
    pub(crate) const fn sum(a: f64, b: f64) -> Self {
        let s = a + b;
        let back = s - a;
        Self(s, (a - (s - back)) + (b - back))
    }

    pub(crate) const fn product(a: f64, b: f64) -> Self {
        const SPLIT: f64 = 134_217_729.0;
        let (p, q) = (SPLIT * a, SPLIT * b);
        let (a1, b1) = (p - (p - a), q - (q - b));
        let (a2, b2) = (a - a1, b - b1);
        let whole = a * b;
        Self(whole, a2 * b2 - (((whole - a1 * b1) - a2 * b1) - a1 * b2))
    }

    pub(crate) const fn add(self, other: Self) -> Self {
        let s = Self::sum(self.0, other.0);
        Self::sum(s.0, s.1 + self.1 + other.1)
    }

    pub(crate) const fn times(self, other: Self) -> Self {
        let p = Self::product(self.0, other.0);
        Self::sum(p.0, p.1 + self.0 * other.1 + self.1 * other.0)
    }

    pub(crate) const fn over(self, divisor: f64) -> Self {
        let q = self.0 / divisor;
        let p = Self::product(q, divisor);
        Self::sum(q, (self.0 - p.0 - p.1 + self.1) / divisor)
    }

    /// Logarithm of (1 + x) / (1 - x), for a small x.
    const fn log_ratio(x: Self) -> Self {
        let square = x.times(x);
        let (mut power, mut total) = (x, x);
        let mut k = 3;
        while k < 60 {
            power = power.times(square);
            total = total.add(power.over(k as f64));
            k += 2;
        }
        total.add(total)
    }

    pub(crate) const fn exp(self) -> Self {
        let mut term = Self(1.0, 0.0);
        let mut total = term;
        let mut k = 1;
        while k < 30 {
            term = term.times(self).over(k as f64);
            total = total.add(term);
            k += 1;
        }
        total
    }
}

/// The logarithm of 2 is that of (1 + 1/3) / (1 - 1/3).
const LN_2: Pair = Pair::log_ratio(Pair(1.0, 0.0).over(3.0));

/// Leaves only the digits before a place, so that small multiples are exact.
const fn cut(x: f64, zeros: u32) -> f64 {
    f64::from_bits(x.to_bits() >> zeros << zeros)
}

/// Adding it rounds to a whole number, which then sits in the last bits: 1.5 times 2 to
/// the power 52.
const ROUND: f64 = 6_755_399_441_055_744.0;

/// Parts of an octave in the table of powers.
const PARTS: usize = 128;

/// 2 to the power i / 128, in two parts.
static POWERS: [Pair; PARTS] = {
    let mut table = [Pair(1.0, 0.0); PARTS];
    let mut i = 1;
    while i < PARTS {
        table[i] = LN_2.times(Pair(i as f64 / PARTS as f64, 0.0)).exp();
        i += 1;
    }
    table
};

/// One step of the table, in two parts. Multiples of the first are exact.
const STEP: [f64; 2] = {
    let first = cut(LN_2.0 / PARTS as f64, 20);
    [
        first,
        (LN_2.0 / PARTS as f64 - first) + LN_2.1 / PARTS as f64,
    ]
};

/// An exponential as a power of two, a number from the table and what is left of the
/// argument, whose exponential less one comes last.
#[inline(always)]
fn parts(x: f64, more: f64) -> (i64, Pair, f64) {
    let shifted = x * (PARTS as f64 * std::f64::consts::LOG2_E) + ROUND;
    let whole = shifted - ROUND;
    let bits = shifted.to_bits();
    let r = (x - whole * STEP[0]) - (whole * STEP[1] - more);
    let r2 = r * r;
    let rest = r + r2 * (0.5 + r * (1.0 / 6.0)) + r2 * r2 * (1.0 / 24.0 + r * (1.0 / 120.0));
    // The last bits hold the part, and those before them the octaves.
    (
        (bits as i64) << 13 >> 20,
        POWERS[bits as usize % PARTS],
        rest,
    )
}

/// Exponential of a sum whose second number is tiny, for results that are ordinary
/// numbers.
#[inline(always)]
fn exp_sum(x: f64, more: f64) -> f64 {
    let (octaves, entry, rest) = parts(x, more);
    let near = entry.0 + (entry.1 + entry.0 * rest);
    // The power of two goes into the exponent.
    f64::from_bits((near.to_bits() as i64 + (octaves << 52)) as u64)
}

/// Exponential, within one unit in the last place.
///
/// ```
/// assert_eq!(oxi_ito_math::exp(0.0), 1.0);
/// assert!((oxi_ito_math::exp(1.0) - std::f64::consts::E).abs() < 1e-15);
/// ```
#[inline(never)]
pub fn exp(x: f64) -> f64 {
    if x.abs() < 700.0 {
        exp_sum(x, 0.0)
    } else {
        far::exp(x)
    }
}

/// Exponential less one, without losing digits near zero.
#[inline(never)]
pub fn exp_m1(x: f64) -> f64 {
    // Closer to zero, a series is better than the table.
    if x.abs() < 0.005 {
        let series = 1.0 / 6.0 + x * (1.0 / 24.0 + x * (1.0 / 120.0 + x * (1.0 / 720.0)));
        return x + x * x * (0.5 + x * series);
    }
    if x.abs() < 700.0 {
        let (octaves, entry, rest) = parts(x, 0.0);
        let scale = f64::from_bits(((octaves + 1023) << 52) as u64);
        let near = scale * entry.0;
        return (near - 1.0) + (scale * entry.1 + near * rest);
    }
    far::exp_m1(x)
}

/// What is rare, kept out of the way.
mod far {
    #[cold]
    #[inline(never)]
    pub(super) fn exp(x: f64) -> f64 {
        libm::exp(x)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn exp_m1(x: f64) -> f64 {
        libm::expm1(x)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn ln(x: f64) -> f64 {
        libm::log(x)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn powf(x: f64, y: f64) -> f64 {
        libm::pow(x, y)
    }
}

/// An entry of the table of logarithms.
#[derive(Clone, Copy)]
struct Near {
    /// A short number close to one over those in this part.
    inverse: f64,
    /// Minus its logarithm. Adding multiples of `OCTAVE.0` to the first part is exact.
    log: Pair,
}

/// Numbers are brought to between this and twice this.
const LEAST: u64 = 0x3fe6_0000_0000_0000;

const OCTAVE: Pair = {
    let first = cut(LN_2.0, 11);
    Pair(first, (LN_2.0 - first) + LN_2.1)
};

static LOGS: [Near; PARTS] = {
    let mut table = [Near {
        inverse: 1.0,
        log: Pair(0.0, 0.0),
    }; PARTS];
    let mut i = 0;
    while i < PARTS {
        let from = f64::from_bits(LEAST + ((i as u64) << 45));
        let to = f64::from_bits(LEAST + ((i as u64 + 1) << 45));
        // Around 1 the logarithm must be zero, or most of its digits would cancel.
        if from != 1.0 && to != 1.0 {
            let inverse = ((1024.0 / (from + to)) as i64) as f64 / 512.0;
            let log = Pair::log_ratio(Pair(1.0 - inverse, 0.0).over(1.0 + inverse));
            // On a grid that the multiples of an octave share.
            let grid = 1.0 / (1_u64 << 42) as f64;
            let first = ((log.0 / grid) as i64) as f64 * grid;
            table[i] = Near {
                inverse,
                log: Pair(first, (log.0 - first) + log.1),
            };
        }
        i += 1;
    }
    table
};

/// Whether a number is above zero, and neither tiny nor infinite.
#[inline(always)]
fn is_ordinary(x: f64) -> bool {
    x.to_bits().wrapping_sub(0x0010_0000_0000_0000) < 0x7fe0_0000_0000_0000
}

/// Logarithm of an ordinary number, and what its rounding left out.
#[inline(always)]
fn ln_parts(x: f64) -> (f64, f64) {
    let above = x.to_bits().wrapping_sub(LEAST);
    let octaves = (above as i64 >> 52) as f64;
    let z = x.to_bits().wrapping_sub(above & (0xfff << 52));
    let entry = &LOGS[(above >> 45) as usize % PARTS];
    // The product with the first half of the digits is exact.
    let first = f64::from_bits(z & 0xffff_ffff_0000_0000);
    let r = (first * entry.inverse - 1.0) + (f64::from_bits(z) - first) * entry.inverse;
    let whole = octaves * OCTAVE.0 + entry.log.0;
    let near = whole + r;
    let lost = (whole - near) + r;
    let r2 = r * r;
    let series = -0.5
        + r * (1.0 / 3.0)
        + r2 * (-0.25 + r * 0.2)
        + r2 * r2 * (-1.0 / 6.0 + r * (1.0 / 7.0) + r2 * (-0.125 + r * (1.0 / 9.0)));
    (
        near,
        r2 * series + (lost + (octaves * OCTAVE.1 + entry.log.1)),
    )
}

/// Natural logarithm, within one unit in the last place.
///
/// ```
/// assert_eq!(oxi_ito_math::ln(1.0), 0.0);
/// assert!((oxi_ito_math::ln(10.0) - std::f64::consts::LN_10).abs() < 1e-15);
/// ```
#[inline(never)]
pub fn ln(x: f64) -> f64 {
    if is_ordinary(x) {
        let (near, more) = ln_parts(x);
        near + more
    } else {
        far::ln(x)
    }
}

/// A number to any power.
///
/// ```
/// assert_eq!(oxi_ito_math::powf(9.0, 0.5), 3.0);
/// ```
#[inline(never)]
pub fn powf(x: f64, y: f64) -> f64 {
    if is_ordinary(x) && y.abs() < 1e100 {
        let (near, more) = ln_parts(x);
        if (near * y).abs() < 700.0 {
            let whole = Pair::product(near, y);
            return exp_sum(whole.0, whole.1 + more * y);
        }
    }
    far::powf(x, y)
}

/// Exponentials of many numbers at once, which must be within 700 of zero.
///
/// It has no table, so that processors can work on several numbers together.
pub fn exp_all(values: &mut [f64]) {
    for x in values {
        let shifted = *x * std::f64::consts::LOG2_E + ROUND;
        let whole = shifted - ROUND;
        let r = (*x - whole * OCTAVE.0) - whole * OCTAVE.1;
        let r2 = r * r;
        let r4 = r2 * r2;
        let low = r2 * (0.5 + r * (1.0 / 6.0));
        let middle = (1.0 / 24.0 + r * (1.0 / 120.0)) + r2 * (1.0 / 720.0 + r * (1.0 / 5_040.0));
        let high = (1.0 / 40_320.0 + r * (1.0 / 362_880.0))
            + r2 * (1.0 / 3_628_800.0 + r * (1.0 / 39_916_800.0))
            + r4 * (1.0 / 479_001_600.0 + r * (1.0 / 6_227_020_800.0));
        let rest = r + (low + (r4 * middle + r4 * r4 * high));
        let power = f64::from_bits(shifted.to_bits().wrapping_add(1023) << 52);
        *x = power + power * rest;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How much further than usual the standard library may be off. That of Windows is less exact:
    /// its `exp_m1(0.0072756)` is two units from the true value, where ours is one. Our own results
    /// are the same everywhere, so other systems test them more strictly.
    const SLACK: u64 = if cfg!(windows) { 6 } else { 0 };

    /// Distance in units in the last place.
    fn units(a: f64, b: f64) -> u64 {
        a.to_bits().abs_diff(b.to_bits())
    }

    #[test]
    fn exponentials_match_the_standard_library() {
        for i in -300_000..300_000 {
            let x = f64::from(i) * 0.002_345_678_9;
            let (own, other) = (exp(x), x.exp());
            assert!(units(own, other) <= 1 + SLACK, "{x}: {own} and {other}");
            if x.abs() < 700.0 {
                let mut all = [x; 3];
                exp_all(&mut all);
                assert!(
                    units(all[2], other) <= 1 + SLACK,
                    "{x}: {all:?} and {other}"
                );
            }
        }
        assert_eq!(exp(f64::NEG_INFINITY), 0.0);
        assert_eq!(exp(f64::INFINITY), f64::INFINITY);
        assert!(exp(f64::NAN).is_nan());
    }

    #[test]
    fn logarithms_match_the_standard_library() {
        for i in 1..300_000 {
            let i = f64::from(i);
            for x in [
                i * 1e-5,
                i * 0.123,
                1.0 + i * 1e-9,
                1.0 - i * 1e-9,
                1e-300 * i,
                1e300 * i,
            ] {
                assert!(
                    units(ln(x), x.ln()) <= 1 + SLACK,
                    "{x}: {} and {}",
                    ln(x),
                    x.ln()
                );
            }
        }
        assert_eq!(ln(0.0), f64::NEG_INFINITY);
        assert_eq!(ln(f64::INFINITY), f64::INFINITY);
        assert_eq!(ln(5e-324), 5e-324_f64.ln());
        assert!(ln(-1.0).is_nan() && ln(f64::NAN).is_nan());
    }

    #[test]
    fn powers_match_the_standard_library() {
        for i in 1..200_000 {
            let i = f64::from(i);
            for (x, y) in [
                (1.0 + i * 1e-6, -7.3),
                (i * 1e-3, 0.37),
                (i, 40.0),
                (0.3, i * 1e-3),
            ] {
                let (own, other) = (powf(x, y), x.powf(y));
                assert!(units(own, other) <= 1 + SLACK, "{x}^{y}: {own} and {other}");
            }
            for x in [i * 1e-7, -i * 1e-7, i * 0.003, -i * 0.003] {
                let (own, other) = (exp_m1(x), x.exp_m1());
                assert!(units(own, other) <= 2 + SLACK, "{x}: {own} and {other}");
            }
        }
        assert_eq!(powf(2.0, 0.0), 1.0);
        assert_eq!(powf(0.0, 2.0), 0.0);
        assert_eq!(powf(-2.0, 3.0), -8.0);
        assert_eq!(powf(10.0, 400.0), f64::INFINITY);
    }

    #[test]
    fn results_are_the_same_to_the_last_bit() {
        // These bits were computed on x86-64 Linux.
        let mut mixed = 0_u64;
        for i in 1..2_000 {
            let x = f64::from(i) * 0.017_3;
            for y in [
                exp(-x),
                ln(x),
                sin(x),
                cos(x),
                powf(x, 0.37),
                atan(x),
                exp_m1(x),
            ] {
                mixed = mixed.rotate_left(7) ^ y.to_bits();
            }
        }
        assert_eq!(mixed, 0xbd4c_c942_7fc0_edaa, "{mixed:#x}");
    }
}
