// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from I. M. Sobol, "On the distribution of points in a cube"
// (1967), I. A. Antonov and V. M. Saleev, "An economic method of computing LP-tau
// sequences" (1979), and J. Matousek, "On the L2-discrepancy for anchored boxes" (1998).
// The direction numbers are those of S. Joe and F. Y. Kuo, "Constructing Sobol sequences
// with better two-dimensional projections" (2008), whose license is in joe_kuo.txt.

use std::sync::OnceLock;

use crate::{Philox, unit_interval};

/// Most points in a sequence, as a power of two.
const BITS: usize = 32;

/// Evenly spread points in a cube of up to [`Sobol::MOST`] dimensions, moved at random.
///
/// The points fill the cube more evenly than random ones do, so averages over them are
/// closer to the average over the cube. Every seed and round gives points that are each
/// uniformly distributed, and just as even as a group. Averages of several rounds are thus
/// independent, and show how far they may be off.
///
/// ```
/// use oxi_ito_math::Sobol;
///
/// let points = Sobol::new(3, 42, 0);
/// let mut x = [0.0; 1024];
/// points.fill(2, 0, &mut x);
/// let mean = x.iter().sum::<f64>() / 1024.0;
/// assert!((mean - 0.5).abs() < 1e-5);
/// ```
#[derive(Debug, Clone)]
pub struct Sobol {
    /// For each dimension, a shift and what every bit of the index adds.
    columns: Vec<(u64, [u64; BITS])>,
}

impl Sobol {
    /// Most dimensions.
    pub const MOST: usize = 1024;

    /// Points in up to [`MOST`](Self::MOST) dimensions; more are left out.
    pub fn new(dimensions: usize, seed: u64, round: u64) -> Self {
        let random = Philox::new([seed, SCRAMBLING]);
        let plain = &directions()[..dimensions.min(Self::MOST)];
        let one = |(dimension, own): (usize, &[u32; BITS])| {
            let draw = |i: usize| {
                let four = random.draw([(i / 4) as u64, dimension as u64, round, 0]);
                four[i % 4]
            };
            // Each bit of a number changes itself and, at random, those after it.
            let spread: [u64; BITS] = std::array::from_fn(|bit| {
                let top = 1_u64 << (63 - bit);
                top | (draw(bit) & (top - 1))
            });
            let columns = own.map(|number| {
                let set = (0..BITS).filter(|&bit| number >> (31 - bit) & 1 == 1);
                set.fold(0, |all, bit| all ^ spread[bit])
            });
            (draw(BITS), columns)
        };
        Self {
            columns: plain.iter().enumerate().map(one).collect(),
        }
    }

    /// One coordinate of consecutive points, each strictly between 0 and 1.
    ///
    /// # Panics
    ///
    /// If there is no such dimension.
    pub fn fill(&self, dimension: usize, first: u32, out: &mut [f64]) {
        let (shift, columns) = &self.columns[dimension];
        fill(columns, *shift, first, |i, bits| {
            if let Some(x) = out.get_mut(i) {
                *x = unit_interval(bits);
                true
            } else {
                false
            }
        });
    }
}

/// Tells scrambling apart from other uses of a seed.
const SCRAMBLING: u64 = 0x736f_626f_6c00_0001;

/// Goes through points in the order of the Gray code, in which each differs from the one
/// before by a single column.
fn fill(columns: &[u64; BITS], shift: u64, first: u32, mut put: impl FnMut(usize, u64) -> bool) {
    let code = first ^ (first >> 1);
    let set = (0..BITS).filter(|&bit| code >> bit & 1 == 1);
    let mut bits = set.fold(shift, |all, bit| all ^ columns[bit]);
    let mut index = first;
    let mut i = 0;
    while put(i, bits) {
        index = index.wrapping_add(1);
        if index == 0 {
            break;
        }
        bits ^= columns[index.trailing_zeros() as usize];
        i += 1;
    }
}

/// Direction numbers of every dimension, with the first bit of a number on top.
fn directions() -> &'static [[u32; BITS]] {
    static ALL: OnceLock<Vec<[u32; BITS]>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut all = vec![std::array::from_fn(|i| 1 << (31 - i))];
        let lines = include_str!("joe_kuo.txt").lines();
        for line in lines.filter(|l| !l.starts_with('#')) {
            let mut numbers = line.split(' ').map_while(|x| x.parse::<u32>().ok());
            let a = numbers.next().unwrap_or(0);
            let own: Vec<u32> = numbers.collect();
            let degree = own.len();
            let mut v = [0_u32; BITS];
            for i in 0..BITS {
                v[i] = if i < degree {
                    own[i] << (31 - i)
                } else {
                    // A recurrence whose terms the bits of `a` choose.
                    let mut next = v[i - degree] ^ (v[i - degree] >> degree);
                    for k in 1..degree {
                        if a >> (degree - 1 - k) & 1 == 1 {
                            next ^= v[i - k];
                        }
                    }
                    next
                };
            }
            all.push(v);
        }
        all
    })
}

#[cfg(test)]
#[path = "sobol_quantlib.rs"]
mod quantlib;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_match_the_authors_first_points() {
        // The first ten points in three dimensions.
        let expected = [
            [0.0, 0.0, 0.0],
            [0.5, 0.5, 0.5],
            [0.75, 0.25, 0.25],
            [0.25, 0.75, 0.75],
            [0.375, 0.375, 0.625],
            [0.875, 0.875, 0.125],
            [0.625, 0.125, 0.875],
            [0.125, 0.625, 0.375],
            [0.1875, 0.3125, 0.9375],
            [0.6875, 0.8125, 0.4375],
        ];
        assert_eq!(directions().len(), Sobol::MOST);
        for (dimension, own) in directions().iter().enumerate().take(3) {
            let columns = own.map(|v| u64::from(v) << 32);
            fill(&columns, 0, 0, |i, bits| {
                assert_eq!(bits as f64 / 2_f64.powi(64), expected[i][dimension]);
                i < 9
            });
        }
    }

    #[test]
    fn all_dimensions_match_quantlib() {
        let expected = include_str!("../../../fixtures/sobol.json");
        for (name, first) in [("first", 1), ("late", 0xfedc_ba99)] {
            let mut points = vec![0; 100 * Sobol::MOST];
            for (dimension, own) in directions().iter().enumerate() {
                fill(&own.map(u64::from), 0, first, |i, bits| {
                    if i < 100 {
                        points[i * Sobol::MOST + dimension] = bits;
                    }
                    i < 100
                });
            }
            let sum = points
                .iter()
                .fold(0_u64, |sum, x| sum.wrapping_mul(0x0100_0000_01b3) ^ x);
            let line = format!("\"{name}\": \"{sum:#x}\"");
            assert!(expected.contains(&line), "{line} in {expected}");
        }
    }

    #[test]
    fn every_interval_has_its_point() {
        const COUNT: usize = 256;
        for (seed, round) in [(1, 0), (1, 1), (77, 5)] {
            let points = Sobol::new(Sobol::MOST, seed, round);
            for dimension in 0..Sobol::MOST {
                for first in [0, 256, 1 << 20] {
                    let mut x = [0.0; COUNT];
                    points.fill(dimension, first, &mut x);
                    let mut seen = [false; COUNT];
                    for value in x {
                        seen[(value * COUNT as f64) as usize] = true;
                    }
                    assert!(seen.iter().all(|&s| s), "{dimension} from {first}");
                }
            }
        }
    }

    #[test]
    fn parts_join_and_rounds_differ() {
        let points = Sobol::new(5, 9, 3);
        let (mut whole, mut part) = ([0.0; 100], [0.0; 37]);
        points.fill(4, 0, &mut whole);
        points.fill(4, 50, &mut part);
        assert_eq!(whole[50..87], part);
        let mut other = [0.0; 100];
        Sobol::new(5, 9, 4).fill(4, 0, &mut other);
        assert!(whole.iter().zip(&other).all(|(a, b)| a != b));
        // The last points of all.
        points.fill(0, u32::MAX - 3, &mut other);
    }

    #[test]
    fn smooth_averages_converge_faster_than_with_random_points() {
        // The average of the product of 1 + (x - 1/2) / 2 over six dimensions is 1.
        let error = |count: usize| {
            let rounds = 32;
            let mut total = 0.0;
            for round in 0..rounds {
                let points = Sobol::new(6, 5, round);
                let mut product = vec![1.0; count];
                let mut x = vec![0.0; count];
                for dimension in 0..6 {
                    points.fill(dimension, 0, &mut x);
                    for (p, x) in product.iter_mut().zip(&x) {
                        *p *= 1.0 + 0.5 * (x - 0.5);
                    }
                }
                let mean = product.iter().sum::<f64>() / count as f64;
                total += (mean - 1.0) * (mean - 1.0);
            }
            (total / rounds as f64).sqrt()
        };
        // Random points would halve the error for four times as many.
        assert!(
            error(4096) < 0.1 * error(256),
            "{} {}",
            error(256),
            error(4096)
        );
        assert!(error(4096) < 5e-5);
    }
}
