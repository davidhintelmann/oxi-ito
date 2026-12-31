// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/pricingengines/vanilla/qdfpamericanengine.cpp
// and ql/pricingengines/vanilla/qdplusamericanengine.cpp
// Copyright (C) 2022 Klaus Spanderen

//! The value of an American put with a strike of one over one unit of time.

use oxi_ito_math::{cos, exp, ln, sin_cos};
use std::sync::LazyLock;

use oxi_ito_math::{Factored, Real, gauss_legendre};

use crate::black::black;
use crate::{Error, OptionKind, Result};

/// Below this deviation the price is treated as certain.
const CERTAIN: f64 = 1e-6;

/// Where the boundary is known, and how it is integrated.
///
/// Everything here depends on the scheme only, not on the market. Times run from
/// expiry, on 0 to 1.
#[derive(Debug)]
pub(crate) struct Grid {
    /// Square roots of the times at which the boundary is solved, from 1 down to 0.
    roots: Vec<f64>,
    /// For the integrals of the boundary equation: square roots of the shares of time
    /// passed and left, and the weight.
    inner: Vec<(f64, f64, f64)>,
    /// Interpolation weights of the boundary at each inner point, for one time after
    /// another.
    inner_weights: Vec<f64>,
    /// The same for the integral of the price.
    outer: Vec<(f64, f64, f64)>,
    outer_weights: Vec<f64>,
}

impl Grid {
    fn new(nodes: usize, inner: usize, outer: usize) -> Self {
        let angle = |i: usize| std::f64::consts::PI * i as f64 / nodes as f64;
        let points: Vec<f64> = (0..=nodes).map(|i| cos(angle(i))).collect();
        let mut roots: Vec<f64> = points.iter().map(|z| 0.5 * (1.0 + z)).collect();
        roots[nodes] = 0.0;
        // Barycentric interpolation between Chebyshev points of the second kind.
        let weights = |root: f64| -> Vec<f64> {
            let z = 2.0 * root - 1.0;
            if let Some(at) = points.iter().position(|&p| (p - z).abs() < 1e-15) {
                return (0..=nodes).map(|i| f64::from(u8::from(i == at))).collect();
            }
            let part = |i: usize| {
                let sign = if i.is_multiple_of(2) { 1.0 } else { -1.0 };
                let end = if i == 0 || i == nodes { 0.5 } else { 1.0 };
                sign * end / (z - points[i])
            };
            let sum: f64 = (0..=nodes).map(part).sum();
            (0..=nodes).map(|i| part(i) / sum).collect()
        };
        // With the time passed as a squared sine, the time left is a squared cosine,
        // so both square roots are smooth at both ends.
        let turn = std::f64::consts::FRAC_PI_4;
        let quarter = |(x, w): (f64, f64)| {
            let (sin, cos) = sin_cos(turn * (1.0 + x));
            (sin, cos, turn * w)
        };
        let inner: Vec<_> = gauss_legendre(inner).into_iter().map(quarter).collect();
        let inner_weights = roots[..nodes]
            .iter()
            .flat_map(|root| inner.iter().map(move |p| root * p.1))
            .flat_map(weights)
            .collect();
        let outer: Vec<_> = gauss_legendre(outer).into_iter().map(quarter).collect();
        let outer_weights = outer.iter().flat_map(|p| weights(p.1)).collect();
        Self {
            roots,
            inner,
            inner_weights,
            outer,
            outer_weights,
        }
    }

    pub(crate) fn standard() -> &'static Self {
        static GRID: LazyLock<Grid> = LazyLock::new(|| Grid::new(12, 16, 32));
        &GRID
    }

    pub(crate) fn precise() -> &'static Self {
        static GRID: LazyLock<Grid> = LazyLock::new(|| Grid::new(24, 48, 96));
        &GRID
    }
}

/// A put on a price that starts at `spot`, with a strike of one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Put<T> {
    pub(crate) spot: T,
    /// Rate at which the strike is discounted, over the whole life.
    pub(crate) interest: T,
    /// Rate paid by the underlying, over the whole life.
    pub(crate) income: T,
    /// Standard deviation at expiry.
    pub(crate) deviation: T,
}

fn density<T: Real>(x: T) -> T {
    (x * x * -0.5).exp() * (0.5 * std::f64::consts::FRAC_1_PI).sqrt()
}

/// Market of the boundary, which does not depend on the spot price.
#[derive(Clone, Copy)]
struct Rates<T> {
    interest: T,
    income: T,
    deviation: T,
    /// Logarithm of the boundary just before expiry.
    top: T,
}

/// Result of the boundary equation at one time.
struct Step<T> {
    /// Logarithm of the next boundary.
    next: T,
    top: f64,
    bottom: f64,
    /// Derivative of `next` with respect to the boundary now, apart from its distance
    /// to the boundary at other times.
    by_now: f64,
}

impl<T: Real> Rates<T> {
    /// `d+` and `d-` of a price ratio after a time with this square root.
    fn d(&self, root: T, time: f64, log_ratio: T) -> (T, T) {
        let v = self.deviation * root;
        let plus = (log_ratio + (self.interest - self.income) * time) / v + v * 0.5;
        (plus, plus - v)
    }

    /// The boundary at which the equation of Andersen, Lake and Offengenden
    /// ("High performance American option pricing", 2015) is evaluated, from
    /// transformed values. The transformation makes the boundary smooth in the
    /// square root of time.
    fn log_boundary(&self, transformed: T) -> T {
        if transformed.value() > 0.0 {
            self.top - transformed.sqrt()
        } else {
            self.top
        }
    }

    fn transform(&self, log_boundary: T) -> T {
        let depth = self.top - log_boundary;
        depth * depth
    }

    /// Next value of the boundary at one time, as logarithm. `known` holds the
    /// boundary at the inner points, as logarithms. `slope` is given the derivatives
    /// of the top and bottom of the fraction with respect to each of them.
    fn step(
        &self,
        grid: &Grid,
        root: f64,
        now: T,
        known: &[T],
        mut slope: impl FnMut(f64, f64),
    ) -> Step<T> {
        let time = root * root;
        let (r, q, s) = (self.interest, self.income, self.deviation);
        let v = s * root;
        // Two forms of the same equation. The first also works if both rates are
        // equal, and the second is more stable if they are not.
        let near = (r - q).value().abs() < 0.02 * s.value() * s.value();
        let (mut top, mut bottom) = (T::from(0.0), T::from(0.0));
        for (&(sin, cos, weight), &boundary) in grid.inner.iter().zip(known) {
            let passed = time * sin * sin;
            let (p, m) = self.d(T::from(root * sin), passed, now - boundary);
            let grown = |rate: T| (rate * (time - passed)).exp();
            let span = 2.0 * time * sin * cos * weight;
            let (above, below) = (grown(r), grown(q));
            let (phi_m, phi_p) = (density(m), density(p));
            // Derivatives with respect to `m` and `p`.
            let (by_m, by_p);
            if near {
                let edge = T::from(2.0 * root * cos * weight) / s;
                top += above * edge * phi_m;
                bottom += below * (p.normal_cdf() * span + edge * phi_p);
                by_m = -edge.value() * m.value() * phi_m.value();
                by_p = (span - edge.value() * p.value()) * phi_p.value();
            } else {
                top += above * m.normal_cdf() * span;
                bottom += below * p.normal_cdf() * span;
                by_m = span * phi_m.value();
                by_p = span * phi_p.value();
            }
            let move_by = -1.0 / (v.value() * sin);
            slope(
                r.value() * above.value() * by_m * move_by,
                q.value() * below.value() * by_p * move_by,
            );
        }
        let (plus, minus) = self.d(T::from(root), time, now);
        let (phi_m, phi_p) = (density(minus), density(plus));
        let step = v.value();
        let (top, bottom, top_slope, bottom_slope) = if near {
            (
                phi_m / v + r * top,
                phi_p / v + plus.normal_cdf() + q * bottom,
                -phi_m.value() * minus.value() / (step * step),
                phi_p.value() * (1.0 - plus.value() / step) / step,
            )
        } else {
            (
                minus.normal_cdf() + r * top,
                plus.normal_cdf() + q * bottom,
                phi_m.value() / step,
                phi_p.value() / step,
            )
        };
        Step {
            next: (q - r) * time + (top / bottom).ln(),
            top: top.value(),
            bottom: bottom.value(),
            by_now: top_slope / top.value() - bottom_slope / bottom.value(),
        }
    }

    /// One round over all times, returning transformed boundaries. `slopes` is given
    /// their derivatives with respect to the boundaries that went in, row by row.
    fn round(&self, grid: &Grid, values: &[T], mut slopes: Option<&mut [f64]>) -> Vec<T> {
        let (width, count) = (grid.roots.len(), grid.inner.len());
        let mut sums: Vec<f64> = Vec::with_capacity(count);
        let mut known: Vec<T> = Vec::with_capacity(count);
        let mut parts: Vec<(f64, f64)> = Vec::with_capacity(count);
        let mut result = values.to_vec();
        for (i, &root) in grid.roots[..width - 1].iter().enumerate() {
            let rows = &grid.inner_weights[i * count * width..(i + 1) * count * width];
            sums.clear();
            known.clear();
            parts.clear();
            for row in rows.chunks_exact(width) {
                let transformed = combine(row, values);
                sums.push(transformed.value());
                known.push(self.log_boundary(transformed));
            }
            let now = self.log_boundary(values[i]);
            let step = self.step(grid, root, now, &known, |top, bottom| {
                parts.push((top, bottom));
            });
            let next = step.next;
            // Without a number, the equation says nothing: keep the value.
            if !next.value().is_finite() {
                continue;
            }
            // The boundary never lies above its start.
            if next.value() >= self.top.value() {
                result[i] = 0.0.into();
                continue;
            }
            result[i] = self.transform(next);
            let Some(slopes) = slopes.as_deref_mut() else {
                continue;
            };
            // Slope of the transformed result in its logarithm, and of a logarithm in
            // its transformed value.
            let outer = -2.0 * (self.top - next).value();
            let inner = |transformed: f64| {
                if transformed > 0.0 {
                    -0.5 / transformed.sqrt()
                } else {
                    0.0
                }
            };
            let slopes = &mut slopes[i * width..(i + 1) * width];
            let mut by_now = step.by_now;
            for ((row, &sum), &(top, bottom)) in rows.chunks_exact(width).zip(&sums).zip(&parts) {
                let part = top / step.top - bottom / step.bottom;
                by_now -= part;
                let part = part * inner(sum) * outer;
                for (slope, weight) in slopes.iter_mut().zip(row) {
                    *slope += part * weight;
                }
            }
            slopes[i] += by_now * inner(values[i].value()) * outer;
        }
        result
    }
}

fn combine<T: Real>(weights: &[f64], values: &[T]) -> T {
    let mut sum = T::from(0.0);
    for (&w, &v) in weights.iter().zip(values) {
        sum += v * w;
    }
    sum
}

/// The boundary in plain numbers, and what turns a gap in its equation into a
/// correction, row by row.
struct Solved {
    values: Vec<f64>,
    correction: Vec<f64>,
}

impl Solved {
    /// Corrected boundary, given the result of one more round from `values`.
    fn correct<T: Real>(&self, next: &[T]) -> Vec<T> {
        let gaps: Vec<T> = next
            .iter()
            .zip(&self.values)
            .map(|(&n, &v)| n - v)
            .collect();
        let rows = self.correction.chunks_exact(gaps.len());
        rows.zip(&self.values)
            .map(|(row, &value)| combine(row, &gaps) + value)
            .collect()
    }
}

impl Rates<f64> {
    /// The approximation of M. Li, "Analytical approximations for the critical
    /// stock prices of American options" (2010), known as QD+.
    fn first_guess(&self, time: f64) -> f64 {
        let (r, q) = (self.interest, self.income);
        let variance = self.deviation * self.deviation;
        let v = self.deviation * time.sqrt();
        let (dr, dq) = (exp(-r * time), exp(-q * time));
        let rt = r * time;
        let ratio = if rt.abs() > 1e-5 {
            r / (1.0 - dr)
        } else {
            1.0 / (time * (1.0 - 0.5 * rt * (1.0 - rt / 3.0)))
        };
        let omega = 2.0 * (r - q) / variance - 1.0;
        let root = (omega * omega + 8.0 * ratio / variance).sqrt();
        let lambda = -0.5 * (omega + root);
        let lambda_slope = 2.0 * ratio * ratio / (variance * root);
        let alpha = 2.0 * dr / (variance * (2.0 * lambda + omega));
        let beta = alpha * (ratio + lambda_slope / (2.0 * lambda + omega)) - lambda;
        // The equation and its first two derivatives.
        let equation = |x: f64| {
            let plus = (ln(x) + (r - q) * time) / v + 0.5 * v;
            let minus = plus - v;
            let (above, below) = ((-plus).normal_cdf(), (-minus).normal_cdf());
            let phi = density(plus);
            let european = dr * below - x * dq * above;
            let theta = r * dr * below - q * x * dq * above - variance * x / (2.0 * v) * dq * phi;
            let charm = -dq * (phi * ((r - q) / v - minus / (2.0 * time)) + q * above);
            let gamma = phi * dq / (v * x);
            let color = gamma * (q + (r - q) * plus / v + (1.0 - plus * minus) / (2.0 * time));
            let value = (1.0 - dq * above) * x + alpha * theta / dr - beta * (1.0 - x - european);
            let once =
                1.0 - dq * above + dq / v * phi + beta * (1.0 - dq * above) + alpha / dr * charm;
            let twice =
                dq * (phi / (x * v) - phi * plus / (x * v * v)) + beta * gamma + alpha / dr * color;
            (value, once, twice)
        };
        let top = exp(self.top);
        let mut x = top;
        for _ in 0..20 {
            let (value, once, twice) = equation(x);
            let step = value / once / (1.0 - 0.5 * value * twice / (once * once));
            let next = if step.is_finite() { x - step } else { 0.5 * x };
            // Stay in the range where a boundary can be.
            let next = next.clamp(0.1 * x, top);
            if (next - x).abs() < 1e-8 * x {
                return next;
            }
            x = next;
        }
        x
    }

    fn solve(&self, grid: &Grid) -> Solved {
        let start = |&root: &f64| {
            if root == 0.0 {
                0.0
            } else {
                self.transform(ln(self.first_guess(root * root)))
            }
        };
        let width = grid.roots.len();
        let mut solved = Solved {
            values: grid.roots.iter().map(start).collect(),
            correction: vec![0.0; width * width],
        };
        for _ in 0..MOST_ROUNDS {
            let mut slopes = vec![0.0; width * width];
            let next = self.round(grid, &solved.values, Some(&mut slopes));
            // Newton's method on all times at once.
            for (i, slope) in slopes.iter_mut().enumerate() {
                *slope = f64::from(u8::from(i % (width + 1) == 0)) - *slope;
            }
            solved.correction = inverse(width, slopes);
            let mut corrected = solved.correct(&next);
            let mut most = 0.0f64;
            for ((new, &plain), &old) in corrected.iter_mut().zip(&next).zip(&solved.values) {
                if !(*new >= 0.0 && new.is_finite()) {
                    *new = plain;
                }
                most = most.max((new.sqrt() - old.sqrt()).abs());
            }
            solved.values = corrected;
            // The next correction would be about the square of this one.
            if most < 1e-6 {
                break;
            }
        }
        solved
    }
}

/// Inverse of a matrix, or no change if there is none.
fn inverse(size: usize, cells: Vec<f64>) -> Vec<f64> {
    let unit = |i: usize, j: usize| f64::from(u8::from(i == j));
    let factored = Factored::new(size, cells);
    let mut result = vec![0.0; size * size];
    for j in 0..size {
        let column: Vec<[f64; 1]> = (0..size).map(|i| [unit(i, j)]).collect();
        let solved = factored
            .as_ref()
            .map_or_else(|| column.clone(), |f| f.solve(&column));
        for (i, [x]) in solved.into_iter().enumerate() {
            result[i * size + j] = x;
        }
    }
    result
}

/// Most rounds of Newton's method. Three or four are usual.
const MOST_ROUNDS: usize = 12;

/// Value of an American put with a strike of one, or `None` if exercise is best now.
pub(crate) fn american_put<T: Real>(put: &Put<T>, grid: &Grid) -> Result<Option<T>> {
    let &Put {
        spot,
        interest: r,
        income: q,
        deviation: s,
    } = put;
    let european = || {
        let forward = spot * (r - q).exp();
        black(OptionKind::Put, forward, 1.0, s, (-r).exp())
    };
    if r.value() <= 0.0 && r.value() <= q.value() {
        // Waiting always earns more than the strike would.
        return Ok(Some(european()));
    }
    if r.value() < 0.0 {
        return Err(Error::Unsupported(
            "early exercise pays only between two prices, because both rates are negative; \
             this needs the FiniteDifferenceEngine"
                .into(),
        ));
    }
    if s.value() < CERTAIN {
        return Ok(Some(certain(put)));
    }
    let top = if q.value() > r.value() {
        (r / q).ln()
    } else {
        T::from(0.0)
    };
    let rates = Rates {
        interest: r,
        income: q,
        deviation: s,
        top,
    };
    // Solve in plain numbers. One more round and correction in the number type then
    // gives the derivatives of the solution.
    let plain = Rates {
        interest: r.value(),
        income: q.value(),
        deviation: s.value(),
        top: top.value(),
    };
    let solved = plain.solve(grid);
    let fixed: Vec<T> = solved.values.iter().map(|&v| v.into()).collect();
    let values = solved.correct(&rates.round(grid, &fixed, None));
    if ln(spot.value()) <= rates.log_boundary(values[0]).value() {
        return Ok(None);
    }

    let width = grid.roots.len();
    let boundary = grid.outer_weights.chunks_exact(width);
    let log_spot = spot.ln();
    let mut premium = T::from(0.0);
    for (&(root, cos, weight), boundary) in grid.outer.iter().zip(boundary) {
        let boundary = rates.log_boundary(combine(boundary, &values));
        let time = root * root;
        let (plus, minus) = rates.d(T::from(root), time, log_spot - boundary);
        let gain = r * (-r * time).exp() * (-minus).normal_cdf()
            - q * spot * (-q * time).exp() * (-plus).normal_cdf();
        premium += gain * (2.0 * root * cos * weight);
    }
    Ok(Some(if premium.value() > 0.0 {
        european() + premium
    } else {
        european()
    }))
}

/// Value if the price is certain: exercise at the best time.
fn certain<T: Real>(put: &Put<T>) -> T {
    let (r, q) = (put.interest, put.income);
    let at = |time: f64| (-r * time).exp() - put.spot * (-q * time).exp();
    let mut times = vec![0.0, 1.0];
    let ratio = (r / (q * put.spot)).value();
    if ratio > 0.0 {
        let best = ln(ratio) / (r - q).value();
        if best > 0.0 && best < 1.0 {
            times.push(best);
        }
    }
    let mut value = T::from(0.0);
    for time in times {
        let gain = at(time);
        if gain.value() > value.value() {
            value = gain;
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxi_ito_math::Curved;
    use proptest::prelude::*;

    fn lift(put: &Put<f64>) -> Put<Curved<4>> {
        Put {
            spot: Curved::variable(put.spot, 0),
            interest: Curved::variable(put.interest, 1),
            income: Curved::variable(put.income, 2),
            deviation: Curved::variable(put.deviation, 3),
        }
    }

    /// L. Andersen, M. Lake and D. Offengenden, "High performance American option
    /// pricing" (2015), tables 1 and 2, as cited in QuantLib's
    /// `testAndersenLakeHighPrecisionExample`.
    #[test]
    fn published_premiums() {
        for (interest, premium) in [(0.05, 0.1069527), (0.075, 0.3671111)] {
            let (income, deviation) = (0.05, 0.25);
            let put = Put {
                spot: 1.0,
                interest,
                income,
                deviation,
            };
            let forward = (interest - income).exp();
            let european = black(OptionKind::Put, forward, 1.0, deviation, (-interest).exp());
            for (grid, tolerance) in [(Grid::standard(), 1e-5), (Grid::precise(), 1e-7)] {
                let ours = 100.0 * (american_put(&put, grid).unwrap().unwrap() - european);
                assert!(
                    (ours - premium).abs() < tolerance,
                    "{ours} is not {premium}"
                );
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(300))]
        #[test]
        fn standard_grid_agrees_with_the_precise_one(
            years in 0.003f64..15.0, log_spot in -0.7f64..0.7, rate in 0.0f64..0.12,
            yielded in -0.05f64..0.12, volatility in 0.03f64..0.9,
        ) {
            let put = Put {
                spot: log_spot.exp(),
                interest: rate * years,
                income: yielded * years,
                deviation: volatility * years.sqrt(),
            };
            let solve = |grid| american_put(&lift(&put), grid).unwrap();
            let (Some(ours), Some(best)) = (solve(Grid::standard()), solve(Grid::precise())) else {
                return Ok(());
            };
            let plain = american_put(&put, Grid::standard()).unwrap();
            prop_assert_eq!(Some(ours.value()), plain);
            let gap = (ours.value() - best.value()).abs();
            prop_assert!(gap < 3e-6, "{} is not {}", ours.value(), best.value());
            // Greeks jump on the boundary, so stay clear of it.
            if (best.value() - (1.0 - put.spot)).abs() > 1e-4 {
                for (a, b) in ours.slopes().into_iter().zip(best.slopes()) {
                    // Of 14,000 inputs, the largest gap was 1.1e-3, for volatilities of about
                    // 0.05 over many years. All but one in a thousand were below 1e-4.
                    prop_assert!((a - b).abs() < 3e-3, "slopes {} and {}", a, b);
                }
            }
        }
    }
}
