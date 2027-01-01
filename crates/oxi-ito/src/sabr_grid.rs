// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from P. Hagan and D. Kumar, "Arbitrage Free SABR" (2013), and
// F. Le Floc'h and G. Kennedy, "Finite difference techniques for arbitrage-free SABR" (2017), for the
// cells and the steps in time, which are those of J. Lawson and D. Swayne (1976).

//! Distribution of a rate in the SABR model.

use std::f64::consts::SQRT_2;

use oxi_ito_math::Real;

use crate::sabr::{Parameters, power_distance, stretch};
use crate::{Error, Result};

/// Standard deviations on each side of the forward rate. The first that works is used, because the
/// highest rates of some models are beyond all numbers. Le Floc'h and Kennedy use 4.
const WIDTHS: [f64; 4] = [6.0, 5.0, 4.0, 3.0];
/// Cells across the grid.
const CELLS: usize = 400;
/// Steps in time.
const STEPS: u32 = 20;

/// `(exp(x) - 1) / x`, without loss of digits near zero.
pub(crate) fn growth<T: Real>(x: T) -> T {
    if x.value().abs() < 0.02 {
        let mut sum = T::from(1.0);
        for n in (2..9).rev() {
            sum = sum * x / f64::from(n) + 1.0;
        }
        return sum;
    }
    (x.exp() - 1.0) / x
}

/// `ln(1 + x) / x`, without loss of digits near zero.
fn logarithm<T: Real>(x: T) -> T {
    if x.value().abs() < 0.01 {
        let mut sum = T::from(0.0);
        for n in (1..10).rev() {
            sum = -(sum * x) + 1.0 / f64::from(n);
        }
        return sum;
    }
    (x + 1.0).ln() / x
}

/// Probabilities of ranges of a rate, within which it is distributed evenly, and of both ends.
#[derive(Debug, Clone)]
pub(crate) struct Density<T> {
    edges: Vec<T>,
    masses: Vec<T>,
    low: T,
    high: T,
    forward: f64,
    width: f64,
}

/// The rate at which the integral of one over its volatility is `x`.
fn rate<T: Real>(p: &Parameters<T>, x: T) -> T {
    let a = p.nu * x;
    let (up, down) = (growth(a), growth(-a));
    let y = (up + down + p.rho * (up - down)) * x * 0.5;
    if p.beta.value() == 0.0 {
        return p.forward + p.alpha * y;
    }
    let rest = -p.beta + 1.0;
    let s = p.alpha * y * (-(rest * p.forward.ln())).exp();
    if (rest * s).value() <= -1.0 {
        return T::from(0.0);
    }
    p.forward * (s * logarithm(rest * s)).exp()
}

fn too_wide(nu: f64, years: f64) -> Error {
    Error::OutOfRange(format!(
        "a SABR model with nu {nu} over {years} years is too wide for the grid"
    ))
}

/// The first result for the widths to try that is no error, or else the last error.
pub(crate) fn widest<R>(of: impl Fn(f64) -> Result<R>) -> Result<R> {
    let mut result = of(WIDTHS[0]);
    for &sides in &WIDTHS[1..] {
        if result.is_ok() {
            break;
        }
        result = of(sides);
    }
    result
}

impl<T: Real> Density<T> {
    /// Limits of cells that are equally wide when measured in standard deviations, and the cell
    /// in whose middle the forward rate is. With a floor, rates end at zero.
    pub(crate) fn edges(
        p: &Parameters<T>,
        floor: bool,
        years: f64,
        (sides, cells): (f64, usize),
    ) -> Result<(Vec<T>, usize)> {
        let reach = sides * years.sqrt();
        let nu = p.nu.value();
        // Where the rate is zero. The cells move with it, so their limits have derivatives too.
        let lowest = if !floor || p.beta.value() == 1.0 {
            T::from(f64::INFINITY)
        } else {
            let rest = -p.beta + 1.0;
            let y = (rest * p.forward.ln()).exp() / (p.alpha * rest);
            y * stretch(p.nu * y, p.rho)
        };
        let down = if lowest.value() < reach {
            lowest
        } else {
            T::from(reach)
        };
        let all = reach + down.value();
        let place = ((down.value() / all * cells as f64 + 0.5).round() as usize).max(3);
        let wide = down / (place as f64 - 0.5);
        let count = (all / wide.value()).ceil();
        if count.is_nan() || count > 50.0 * cells as f64 {
            return Err(Error::OutOfRange(
                "the forward rate is too close to the lowest rate of the SABR model".to_owned(),
            ));
        }
        let mut edges: Vec<T> = (0..=count as usize)
            .map(|i| rate(p, wide * i as f64 - down))
            .collect();
        if lowest.value() <= reach {
            edges[0] = T::from(0.0);
        }
        let rising = edges.windows(2).all(|w| w[0].value() < w[1].value());
        if !rising || !edges[edges.len() - 1].value().is_finite() {
            return Err(too_wide(nu, years));
        }
        Ok((edges, place - 1))
    }

    pub(crate) fn new(p: &Parameters<T>, floor: bool, years: f64) -> Result<Self> {
        widest(|sides| Self::within(p, floor, years, sides))
    }

    /// The distribution up to some standard deviations from the forward rate.
    fn within(p: &Parameters<T>, floor: bool, years: f64, sides: f64) -> Result<Self> {
        let (edges, place) = Self::edges(p, floor, years, (sides, CELLS))?;
        let count = edges.len() - 1;
        let zero = T::from(0.0);
        let centres: Vec<T> = edges.windows(2).map(|w| (w[0] + w[1]) * 0.5).collect();
        // Half the variance per year of each cell, and how fast it grows.
        let mut speeds = Vec::with_capacity(count);
        for &centre in &centres {
            let (y, level, slope) = if p.beta.value() == 0.0 {
                ((centre - p.forward) / p.alpha, T::from(1.0), zero)
            } else {
                let rest = -p.beta + 1.0;
                let size = p.forward.ln();
                let log = (centre / p.forward).ln();
                let y = power_distance(p.forward, centre, rest) * (rest * size).exp() / p.alpha;
                let slope = p.beta * growth(p.beta * log) / growth(log) * (-(rest * size)).exp();
                (y, (p.beta * centre.ln()).exp(), slope)
            };
            let away = p.nu * y;
            let own = p.alpha * level;
            let spread = away * away + p.rho * away * 2.0 + 1.0;
            speeds.push((own * own * spread * 0.5, p.rho * p.nu * p.alpha * slope));
        }
        let widths: Vec<T> = edges.windows(2).map(|w| w[1] - w[0]).collect();
        // One over the distance between centres, and from the outer ones to the ends.
        let mut gaps = Vec::with_capacity(count + 1);
        for i in 0..=count {
            let low = if i == 0 { edges[0] } else { centres[i - 1] };
            let high = if i == count { edges[count] } else { centres[i] };
            gaps.push(T::from(1.0) / (high - low));
        }

        let mut masses = vec![zero; count];
        // The mean must be the forward rate, so its cell shares with a neighbour.
        let other = if centres[place].value() > p.forward.value() {
            place - 1
        } else {
            place + 1
        };
        let share = (p.forward - centres[place]) / (centres[other] - centres[place]);
        masses[other] = share;
        masses[place] = -share + 1.0;
        let (mut low, mut high) = (zero, zero);

        let step = years / f64::from(STEPS);
        let part = 1.0 - 0.5 * SQRT_2;
        let mut scratch = vec![zero; count];
        // How fast each cell empties during an implicit step, and its growth until the next such
        // step: to the second within a step, and from there to the first of the next.
        let mut paces = Vec::with_capacity(count);
        let mut growths = Vec::with_capacity(count);
        for (&(speed, growing), &width) in speeds.iter().zip(&widths) {
            let within = (growing * (part * step)).exp();
            let between = (growing * ((1.0 - part) * step)).exp();
            paces.push(speed * within / width * (part * step));
            growths.push((within, between));
        }
        // One implicit step. Returns what reaches both ends.
        let mut advance = |masses: &mut [T], paces: &[T]| -> (T, T) {
            let pace = |i: usize| paces[i];
            // Thomas's algorithm. Off the diagonal of row i are minus pace(i - 1) gap(i) and
            // minus pace(i + 1) gap(i + 1).
            let mut before = zero;
            let mut now = pace(0);
            for i in 0..count {
                let next = if i + 1 < count { pace(i + 1) } else { zero };
                let mut own = now * (gaps[i] + gaps[i + 1]) + 1.0;
                let mut right = masses[i];
                if i > 0 {
                    let left = before * gaps[i];
                    own = own - left * scratch[i - 1];
                    right += left * masses[i - 1];
                }
                let over = T::from(1.0) / own;
                scratch[i] = next * gaps[i + 1] * over;
                masses[i] = right * over;
                (before, now) = (now, next);
            }
            for i in (0..count - 1).rev() {
                masses[i] += scratch[i] * masses[i + 1];
            }
            (
                pace(0) * masses[0] * gaps[0],
                pace(count - 1) * masses[count - 1] * gaps[count],
            )
        };
        for _ in 0..STEPS {
            let mut first = masses;
            let one = advance(&mut first, &paces);
            for (pace, growth) in paces.iter_mut().zip(&growths) {
                *pace *= growth.0;
            }
            let mut second = first.clone();
            let two = advance(&mut second, &paces);
            for (pace, growth) in paces.iter_mut().zip(&growths) {
                *pace *= growth.1;
            }
            // Goes on in a straight line from both to the end of the step.
            let join = |a: T, b: T| b * (SQRT_2 + 1.0) - a * SQRT_2;
            low += join(one.0, one.0 + two.0);
            high += join(one.1, one.1 + two.1);
            masses = first
                .iter()
                .zip(&second)
                .map(|(&a, &b)| join(a, b))
                .collect();
        }
        let width = (speeds[place].0.value() * 2.0 * years).sqrt();
        if !(low + high).value().is_finite() || masses.iter().any(|m| !m.value().is_finite()) {
            return Err(too_wide(p.nu.value(), years));
        }
        Ok(Self {
            edges,
            masses,
            low,
            high,
            forward: p.forward.value(),
            width,
        })
    }

    /// About one standard deviation of the rate.
    pub(crate) fn width(&self) -> f64 {
        self.width
    }

    /// Value of a call from the forward rate up, and of a put below, with its derivative by strike.
    pub(crate) fn option(&self, strike: f64) -> (T, f64) {
        let last = self.edges.len() - 1;
        let call = strike >= self.forward;
        let (end, mass) = if call {
            (self.edges[last], self.high)
        } else {
            (self.edges[0], self.low)
        };
        let sign = if call { 1.0 } else { -1.0 };
        let gain = (end - strike) * sign;
        let (mut value, mut chance) = (T::from(0.0), 0.0);
        if gain.value() > 0.0 {
            value += gain * mass;
            chance += mass.value();
        }
        for (edges, &mass) in self.edges.windows(2).zip(&self.masses) {
            // Distances of the near and the far end of the cell from the strike.
            let (near, far) = if call {
                (edges[0] - strike, edges[1] - strike)
            } else {
                (-edges[1] + strike, -edges[0] + strike)
            };
            if far.value() <= 0.0 {
                continue;
            }
            if near.value() >= 0.0 {
                value += mass * (near + far) * 0.5;
                chance += mass.value();
            } else {
                let share = far / (far - near);
                value += mass * share * far * 0.5;
                chance += (mass * share).value();
            }
        }
        (value, -sign * chance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Probabilities add up to one, the mean is the forward rate, and none is negative.
    #[test]
    fn probabilities_add_up() {
        for (forward, alpha, beta, nu, rho) in [
            (0.03, 0.04, 0.5, 0.4, -0.2),
            (0.03, 0.3, 1.0, 0.0, 0.0),
            (0.002, 0.04, 0.5, 0.8, 0.5),
            (-0.01, 0.01, 0.0, 0.5, -0.7),
            (1.0, 0.35, 0.25, 1.0, -0.1),
        ] {
            let p = Parameters {
                forward,
                alpha,
                beta,
                nu,
                rho,
            };
            for years in [0.01, 1.0, 30.0] {
                let found = Density::<f64>::new(&p, beta > 0.0, years).unwrap();
                let (first, last) = (found.edges[0], found.edges[found.edges.len() - 1]);
                let mut sum = found.low + found.high;
                let mut mean = found.low * first + found.high * last;
                for (w, m) in found.edges.windows(2).zip(&found.masses) {
                    sum += m;
                    mean += m * 0.5 * (w[0] + w[1]);
                    assert!(*m > -1e-12, "{m} {p:?} {years}");
                }
                assert!((sum - 1.0).abs() < 1e-11, "{sum} {p:?} {years}");
                let size = found.width.max(forward.abs());
                assert!(
                    (mean - forward).abs() < 1e-10 * size,
                    "{mean} {p:?} {years}"
                );
                assert!(found.low >= 0.0 && found.high >= 0.0);
            }
        }
    }
}
