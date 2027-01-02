// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from M. Henrard, "Explicit bond option and swaption formula in
// Heath-Jarrow-Morton one factor model" (2003), theorem 3 and the remarks after it.

//! Options on payments whose values all move with one normal variable.

use oxi_ito_math::{Real, exp, ln, normal_density};

use crate::{Error, Result};

/// A payment whose value is `amount` today and, when the option expires, changes by a factor
/// `exp(-loading x - loading^2 v / 2)`, where `x` is normal with variance `v`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Flow<T> {
    pub(crate) amount: T,
    pub(crate) loading: T,
    /// First two derivatives of the amount by a parallel move of all rates.
    pub(crate) moves: [f64; 2],
}

impl<T: Real> Flow<T> {
    /// A payment whose value falls by `years` times itself for each unit of rate.
    pub(crate) fn new(amount: T, loading: T, years: f64) -> Self {
        let value = amount.value();
        Self {
            amount,
            loading,
            moves: [-years * value, years * years * value],
        }
    }
}

/// The right to receive all flows together, if their sum is above zero.
#[derive(Debug, Clone)]
pub(crate) struct Claim<T> {
    pub(crate) flows: Vec<Flow<T>>,
    pub(crate) variance: T,
    /// How many such rights there are.
    pub(crate) count: f64,
}

/// Value of a claim, and its derivatives by a parallel move of rates.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Worth {
    pub(crate) npv: f64,
    pub(crate) delta: f64,
    pub(crate) gamma: f64,
}

/// A part of the sum: its value today and its loading times the standard deviation.
type Part = (f64, f64);

/// Value of the sum for a standard normal variable of `z`, with its derivative.
fn sum(parts: &[Part], z: f64) -> (f64, f64) {
    let (mut value, mut slope) = (0.0, 0.0);
    for &(amount, g) in parts {
        let one = amount * exp(-g * (z + 0.5 * g));
        value += one;
        slope -= g * one;
    }
    (value, slope)
}

/// How often the amounts change sign in the order of their loadings. A sum of exponentials has
/// no more zeros than that (Descartes' rule).
fn sign_changes(parts: &[Part]) -> usize {
    let mut sorted = parts.to_vec();
    sorted.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut merged: Vec<Part> = Vec::with_capacity(sorted.len());
    for (amount, g) in sorted {
        match merged.last_mut() {
            Some(last) if g - last.1 <= 1e-13 => last.0 += amount,
            _ => merged.push((amount, g)),
        }
    }
    let signs = merged.iter().map(|m| m.0).filter(|m| *m != 0.0);
    let signs: Vec<bool> = signs.map(|m| m > 0.0).collect();
    signs.windows(2).filter(|w| w[0] != w[1]).count()
}

/// The zero between two points at which the sum has different signs.
fn zero(parts: &[Part], mut low: f64, mut high: f64, rising: bool) -> Result<f64> {
    let mut z = 0.0f64.clamp(low, high);
    for _ in 0..200 {
        let (value, slope) = sum(parts, z);
        if value == 0.0 {
            return Ok(z);
        }
        if (value > 0.0) == rising {
            high = z;
        } else {
            low = z;
        }
        let mut next = z - value / slope;
        // Also if it is not a number.
        if !(next > low && next < high) {
            next = 0.5 * (low + high);
        }
        if (next - z).abs() <= 1e-13 * (1.0 + z.abs()) {
            return Ok(next);
        }
        z = next;
    }
    Err(Error::NoConvergence(
        "found no rate at which the option is at the money".to_owned(),
    ))
}

/// Where the sum is above zero, for a standard normal variable.
fn regions(parts: &[Part]) -> Result<Vec<(f64, f64)>> {
    const ALL: (f64, f64) = (f64::NEG_INFINITY, f64::INFINITY);
    let whole = |is_above: bool| Ok(if is_above { vec![ALL] } else { Vec::new() });
    if let &[(a, g), (b, h)] = parts {
        if g == h || a == 0.0 || b == 0.0 || (a > 0.0) == (b > 0.0) {
            return whole(a + b > 0.0);
        }
        let at = (ln(-a / b) - 0.5 * (g * g - h * h)) / (g - h);
        // The smaller loading counts more for high numbers.
        let above = (a > 0.0) == (g < h);
        return Ok(vec![if above { (at, ALL.1) } else { (ALL.0, at) }]);
    }
    // Beyond this, no flow is worth anything.
    let reach = parts
        .iter()
        .map(|p| p.1.abs())
        .fold(10.0f64, |a, g| a.max(10.0 + g));
    let least = sum(parts, -reach).0;
    let most = sum(parts, reach).0;
    if !(least.is_finite() && most.is_finite()) {
        return Err(Error::OutOfRange(
            "the volatility and reversion of the model move rates beyond all bounds".to_owned(),
        ));
    }
    let pieces = match sign_changes(parts) {
        0 => return whole(most > 0.0),
        1 => 1,
        // More zeros are possible but rare.
        _ => 48,
    };
    let mut found = Vec::new();
    let mut start = (least > 0.0).then_some(ALL.0);
    let (mut low, mut before) = (-reach, least);
    for i in 1..=pieces {
        let high = reach * (2.0 * f64::from(i) / f64::from(pieces) - 1.0);
        let value = if i == pieces {
            most
        } else {
            sum(parts, high).0
        };
        if (value > 0.0) != (before > 0.0) {
            let at = zero(parts, low, high, value > 0.0)?;
            match start.take() {
                Some(from) => found.push((from, at)),
                None => start = Some(at),
            }
        }
        (low, before) = (high, value);
    }
    found.extend(start.map(|from| (from, ALL.1)));
    Ok(found)
}

/// Probability that a standard normal variable lies in a region, once it is moved by `by`.
fn share<T: Real>((low, high): (f64, f64), by: T) -> T {
    match (low.is_finite(), high.is_finite()) {
        (false, false) => T::from(1.0),
        (true, false) => (-(by + low)).normal_cdf(),
        (false, true) => (by + high).normal_cdf(),
        _ => (by + high).normal_cdf() - (by + low).normal_cdf(),
    }
}

impl<T: Real> Claim<T> {
    fn parts(&self) -> (f64, Vec<Part>) {
        let root = self.variance.value().max(0.0).sqrt();
        let part = |f: &Flow<T>| (f.amount.value(), f.loading.value() * root);
        (root, self.flows.iter().map(part).collect())
    }

    /// Value in any number type.
    pub(crate) fn value(&self) -> Result<T> {
        let (root, parts) = self.parts();
        let mut total = T::from(0.0);
        if root == 0.0 {
            for flow in &self.flows {
                total += flow.amount;
            }
        } else {
            let root = self.variance.sqrt();
            // The flows are worth nothing together at the ends of each region, so that these need
            // no derivatives.
            for region in regions(&parts)? {
                for flow in &self.flows {
                    total += flow.amount * share(region, flow.loading * root);
                }
            }
        }
        if !total.value().is_finite() {
            return Err(Error::OutOfRange(
                "the model has no finite value for this option".to_owned(),
            ));
        }
        // Less than nothing is rounding, or an option that is not exercised.
        Ok(if total.value() > 0.0 {
            total * self.count
        } else {
            T::from(0.0)
        })
    }
}

impl Claim<f64> {
    /// Value with its derivatives by a parallel move of rates.
    pub(crate) fn worth(&self) -> Result<Worth> {
        let npv = self.value()?;
        if npv == 0.0 {
            return Ok(Worth::default());
        }
        let (root, parts) = self.parts();
        let regions = match root {
            0.0 => vec![(f64::NEG_INFINITY, f64::INFINITY)],
            _ => regions(&parts)?,
        };
        let (mut delta, mut gamma) = (0.0, 0.0);
        for region in regions {
            for (flow, part) in self.flows.iter().zip(&parts) {
                let share = share(region, part.1);
                delta += flow.moves[0] * share;
                gamma += flow.moves[1] * share;
            }
            // The ends of the region move too.
            for (end, sign) in [(region.0, -1.0), (region.1, 1.0)] {
                if !end.is_finite() {
                    continue;
                }
                let moved = self.flows.iter().zip(&parts);
                let moved = moved.map(|(f, p)| f.moves[0] * exp(-p.1 * (end + 0.5 * p.1)));
                let by_rate: f64 = moved.sum();
                let by_end = sum(&parts, end).1;
                gamma -= sign * normal_density(end) * by_rate * by_rate / by_end;
            }
        }
        Ok(Worth {
            npv,
            delta: delta * self.count,
            gamma: gamma * self.count,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn claim(flows: &[(f64, f64)], variance: f64) -> Claim<f64> {
        let flow = |&(amount, loading): &(f64, f64)| Flow::new(amount, loading, 0.0);
        Claim {
            flows: flows.iter().map(flow).collect(),
            variance,
            count: 1.0,
        }
    }

    /// The average of the positive part, by Simpson's rule between the points where it starts
    /// and ends, which are found without the code under test.
    fn integral(flows: &[(f64, f64)], variance: f64) -> f64 {
        let root = variance.sqrt();
        let paid = |z: f64| -> f64 {
            let one = |&(c, g): &(f64, f64)| c * exp(-g * root * (z + 0.5 * g * root));
            flows.iter().map(one).sum()
        };
        let mut ends = vec![-12.0];
        for i in 0..2_400 {
            let (mut low, mut high) = (f64::from(i) * 0.01 - 12.0, f64::from(i) * 0.01 - 11.99);
            let above = paid(low) > 0.0;
            if above == (paid(high) > 0.0) {
                continue;
            }
            for _ in 0..60 {
                let middle = 0.5 * (low + high);
                if (paid(middle) > 0.0) == above {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            ends.push(low);
        }
        ends.push(12.0);
        let n = 60_000;
        let part = |w: &[f64]| {
            if paid(0.5 * (w[0] + w[1])) <= 0.0 {
                return 0.0;
            }
            let step = (w[1] - w[0]) / f64::from(n);
            let at = |i: i32| {
                let z = w[0] + step * f64::from(i);
                let weight = match i {
                    0 => 1.0,
                    i if i == n => 1.0,
                    i if i % 2 == 1 => 4.0,
                    _ => 2.0,
                };
                weight * normal_density(z) * paid(z)
            };
            (0..=n).map(at).sum::<f64>() * step / 3.0
        };
        ends.windows(2).map(part).sum()
    }

    #[test]
    fn options_are_worth_the_average_of_what_they_pay() {
        let cases: [&[(f64, f64)]; 5] = [
            &[(1.0, 0.0), (-0.98, 1.0)],
            &[(-1.0, 0.0), (0.03, 1.0), (0.03, 2.0), (1.01, 3.0)],
            &[(1.0, 0.0), (-0.03, 1.0), (-0.03, 2.0), (-0.9, 3.0)],
            // Above zero in the middle, and on both sides.
            &[(-1.0, -4.0), (2.02, 0.0), (-1.0, 4.0)],
            &[(1.0, -4.0), (-2.05, 0.0), (1.0, 4.0)],
        ];
        for flows in cases {
            for variance in [1e-4, 4e-3, 0.05] {
                let found = claim(flows, variance).value().unwrap();
                let expected = integral(flows, variance);
                assert!(
                    (found - expected).abs() < 1e-13,
                    "{flows:?}, {variance}: {found} and {expected}"
                );
            }
        }
    }

    #[test]
    fn nothing_random_leaves_what_is_paid_now() {
        assert_eq!(
            claim(&[(1.0, 0.0), (-0.9, 1.0)], 0.0).value().unwrap(),
            1.0 - 0.9
        );
        assert_eq!(claim(&[(0.9, 0.0), (-1.0, 1.0)], 0.0).value().unwrap(), 0.0);
    }

    #[test]
    fn endless_moves_are_reported() {
        let wild = claim(&[(1.0, 0.0), (-1.0, 1e3), (-1.0, 2e3)], 1.0);
        assert!(matches!(wild.value(), Err(Error::OutOfRange(_))));
    }
}
