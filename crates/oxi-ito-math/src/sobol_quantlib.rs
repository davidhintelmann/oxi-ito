// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1 (test-suite/lowdiscrepancysequences.cpp).
// Copyright (C) 2003, 2004 Ferdinando Ametrano
// Copyright (C) 2007 Mark Joshi

//! QuantLib's tests of Sobol points, at its own tolerances.
//!
//! Left out:
//! - `testFaure`, `testHalton`, the four on the discrepancy of Halton points and
//!   `testRandomizedLattices`, which test other kinds of points,
//! - `testMersenneTwisterDiscrepancy` and `testSeedGenerator`, which test random numbers that
//!   oxi-ito does not use,
//! - `testPolynomialsModuloTwo`, because direction numbers come with their polynomials,
//! - `testJackelSobolDiscrepancy`, `testSobolLevitanSobolDiscrepancy`,
//!   `testSobolLevitanLemieuxSobolDiscrepancy` and `testUnitSobolDiscrepancy`, whose values are
//!   for other direction numbers than those of Joe and Kuo,
//! - `testRandomizedLowDiscrepancySequence`, which only checks that the classes work together.

use super::{BITS, Sobol, directions, fill};

/// Points of one dimension as they are before they are moved, from an index on.
fn plain(dimension: usize, first: u32, count: usize) -> Vec<f64> {
    let columns: [u64; BITS] = directions()[dimension].map(|v| u64::from(v) << 32);
    let mut points = vec![0.0; count];
    fill(&columns, 0, first, |i, bits| {
        points[i] = bits as f64 / 2_f64.powi(64);
        i + 1 < count
    });
    points
}

/// `testSobol`.
#[test]
fn sobol() {
    // Each group of 2, 4, 8 and 16 points has an even average. QuantLib leaves out the first
    // point of all, which is zero.
    for dimension in 0..33 {
        let points = plain(dimension, 1, 15);
        for count in [1, 3, 7, 15] {
            let mean = points[..count].iter().sum::<f64>() / count as f64;
            assert!((mean - 0.5).abs() <= 1e-15, "{dimension} {count}: {mean}");
        }
    }
    let expected = [
        0.50000, 0.75000, 0.25000, 0.37500, 0.87500, 0.62500, 0.12500, 0.18750, 0.68750, 0.93750,
        0.43750, 0.31250, 0.81250, 0.56250, 0.06250, 0.09375, 0.59375, 0.84375, 0.34375, 0.46875,
        0.96875, 0.71875, 0.21875, 0.15625, 0.65625, 0.90625, 0.40625, 0.28125, 0.78125, 0.53125,
        0.03125,
    ];
    assert_eq!(plain(0, 1, 31), expected);
}

/// `testSobolSkipping` and `testSobolBurleySkipping`, for points as they are and as moved.
#[test]
fn skipping() {
    let moved = Sobol::new(1000, 42, 43);
    for dimension in [0, 9, 99, 999] {
        let all = plain(dimension, 0, 100_100);
        let mut all_moved = vec![0.0; 100_100];
        moved.fill(dimension, 0, &mut all_moved);
        for skip in [0, 1, 42, 512, 100_000] {
            assert_eq!(plain(dimension, skip as u32, 100), all[skip..skip + 100]);
            let mut part = [0.0; 100];
            moved.fill(dimension, skip as u32, &mut part);
            assert_eq!(part, all_moved[skip..skip + 100]);
        }
    }
}

/// `testHighDimensionalIntegrals` in 1000 dimensions, the only number within those of oxi-ito.
#[test]
fn high_dimensional_integrals() {
    const COUNT: usize = 30_031;
    let moved = Sobol::new(1000, 42, 0);
    let mut products = [vec![1.0; COUNT], vec![1.0; COUNT]];
    let mut points = vec![0.0; COUNT];
    for dimension in 0..1000 {
        for (product, x) in products[0].iter_mut().zip(plain(dimension, 1, COUNT)) {
            *product *= 1.0 + 0.01 * (x - 0.5);
        }
        moved.fill(dimension, 0, &mut points);
        for (product, x) in products[1].iter_mut().zip(&points) {
            *product *= 1.0 + 0.01 * (x - 0.5);
        }
    }
    let orders = products.map(|p| (p.iter().sum::<f64>() / COUNT as f64 - 1.0).abs().log10());
    assert!(orders[0] < -3.0 && orders[1] < -4.5, "{orders:?}");
}

/// `testBurley2020SobolRsgOutputBounds`.
#[test]
fn points_stay_inside() {
    let moved = Sobol::new(Sobol::MOST, 42, 43);
    let mut points = vec![0.0; 100_000];
    for dimension in 0..Sobol::MOST {
        moved.fill(dimension, 0, &mut points);
        assert!(points.iter().all(|x| *x > 0.0 && *x < 1.0), "{dimension}");
    }
}
