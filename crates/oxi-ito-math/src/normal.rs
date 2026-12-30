// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. The inverse starts from formula 26.2.23 of M. Abramowitz and
// I. A. Stegun, "Handbook of Mathematical Functions" (1964), and the table of
// probabilities from their formula 26.2.14, a continued fraction. The inverse for many
// numbers has the coefficients of M. J. Wichura, "Algorithm AS 241: The percentage points
// of the normal distribution" (1988).

use std::f64::consts::{FRAC_1_SQRT_2, PI};

use crate::elementary::Pair;
use crate::{exp, ln};

/// Places per unit in the table, and where it ends.
const PLACES: usize = 16;
const END: usize = 8;

const TERMS: usize = 14;

/// Density at zero: one over the square root of twice pi.
const PEAK: Pair = {
    // One step of Newton's method doubles the digits.
    let near = 0.398_942_280_401_432_7;
    let twice_pi = Pair(2.0 * PI, 2.449_293_598_294_706_4e-16);
    let one = twice_pi.times(Pair::product(near, near));
    Pair::sum(near, 0.5 * near * ((1.0 - one.0) - one.1))
};

/// Taylor's series of the probability above each place.
///
/// Going down from the last place, only positive numbers are added.
static TAILS: [[f64; TERMS]; END * PLACES + 1] = {
    let mut densities = [PEAK; END * PLACES + 1];
    let mut i = 1;
    while i <= END * PLACES {
        // The square of a place over two, less that of the one before.
        let step = (2 * i - 1) as f64 / (2 * PLACES * PLACES) as f64;
        densities[i] = densities[i - 1].times(Pair(-step, 0.0).exp());
        i += 1;
    }
    // The last value is the density / (x + 1 / (x + 2 / (x + ...))).
    let end = Pair(END as f64, 0.0);
    let mut below = end;
    let mut k = 200;
    while k > 0 {
        below = end.add(reciprocal(below).times(Pair(k as f64, 0.0)));
        k -= 1;
    }
    let mut table = [[0.0; TERMS]; END * PLACES + 1];
    let mut i = END * PLACES;
    let mut value = densities[i].times(reciprocal(below));
    loop {
        let x = Pair(-(i as f64) / PLACES as f64, 0.0);
        // Coefficients of the density, from its derivative -x times itself.
        let (mut before, mut own) = (Pair(0.0, 0.0), densities[i]);
        table[i][0] = value.0;
        let (mut n, mut power) = (1, 1.0);
        while n < 25 {
            let term = own.over(-(n as f64));
            if n < TERMS {
                table[i][n] = term.0;
            }
            power *= -1.0 / PLACES as f64;
            value = value.add(term.times(Pair(power, 0.0)));
            let next = own.times(x).add(Pair(-before.0, -before.1)).over(n as f64);
            (before, own) = (own, next);
            n += 1;
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }
    table
};

const fn reciprocal(x: Pair) -> Pair {
    let near = 1.0 / x.0;
    let one = x.times(Pair(near, 0.0));
    Pair::sum(near, near * ((1.0 - one.0) - one.1))
}

/// Probability that a standard normal variable is below `x`.
///
/// Accurate relative to its own size far into the lower tail:
///
/// ```
/// let p = oxi_ito_math::normal_cdf(-20.0);
/// assert!((p / 2.753_624_118_606_233_7e-89 - 1.0).abs() < 1e-12);
/// ```
#[inline]
pub fn normal_cdf(x: f64) -> f64 {
    let size = x.abs();
    if size < END as f64 {
        let place = (size * PLACES as f64 + 0.5) as usize;
        let c = &TAILS[place];
        let d = size - place as f64 * (1.0 / PLACES as f64);
        let d2 = d * d;
        let d4 = d2 * d2;
        let pair = |i: usize| c[i] + d * c[i + 1];
        let high = (pair(8) + d2 * pair(10)) + d4 * pair(12);
        let tail = pair(0) + (d2 * pair(2) + d4 * ((pair(4) + d2 * pair(6)) + d4 * high));
        return if x < 0.0 { tail } else { 1.0 - tail };
    }
    far(x)
}

#[cold]
#[inline(never)]
fn far(x: f64) -> f64 {
    0.5 * libm::erfc(-x * FRAC_1_SQRT_2)
}

/// Density of a standard normal variable at `x`.
pub fn normal_density(x: f64) -> f64 {
    exp(-0.5 * x * x) / (2.0 * PI).sqrt()
}

/// The number below which a standard normal variable falls with probability `p`.
///
/// Returns NaN unless `p` lies between 0 and 1.
///
/// ```
/// let x = oxi_ito_math::inverse_normal_cdf(0.975);
/// assert!((x - 1.959_963_984_540_054).abs() < 1e-14);
/// ```
pub fn inverse_normal_cdf(p: f64) -> f64 {
    if p > 0.5 {
        return -inverse_normal_cdf(1.0 - p);
    }
    if p == 0.0 {
        return f64::NEG_INFINITY;
    }
    if p.is_nan() || p < 0.0 {
        return f64::NAN;
    }
    // Good to three digits; each correction triples the number of digits.
    let t = (-2.0 * ln(p)).sqrt();
    let top = 2.515_517 + t * (0.802_853 + t * 0.010_328);
    let bottom = 1.0 + t * (1.432_788 + t * (0.189_269 + t * 0.001_308));
    let mut x = top / bottom - t;
    for _ in 0..3 {
        let gap = (normal_cdf(x) - p) / normal_density(x);
        x -= gap / (1.0 + 0.5 * x * gap);
    }
    x
}

/// Coefficients of a ratio of two polynomials, the highest powers first.
struct Ratio([f64; 8], [f64; 8]);

impl Ratio {
    #[inline(always)]
    fn at(&self, x: f64) -> f64 {
        let sum = |c: &[f64; 8]| {
            let x2 = x * x;
            let low = (c[7] + x * c[6]) + x2 * (c[5] + x * c[4]);
            low + x2 * x2 * ((c[3] + x * c[2]) + x2 * (c[1] + x * c[0]))
        };
        sum(&self.0) / sum(&self.1)
    }
}

/// For the middle, which holds 85% of all draws, and for two parts of the tails.
const MIDDLE: Ratio = Ratio(
    [
        2_509.080_928_730_122_7,
        33_430.575_583_588_13,
        67_265.770_927_008_7,
        45_921.953_931_549_87,
        13_731.693_765_509_46,
        1_971.590_950_306_551_3,
        133.141_667_891_784_38,
        3.387_132_872_796_366_5,
    ],
    [
        5_226.495_278_852_854,
        28_729.085_735_721_943,
        39_307.895_800_092_71,
        21_213.794_301_586_597,
        5_394.196_021_424_751,
        687.187_007_492_057_9,
        42.313_330_701_600_91,
        1.0,
    ],
);
const TAIL: Ratio = Ratio(
    [
        0.000_774_545_014_278_341_4,
        0.022_723_844_989_269_184,
        0.241_780_725_177_450_6,
        1.270_458_252_452_368_4,
        3.647_848_324_763_204_5,
        5.769_497_221_460_691,
        4.630_337_846_156_546,
        1.423_437_110_749_683_5,
    ],
    [
        1.050_750_071_644_416_9e-9,
        0.000_547_593_808_499_534_5,
        0.015_198_666_563_616_457,
        0.148_103_976_427_480_08,
        0.689_767_334_985_1,
        1.676_384_830_183_803_8,
        2.053_191_626_637_759,
        1.0,
    ],
);
const END_OF_TAIL: Ratio = Ratio(
    [
        2.010_334_399_292_288_1e-7,
        2.711_555_568_743_487_6e-5,
        0.001_242_660_947_388_078_4,
        0.026_532_189_526_576_124,
        0.296_560_571_828_504_87,
        1.784_826_539_917_291_3,
        5.463_784_911_164_114,
        6.657_904_643_501_103,
    ],
    [
        2.044_263_103_389_939_7e-15,
        1.421_511_758_316_446e-7,
        1.846_318_317_510_054_8e-5,
        0.000_786_869_131_145_613_3,
        0.014_875_361_290_850_615,
        0.136_929_880_922_735_8,
        0.599_832_206_555_888,
        1.0,
    ],
);

/// Replaces probabilities by the numbers below which a standard normal variable falls
/// with them, within about 1e-15 of their size.
///
/// It is much faster than calling [`inverse_normal_cdf`] for each. Probabilities must lie
/// strictly between 0 and 1.
///
/// ```
/// let mut x = [0.5, 0.975];
/// oxi_ito_math::normal_quantiles(&mut x);
/// assert!(x[0] == 0.0 && (x[1] - 1.959_963_984_540_054).abs() < 1e-14);
/// ```
pub fn normal_quantiles(probabilities: &mut [f64]) {
    // In small parts, so that the first loop can work on several numbers at once.
    const PART: usize = 64;
    let mut given = [0.0; PART];
    for part in probabilities.chunks_mut(PART) {
        let given = &mut given[..part.len()];
        given.copy_from_slice(part);
        for x in part.iter_mut() {
            let q = *x - 0.5;
            *x = q * MIDDLE.at(0.180_625 - q * q);
        }
        for (x, &p) in part.iter_mut().zip(given.iter()) {
            let q = p - 0.5;
            if q.abs() > 0.425 {
                let r = (-ln(p.min(1.0 - p))).sqrt();
                let size = if r <= 5.0 {
                    TAIL.at(r - 1.6)
                } else {
                    END_OF_TAIL.at(r - 5.0)
                };
                *x = size.copysign(q);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_error_function() {
        for i in -90_000..90_000 {
            let x = f64::from(i) * 1e-4 + 3e-5;
            // The rounding of its argument costs the error function some digits.
            let allowed = 1e-15 + 2.3e-16 * x * x;
            let other = 0.5 * libm::erfc(-x * FRAC_1_SQRT_2);
            assert!(
                (normal_cdf(x) / other - 1.0).abs() < allowed,
                "{x}: {}",
                normal_cdf(x)
            );
        }
        // From tables with more digits.
        assert!((normal_cdf(-1.0) / 0.158_655_253_931_457_05 - 1.0).abs() < 4e-16);
        assert!((normal_cdf(-7.9) / 1.394_517_146_659_264_3e-15 - 1.0).abs() < 4e-15);
    }

    #[test]
    fn known_values() {
        // Abramowitz and Stegun, table 26.1.
        for (x, p) in [
            (0.0, 0.5),
            (1.0, 0.841_344_746_068_543),
            (2.0, 0.977_249_868_051_821),
            (3.0, 0.998_650_101_968_370),
        ] {
            assert!((normal_cdf(x) - p).abs() < 1e-15);
            assert!((normal_cdf(-x) - (1.0 - p)).abs() < 1e-15);
        }
        assert_eq!(normal_cdf(f64::NEG_INFINITY), 0.0);
        assert_eq!(normal_cdf(f64::INFINITY), 1.0);
        assert_eq!(normal_density(f64::INFINITY), 0.0);
    }

    #[test]
    fn quantiles_match_the_inverse() {
        let mut all: Vec<f64> = (1..20_000).map(|i| f64::from(i) / 20_000.0).collect();
        all.extend((1..53).map(|i| 0.5_f64.powi(i)));
        let given = all.clone();
        normal_quantiles(&mut all);
        for (x, p) in all.into_iter().zip(given) {
            let other = inverse_normal_cdf(p);
            assert!(
                (x - other).abs() <= 2e-15 * (1.0 + other.abs()),
                "{p}: {x} and {other}"
            );
        }
    }

    #[test]
    fn inverse() {
        for i in 1..2000 {
            let x = -37.0 + f64::from(i) * 0.02;
            let back = inverse_normal_cdf(normal_cdf(x));
            // Above zero, the probability itself holds fewer digits.
            let lost = 1e-16 / normal_density(x).max(1e-300);
            let allowed = if x > 0.0 { 2.0 * lost } else { 0.0 } + 1e-13;
            assert!((back - x).abs() < allowed, "{x} came back as {back}");
        }
        assert!(inverse_normal_cdf(0.5).abs() < 1e-16);
        assert_eq!(inverse_normal_cdf(0.0), f64::NEG_INFINITY);
        assert_eq!(inverse_normal_cdf(1.0), f64::INFINITY);
        assert!(inverse_normal_cdf(-0.1).is_nan() && inverse_normal_cdf(1.1).is_nan());
        assert!(inverse_normal_cdf(f64::NAN).is_nan());
    }
}
