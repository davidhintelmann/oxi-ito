// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Finite differences for claims that remember more than the current price: its highest or
//! lowest value so far, or an average.
//!
//! All values of one step solve the same equations, which are eliminated only once.

use oxi_ito_math::Real;
use oxi_ito_math::{exp, ln, powf};

use crate::OptionKind;
use crate::Result;
use crate::finite_difference::Profile;
use crate::grid::{Mesh, Rows, Step};

/// What a claim remembers of past prices.
#[derive(Debug, Clone)]
pub(crate) enum Course {
    Extreme(Extreme),
    Average(Average),
}

/// A claim on the highest or lowest price. It pays a line in the last price, and how far
/// prices get beyond a level.
#[derive(Debug, Clone)]
pub(crate) struct Extreme {
    /// 1 for the highest price, and -1 for the lowest.
    pub(crate) side: f64,
    pub(crate) level: f64,
    /// Whether the level is the spot price and moves with it.
    pub(crate) trails: bool,
    pub(crate) daily: bool,
    /// Constant and slope of the line.
    pub(crate) line: (f64, f64),
}

/// An option on an average.
#[derive(Debug, Clone)]
pub(crate) struct Average {
    pub(crate) kind: OptionKind,
    pub(crate) strike: f64,
    pub(crate) geometric: bool,
    /// Number of prices, with those already known.
    pub(crate) count: f64,
    /// Sum of the known prices or, for a geometric average, of their logarithms.
    pub(crate) known: f64,
    /// Days until the prices still to come. The first can be 0.
    pub(crate) days: Vec<i32>,
}

/// Chances, discounted, that no level is touched, by level and node. Each level is a node.
/// `side` is that of [`Extreme`].
pub(crate) fn untouched<T: Real>(
    mesh: &Mesh,
    steps: &[Step<T>],
    side: f64,
    daily: bool,
    levels: &[usize],
) -> Vec<Vec<T>> {
    let count = mesh.len();
    let upwards = side > 0.0;
    // Share of the prices around a node that are not beyond a level once they fall by a
    // dividend.
    let inside = |level: usize, i: usize, drop: f64| {
        let limit = mesh.prices[level] + drop;
        let (low, high) = mesh.cell(i);
        let below = ((limit - low) / (high - low)).clamp(0.0, 1.0);
        if upwards { below } else { 1.0 - below }
    };
    let look = |level: usize, values: &mut [T], drop: f64| {
        for (i, x) in values.iter_mut().enumerate() {
            *x = *x * inside(level, i, drop);
        }
    };
    // Prices on the other side of a level that always counts.
    let pin = |level: usize, values: &mut [T]| {
        let gone = if upwards { level..count } else { 0..level + 1 };
        values[gone].fill(T::from(0.0));
    };
    let mut all = vec![vec![T::from(1.0); count]; levels.len()];
    for (k, step) in steps.iter().enumerate().rev() {
        let shared = Rows::new(mesh, step).eliminated(upwards);
        let (is_last, drop) = (k + 1 == steps.len(), step.event.drop);
        for (&level, values) in levels.iter().zip(&mut all) {
            // Values jump at the level only after a look, so take the dividend first.
            if drop > 0.0 && !is_last {
                *values = mesh.dropped(values, drop);
            }
            if if daily {
                step.event.look
            } else {
                is_last && drop > 0.0
            } {
                look(level, values, drop);
            }
            if !daily {
                pin(level, values);
            }
            let free = match (daily, upwards) {
                (true, _) => count,
                (false, true) => level,
                (false, false) => count - 1 - level,
            };
            shared.solve(values, step.discount, free);
        }
    }
    all
}

/// Panels of the integral over levels, in deviations, and points in each.
const PANELS: [f64; 2] = [1.0, 2.5];
pub(crate) const POINTS: usize = 8;

impl Extreme {
    /// Levels with their weights in an integral from the own level to `end`, nearest
    /// first. `soon` is a price at which the chance to get there bends, and `daily` the
    /// deviation from one day to the next, if prices are watched once a day.
    pub(crate) fn levels(
        &self,
        end: f64,
        deviation: f64,
        daily: f64,
        soon: Option<f64>,
    ) -> Vec<(f64, f64)> {
        let start = ln(self.level);
        let length = (ln(end) - start) * self.side;
        let mut stops: Vec<f64> = PANELS.iter().map(|p| p * deviation).collect();
        if self.daily {
            stops.push(2.0 * daily);
        }
        stops.extend(soon.map(|p| (ln(p) - start) * self.side));
        stops.retain(|&s| s > 1e-6 && s < length);
        stops.push(length);
        stops.sort_by(f64::total_cmp);
        let rule = oxi_ito_math::gauss_legendre(POINTS);
        let mut from = 0.0;
        let mut levels = Vec::new();
        for to in stops {
            let half = 0.5 * (to - from);
            if half > 1e-6 {
                for &(x, weight) in &rule {
                    let price = exp(start + self.side * (from + half * (1.0 + x)));
                    levels.push((price, half * weight * price));
                }
                from = to;
            }
        }
        // Points of a rule can come in any order.
        levels.sort_by(|a, b| (self.side * a.0).total_cmp(&(self.side * b.0)));
        levels
    }
}

/// Slope at a point of the polynomial through it and others.
pub(crate) fn slope_at(x0: f64, y0: f64, others: &[(f64, f64)]) -> f64 {
    let mut slope = 0.0;
    for (j, &(xj, yj)) in others.iter().enumerate() {
        let mut weight = 1.0 / (xj - x0);
        for (k, &(xk, _)) in others.iter().enumerate() {
            if k != j {
                weight *= (x0 - xk) / (xj - xk);
            }
        }
        slope += weight * (yj - y0);
    }
    slope
}

/// Value by price of an option on an average.
pub(crate) struct Averaged<T> {
    /// If today's price is in the average, it moves along.
    pub(crate) whole: Vec<T>,
    /// If it is, it stays at the spot price.
    pub(crate) held: Vec<T>,
}

/// Values for each strike that the prices still to come may need to average: the nodes
/// of the mesh itself.
struct Slices<T> {
    values: Vec<Vec<T>>,
    /// Number of prices still to come.
    left: f64,
    /// Discount factor to expiry.
    discount: T,
}

impl Average {
    /// What the prices still to come must add to the average, if they themselves average
    /// `price`. For a geometric average they multiply it.
    fn needed(&self, price: f64, left: f64) -> f64 {
        if self.geometric {
            powf(price, left / self.count)
        } else {
            price * left / self.count
        }
    }

    /// The inverse of [`needed`](Self::needed).
    fn price(&self, needed: f64, left: f64) -> f64 {
        if self.geometric {
            powf(needed, self.count / left)
        } else {
            needed * self.count / left
        }
    }

    /// Value at a node if prices still to come must average `price`, which is not above
    /// zero if exercise is certain.
    fn read<T: Real>(&self, mesh: &Mesh, slices: &Slices<T>, price: f64, node: usize) -> T {
        let last = mesh.len() - 1;
        // Beyond the nodes, exercise is certain or never happens.
        let edge = if price <= mesh.prices[0] {
            Some((0, OptionKind::Call))
        } else if price >= mesh.prices[last] {
            Some((last, OptionKind::Put))
        } else {
            None
        };
        if let Some((k, certain)) = edge {
            let gap = |price: f64| self.needed(price, slices.left);
            let more = if self.kind == certain {
                (gap(mesh.prices[k]) - gap(price)).abs()
            } else {
                0.0
            };
            return slices.values[k][node] + slices.discount * more;
        }
        let (start, weights) = mesh.interpolation(price);
        let mut total = T::from(0.0);
        for (slice, weight) in slices.values[start..].iter().zip(weights) {
            total += slice[node] * weight;
        }
        total
    }

    /// Values just before the last price is taken.
    fn last<T: Real>(&self, mesh: &Mesh, discount: T) -> Result<Slices<T>> {
        let one = |(k, &strike): (usize, &f64)| -> Result<Vec<T>> {
            let needed = self.needed(strike, 1.0);
            let (_, average) = Profile::vanilla(self.kind, strike).on(mesh)?;
            let value = |(i, &price): (usize, &f64)| {
                let amount = if self.geometric && i != k {
                    (self.kind.sign() * (self.needed(price, 1.0) - needed)).max(0.0)
                } else if self.geometric {
                    average[i] * needed / (self.count * strike)
                } else {
                    average[i] / self.count
                };
                discount * amount
            };
            Ok(mesh.prices.iter().enumerate().map(value).collect())
        };
        let values = mesh.prices.iter().enumerate().map(one);
        Ok(Slices {
            values: values.collect::<Result<_>>()?,
            left: 1.0,
            discount,
        })
    }

    /// Values just before another price is taken.
    fn before<T: Real>(&self, mesh: &Mesh, slices: &Slices<T>) -> Slices<T> {
        let (left, next) = (slices.left + 1.0, slices.left);
        // One price less to come, and one that is known: what the others must average.
        let shares: Vec<(f64, f64)> = if self.geometric {
            let one = |p: &f64| (powf(*p, -1.0 / next), powf(*p, 1.0 / self.count));
            mesh.prices.iter().map(one).collect()
        } else {
            mesh.prices.iter().map(|p| (-p / next, 1.0)).collect()
        };
        let one = |&strike: &f64| {
            let all = if self.geometric {
                powf(strike, left / next)
            } else {
                strike * left / next
            };
            let value = |(i, &(share, factor)): (usize, &(f64, f64))| {
                let rest = if self.geometric {
                    all * share
                } else {
                    all + share
                };
                self.read(mesh, slices, rest, i) * factor
            };
            shares.iter().enumerate().map(value).collect()
        };
        Slices {
            values: mesh.prices.iter().map(one).collect(),
            left,
            discount: slices.discount,
        }
    }

    /// Values today. At least one price must come later.
    pub(crate) fn solve<T: Real>(&self, mesh: &Mesh, steps: &[Step<T>]) -> Result<Averaged<T>> {
        let mut found: Option<Slices<T>> = None;
        let mut discount = T::from(1.0);
        for step in steps.iter().rev() {
            if step.event.average {
                found = Some(match &found {
                    None => self.last(mesh, discount)?,
                    Some(slices) => self.before(mesh, slices),
                });
            }
            if let Some(slices) = &mut found {
                let shared = Rows::new(mesh, step).eliminated(true);
                for values in &mut slices.values {
                    if step.event.drop > 0.0 {
                        *values = mesh.dropped(values, step.event.drop);
                    }
                    shared.solve(values, step.discount, mesh.len());
                }
                slices.discount *= step.discount;
            }
            discount *= step.discount;
        }
        let Some(slices) = found else {
            return Err(crate::Error::invalid("no price of the average is to come"));
        };
        let (needed, scale) = if self.geometric {
            let known = exp(self.known / self.count);
            (self.strike / known, known)
        } else {
            (self.strike - self.known / self.count, 1.0)
        };
        let has_today = self.days.first() == Some(&0);
        let read = |i: usize, price: f64| {
            let (rest, factor) = match (has_today, self.geometric) {
                (false, _) => (needed, 1.0),
                (true, false) => (needed - price / self.count, 1.0),
                (true, true) => {
                    let factor = powf(price, 1.0 / self.count);
                    (needed / factor, factor)
                }
            };
            self.read(mesh, &slices, self.price(rest, slices.left), i) * (factor * scale)
        };
        let nodes = 0..mesh.len();
        Ok(Averaged {
            whole: nodes.clone().map(|i| read(i, mesh.prices[i])).collect(),
            held: nodes.map(|i| read(i, mesh.prices[mesh.spot])).collect(),
        })
    }
}
