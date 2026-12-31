// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from K. Levenberg, "A method for the solution of certain
// non-linear problems in least squares" (1944), D. Marquardt, "An algorithm for least-squares
// estimation of nonlinear parameters" (1963), and H. B. Nielsen, "Damping parameter in
// Marquardt's method" (1999). Scales that never shrink are an idea of J. J. Moré, "The
// Levenberg-Marquardt algorithm: implementation and theory" (1978). Limits on the parameters are original to oxi-ito.

//! Parameters for which the sum of squared errors is smallest, within limits.

use crate::Result;

/// Errors and their derivatives, one row for each error.
pub(crate) struct Errors {
    pub(crate) values: Vec<f64>,
    pub(crate) slopes: Vec<Vec<f64>>,
}

impl Errors {
    /// Half the sum of squares.
    fn cost(&self) -> f64 {
        0.5 * self.values.iter().map(|e| e * e).sum::<f64>()
    }

    /// Size of the derivatives by one parameter.
    fn size(&self, i: usize) -> f64 {
        self.slopes.iter().map(|r| r[i] * r[i]).sum::<f64>().sqrt()
    }

    /// Derivative of half the sum of squares by one parameter.
    fn gradient(&self, i: usize) -> f64 {
        let each = self.slopes.iter().zip(&self.values);
        each.map(|(row, e)| row[i] * e).sum()
    }
}

pub(crate) struct Solution {
    pub(crate) at: Vec<f64>,
    pub(crate) errors: Errors,
    /// How often the errors were computed.
    pub(crate) evaluations: usize,
    pub(crate) converged: bool,
    /// Parameters that a limit keeps from fitting better, and those that cannot move.
    pub(crate) held: Vec<bool>,
}

impl Solution {
    pub(crate) fn cost(&self) -> f64 {
        self.errors.cost()
    }
}

/// The triangle that remains of a matrix after reflections, and the right-hand side with it.
/// Each row ends with its right-hand side.
fn triangle(rows: &mut [Vec<f64>], width: usize) {
    for i in 0..width.min(rows.len()) {
        let size = rows[i..].iter().map(|r| r[i] * r[i]).sum::<f64>().sqrt();
        if size == 0.0 {
            continue;
        }
        // The first entry moves away from zero, so that no digits are lost.
        let end = if rows[i][i] > 0.0 { -size } else { size };
        rows[i][i] -= end;
        let mirror: Vec<f64> = rows[i..].iter().map(|r| r[i]).collect();
        let half = -end * mirror[0];
        for j in i + 1..=width {
            let along: f64 = rows[i..].iter().zip(&mirror).map(|(r, m)| r[j] * m).sum();
            for (row, m) in rows[i..].iter_mut().zip(&mirror) {
                row[j] -= along / half * m;
            }
        }
        rows[i][i] = end;
    }
}

/// The step of some parameters that makes the errors smallest if they were straight lines,
/// kept short by a damping of their squares.
fn step(errors: &Errors, moved: &[f64], free: &[usize], scales: &[f64], damping: f64) -> Vec<f64> {
    let width = free.len();
    let mut rows: Vec<Vec<f64>> = Vec::with_capacity(errors.values.len() + width);
    for (row, error) in errors.slopes.iter().zip(&errors.values) {
        // What parameters that stop at a limit do to the errors.
        let fixed: f64 = row.iter().zip(moved).map(|(s, x)| s * x).sum();
        let mut line: Vec<f64> = free.iter().map(|&i| row[i] / scales[i]).collect();
        line.push(-(error + fixed));
        rows.push(line);
    }
    for i in 0..width {
        let mut line = vec![0.0; width + 1];
        line[i] = damping.sqrt();
        rows.push(line);
    }
    triangle(&mut rows, width);
    let mut found = vec![0.0; width];
    for i in (0..width).rev() {
        let rest: f64 = (i + 1..width).map(|j| rows[i][j] * found[j]).sum();
        found[i] = (rows[i][width] - rest) / rows[i][i];
    }
    found
        .iter()
        .zip(free)
        .map(|(x, &i)| x / scales[i])
        .collect()
}

/// Improves parameters until the sum of squared errors no longer falls.
///
/// `errors` can fail for parameters where it has no value, which are then avoided, but not at
/// the start.
pub(crate) fn solve(
    start: &[f64],
    limits: &[(f64, f64)],
    most: usize,
    errors: &dyn Fn(&[f64]) -> Result<Errors>,
) -> Result<Solution> {
    const SMALL: f64 = 1e-12;
    // Changes of a sum of squares that say nothing.
    const ROUNDING: f64 = 1e-15;
    let width = start.len();
    let inside = |i: usize, x: f64| x.clamp(limits[i].0, limits[i].1);
    let mut at: Vec<f64> = (0..width).map(|i| inside(i, start[i])).collect();
    let mut now = errors(&at)?;
    let mut scales = vec![0.0f64; width];
    let (mut damping, mut growth) = (1e-3, 2.0);
    let mut evaluations = 1;
    let mut converged = false;
    let held = |at: &[f64], now: &Errors| -> Vec<bool> {
        let one = |i: usize| {
            let (low, high) = limits[i];
            let slope = now.gradient(i);
            low >= high || (at[i] <= low && slope > 0.0) || (at[i] >= high && slope < 0.0)
        };
        (0..width).map(one).collect()
    };
    while evaluations < most {
        for (i, scale) in scales.iter_mut().enumerate() {
            *scale = scale.max(now.size(i));
        }
        // Parameters without any effect do not move.
        let units: Vec<f64> = (scales.iter())
            .map(|&s| if s > 0.0 { s } else { 1.0 })
            .collect();
        let cost = now.cost();
        let size = (2.0 * cost).sqrt();
        let stopped = held(&at, &now);
        let free: Vec<usize> = (0..width).filter(|&i| !stopped[i]).collect();
        let flat = |&i: &usize| now.gradient(i).abs() <= SMALL * now.size(i) * size;
        if free.iter().all(flat) {
            converged = true;
            break;
        }
        // Parameters that would pass a limit stop there, and the others make up for it.
        let mut moved = vec![0.0; width];
        let mut left = free;
        loop {
            let found = step(&now, &moved, &left, &units, damping);
            let passes = |i: usize, x: f64| inside(i, at[i] + x) != at[i] + x;
            let Some(first) = (left.iter().zip(&found)).position(|(&i, &x)| passes(i, x)) else {
                for (&i, x) in left.iter().zip(found) {
                    moved[i] = x;
                }
                break;
            };
            let i = left.remove(first);
            moved[i] = inside(i, at[i] + found[first]) - at[i];
        }
        let expected: f64 = (now.slopes.iter().zip(&now.values))
            .map(|(row, e)| {
                let line: f64 = row.iter().zip(&moved).map(|(s, x)| s * x).sum();
                -(e + 0.5 * line) * line
            })
            .sum();
        let next: Vec<f64> = (0..width).map(|i| inside(i, at[i] + moved[i])).collect();
        if next == at || expected.abs() <= SMALL * SMALL * cost {
            converged = true;
            break;
        }
        evaluations += 1;
        let tried = errors(&next).ok().filter(|e| e.cost().is_finite());
        let fall = tried.as_ref().map_or(-1.0, |e| cost - e.cost());
        match tried {
            Some(better) if fall > 0.0 && expected > 0.0 => {
                let short = (moved.iter().zip(&at)).all(|(m, x)| m.abs() <= SMALL * x.abs());
                let quality = fall / expected;
                (at, now) = (next, better);
                let excess = 2.0 * quality - 1.0;
                damping *= (1.0 - excess * excess * excess).max(1.0 / 3.0);
                growth = 2.0;
                if short || (fall <= ROUNDING * cost && expected <= ROUNDING * cost) {
                    converged = true;
                    break;
                }
            }
            _ => {
                // Only rounding is left if even tiny steps do not help.
                if expected <= ROUNDING * cost {
                    converged = true;
                    break;
                }
                damping *= growth;
                growth *= 2.0;
                if damping > 1e30 {
                    break;
                }
            }
        }
    }
    let held = held(&at, &now);
    Ok(Solution {
        at,
        errors: now,
        evaluations,
        converged,
        held,
    })
}

/// How parameters that are not held move with errors of size one that are independent: the
/// covariance of their estimates. Infinite for those that the errors do not determine.
pub(crate) fn covariance(solution: &Solution) -> Vec<Vec<f64>> {
    let width = solution.at.len();
    let free: Vec<usize> = (0..width).filter(|&i| !solution.held[i]).collect();
    let sizes: Vec<f64> = free.iter().map(|&i| solution.errors.size(i)).collect();
    let n = free.len();
    let mut rows: Vec<Vec<f64>> = (solution.errors.slopes.iter())
        .map(|row| {
            let one = |(&i, &s): (&usize, &f64)| if s > 0.0 { row[i] / s } else { 0.0 };
            let mut line: Vec<f64> = free.iter().zip(&sizes).map(one).collect();
            line.push(0.0);
            line
        })
        .collect();
    while rows.len() < n {
        rows.push(vec![0.0; n + 1]);
    }
    triangle(&mut rows, n);
    // The inverse of the triangle, column by column.
    let mut inverse = vec![vec![0.0; n]; n];
    for j in 0..n {
        for i in (0..=j).rev() {
            let own = if i == j { 1.0 } else { 0.0 };
            let rest: f64 = (i + 1..=j).map(|k| rows[i][k] * inverse[k][j]).sum();
            let pivot = rows[i][i];
            let pivot = if pivot.abs() < 1e-14 { 1e-14 } else { pivot };
            inverse[i][j] = (own - rest) / pivot;
        }
    }
    let mut result = vec![vec![0.0; width]; width];
    for (a, &i) in free.iter().enumerate() {
        for (b, &j) in free.iter().enumerate() {
            let product: f64 = (0..n).map(|k| inverse[a][k] * inverse[b][k]).sum();
            result[i][j] = if a == b && product > 1e20 {
                f64::INFINITY
            } else {
                product / (sizes[a].max(f64::MIN_POSITIVE) * sizes[b].max(f64::MIN_POSITIVE))
            };
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREE: (f64, f64) = (f64::NEG_INFINITY, f64::INFINITY);

    /// H. H. Rosenbrock's valley, as two errors.
    fn valley(x: &[f64]) -> Result<Errors> {
        Ok(Errors {
            values: vec![10.0 * (x[1] - x[0] * x[0]), 1.0 - x[0]],
            slopes: vec![vec![-20.0 * x[0], 10.0], vec![-1.0, 0.0]],
        })
    }

    /// Four errors of M. J. D. Powell, whose derivatives vanish at the solution.
    fn powell(x: &[f64]) -> Result<Errors> {
        let (r5, r10) = (5f64.sqrt(), 10f64.sqrt());
        let (a, b) = (x[1] - 2.0 * x[2], x[0] - x[3]);
        Ok(Errors {
            values: vec![x[0] + 10.0 * x[1], r5 * (x[2] - x[3]), a * a, r10 * b * b],
            slopes: vec![
                vec![1.0, 10.0, 0.0, 0.0],
                vec![0.0, 0.0, r5, -r5],
                vec![0.0, 2.0 * a, -4.0 * a, 0.0],
                vec![2.0 * r10 * b, 0.0, 0.0, -2.0 * r10 * b],
            ],
        })
    }

    /// Equations (10) of Levenberg (1944), with his weights a, b, c as squared scales and 1/w as
    /// the damping. His inequality (8) says that errors on straight lines then fall.
    #[test]
    fn steps_solve_the_equations_of_levenberg() {
        let errors = powell(&[3.0, -1.0, 0.5, 1.0]).unwrap();
        let scales = [2.0, 10.0, 7.0, 3.0];
        for damping in [1e-3, 0.7, 50.0] {
            let found = step(&errors, &[0.0; 4], &[0, 1, 2, 3], &scales, damping);
            for i in 0..4 {
                let products = (errors.slopes.iter())
                    .map(|r| r[i] * r.iter().zip(&found).map(|(s, x)| s * x).sum::<f64>());
                let left = products.sum::<f64>() + damping * scales[i] * scales[i] * found[i];
                assert!((left + errors.gradient(i)).abs() < 1e-10, "{damping} {i}");
            }
            let line = |(r, e): (&Vec<f64>, &f64)| {
                let moved = r.iter().zip(&found).map(|(s, x)| s * x).sum::<f64>();
                (e + moved) * (e + moved)
            };
            let after: f64 = errors.slopes.iter().zip(&errors.values).map(line).sum();
            assert!(0.5 * after < errors.cost());
        }
    }

    #[test]
    fn known_minima_are_found() {
        let found = solve(&[-1.2, 1.0], &[FREE; 2], 200, &valley).unwrap();
        assert!(found.converged && found.cost() < 1e-28, "{:?}", found.at);
        assert!((found.at[0] - 1.0).abs() < 1e-12 && (found.at[1] - 1.0).abs() < 1e-12);
        let found = solve(&[3.0, -1.0, 0.0, 1.0], &[FREE; 4], 200, &powell).unwrap();
        assert!(found.at.iter().all(|x| x.abs() < 1e-3), "{:?}", found.at);
    }

    /// With x at most 0.5, the valley is lowest at 0.5 and 0.25. An upper limit on y of 0.5
    /// instead leaves one variable, whose best value solves a cubic equation.
    #[test]
    fn limits_hold() {
        let found = solve(&[-1.2, 1.0], &[(-2.0, 0.5), FREE], 200, &valley).unwrap();
        assert!(found.converged && found.held == [true, false]);
        assert!((found.at[0] - 0.5).abs() < 1e-15 && (found.at[1] - 0.25).abs() < 1e-12);
        let found = solve(&[-1.2, 0.0], &[(0.0, 2.0), (-1.0, 0.5)], 200, &valley).unwrap();
        let (x, y) = (found.at[0], found.at[1]);
        assert!(found.held == [false, true] && y == 0.5, "{x} {y}");
        assert!((200.0 * x * (x * x - y) - (1.0 - x)).abs() < 1e-5);
        let found = solve(&[0.3, 1.0], &[(0.3, 0.3), FREE], 200, &valley).unwrap();
        assert!((found.at[1] - 0.09).abs() < 1e-7 && found.at[0] == 0.3);
    }

    /// For straight lines the covariance is that of a regression.
    #[test]
    fn covariance_of_a_line() {
        let times = [0.0, 1.0, 2.0, 5.0];
        let line = |x: &[f64]| {
            Ok(Errors {
                values: times.iter().map(|t| x[0] + x[1] * t - 1.0).collect(),
                slopes: times.iter().map(|&t| vec![1.0, t, 0.0]).collect(),
            })
        };
        let found = solve(&[0.0, 3.0, 7.0], &[FREE; 3], 50, &line).unwrap();
        assert!((found.at[0] - 1.0).abs() < 1e-12 && found.at[1].abs() < 1e-12);
        assert_eq!(found.at[2], 7.0);
        let spread = covariance(&found);
        // Sums: 4 times, 8 in all, squares 30, so the determinant is 4 * 30 - 8 * 8 = 56.
        for (i, j, expected) in [(0, 0, 30.0 / 56.0), (1, 1, 4.0 / 56.0), (0, 1, -8.0 / 56.0)] {
            assert!((spread[i][j] - expected).abs() < 1e-14);
        }
        assert!(spread[2][2].is_infinite());
    }
}
