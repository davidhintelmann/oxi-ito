// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation of the modified Craig-Sneyd scheme of K. J. in 't Hout and B. D.
// Welfert, "Unconditional stability of second-order ADI schemes applied to multi-dimensional
// diffusion equations with mixed derivative terms" (2009), as applied by K. J. in 't Hout and S.
// Foulon, "ADI finite difference schemes for option pricing in the Heston model with
// correlation" (2010), with early exercise after S. Ikonen and J. Toivanen, "Operator splitting
// methods for American option pricing" (2004), joined as by L. Boen and K. J. in 't Hout, "Operator
// splitting schemes for American options under the two-asset Merton jump-diffusion model" (2019).

//! Finite differences for a price and its random variance.

use oxi_ito_math::{Real, exp, ln};

use crate::grid::{Claim, Event, Exercise, Mesh, Spread, Step};
use crate::heston::CALM;

/// Parameters of the variance in the number type of a calculation.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Swing<T> {
    pub(crate) now: T,
    pub(crate) speed: T,
    pub(crate) level: T,
    pub(crate) size: T,
    pub(crate) correlation: T,
}

impl<T: Real> Swing<T> {
    /// From the parameters of a [`Heston`](crate::Heston) model without jumps.
    pub(crate) fn new(quotes: &[T]) -> Option<Self> {
        let &[now, speed, level, size, correlation] = quotes.get(..CALM)? else {
            return None;
        };
        Some(Self {
            now,
            speed,
            level,
            size,
            correlation,
        })
    }
}

/// How much closer prices are near a centre. Values bend sharply there while the variance is close
/// to zero, however large it may become later.
pub(crate) const CROWD: f64 = 15.0;

impl Swing<f64> {
    /// How many times more steps some years need than usual. Solving for prices and variances in
    /// turn is least exact while the variance stays close to zero, which it does for longer the
    /// more it varies and the less it is pulled up.
    pub(crate) fn haste(&self, years: f64) -> f64 {
        let up = (self.speed * self.level).max(1e-12);
        (0.02 * self.size * self.size * years / up).clamp(1.0, 4.0)
    }
}

/// Variances at which values are computed. Their square roots are evenly spaced close to zero, and
/// then further and further apart.
///
/// The first is zero if the variance often comes close to zero. Otherwise it is above, because
/// the price does not move at a variance of zero, so nothing smooths values there.
#[derive(Debug, Clone)]
pub(crate) struct Variances {
    nodes: Vec<f64>,
}

/// How far variances are followed, in deviations of their square roots.
const REACH: f64 = 5.0;

/// Up to which share of the larger volatility, that of today or later, spacing is about even.
const EVEN: f64 = 0.5;

/// The number of which a number that is not negative is the hyperbolic sine.
fn asinh(x: f64) -> f64 {
    ln(x + (x * x + 1.0).sqrt())
}

impl Variances {
    /// `parts` parts of all square roots that are likely within some years.
    pub(crate) fn new(swing: &Swing<f64>, years: f64, parts: usize) -> Self {
        let (now, level) = (swing.now.sqrt(), swing.level.sqrt());
        let most = now.max(level).max(1e-2);
        // A square root moves by half of `size` in a year, and is pulled back.
        let speed = swing.speed * years;
        let time = years * (1.0 - exp(-speed)) / speed;
        let deviation = (0.5 * swing.size * time.sqrt()).max(0.01 * most);
        let high = most + REACH * deviation;
        let low = (now.min(level) - REACH * deviation).max(0.0);
        // Below one, a variance of zero is reached (W. Feller).
        let ratio = 2.0 * swing.speed * swing.level / (swing.size * swing.size).max(1e-12);
        let shift = ratio.min(1.0);
        let even = EVEN * most;
        let (start, end) = (asinh(low / even), asinh(high / even));
        let node = |i: usize| {
            let share = (i as f64 + shift) / (parts as f64 + shift);
            let x = start + (end - start) * share;
            let root = 0.5 * even * (exp(x) - exp(-x));
            root * root
        };
        Self {
            nodes: (0..=parts).map(node).collect(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }

    /// What belongs to the node closest to a variance.
    pub(crate) fn closest<'a, X>(&self, values: &'a [X], at: f64) -> &'a X {
        let after = self.nodes.partition_point(|&v| v < at);
        let is_lower = after == self.nodes.len()
            || (after > 0 && at - self.nodes[after - 1] < self.nodes[after] - at);
        &values[after - usize::from(is_lower)]
    }

    /// Weights of the first and second derivative at a node, which are one-sided at the ends.
    fn differences(&self, j: usize) -> ([f64; 3], [f64; 3]) {
        let v = &self.nodes;
        let last = v.len() - 1;
        if j == 0 {
            let h = v[1] - v[0];
            return ([0.0, -1.0 / h, 1.0 / h], [0.0; 3]);
        }
        if j == last {
            let h = v[last] - v[last - 1];
            return ([-1.0 / h, 1.0 / h, 0.0], [0.0; 3]);
        }
        let (l, r) = (v[j] - v[j - 1], v[j + 1] - v[j]);
        let (a, c) = (-r / (l * (l + r)), l / (r * (l + r)));
        let (d, f) = (2.0 / (l * (l + r)), 2.0 / (r * (l + r)));
        ([a, -(a + c), c], [d, -(d + f), f])
    }

    /// The value at a variance, with its first and second derivative, from a polynomial
    /// through the closest nodes.
    pub(crate) fn read<T: Real>(&self, values: &[T], at: T) -> [T; 3] {
        const COUNT: usize = 5;
        let after = self.nodes.partition_point(|&v| v < at.value());
        let start = after
            .saturating_sub(COUNT / 2 + 1)
            .min(self.nodes.len() - COUNT);
        let nodes = &self.nodes[start..start + COUNT];
        let mut d = values[start..start + COUNT].to_vec();
        for k in 1..COUNT {
            for i in (k..COUNT).rev() {
                d[i] = (d[i] - d[i - 1]) * (nodes[i] - nodes[i - k]).recip();
            }
        }
        let zero = T::from(0.0);
        let (mut p, mut p1, mut p2) = (zero, zero, zero);
        for i in (0..COUNT).rev() {
            let x = at - T::from(nodes[i]);
            p2 = p1 * 2.0 + x * p2;
            p1 = p + x * p1;
            p = d[i] + x * p;
        }
        [p, p1, p2]
    }
}

/// One step through time.
pub(crate) struct Stretch<T> {
    /// Forward price at the start of the step over that at the end.
    pub(crate) fall: T,
    pub(crate) discount: T,
    /// Length in years.
    pub(crate) years: f64,
    /// The part of the price at each node that varies, times the leverage there.
    pub(crate) rests: Vec<T>,
    pub(crate) event: Event,
}

/// Values at all variances, each with a value for every price.
pub(crate) struct Surface<T> {
    pub(crate) rows: Vec<Vec<T>>,
    /// Whether exercise is best at the spot price, for each variance.
    pub(crate) settled: Vec<bool>,
}

/// Weights of the values before, at and after a node.
type Weights<T> = [T; 3];

/// The equations of one step.
struct Flow<'a, T> {
    width: usize,
    /// For each price, the weights in the change over the step that do not depend on the
    /// variance, and those that are proportional to it.
    drift: Vec<Weights<T>>,
    spread: Vec<Weights<T>>,
    /// For each variance, the weights in the change over the step.
    swing: Vec<Weights<T>>,
    /// For each price, the weights of the slope of the value times the part of the price that
    /// varies, and for each variance those of the slope there times all other factors.
    across: Vec<Weights<T>>,
    both: Vec<Weights<T>>,
    nodes: &'a [f64],
}

impl<'a, T: Real> Flow<'a, T> {
    /// `is_fixed` says at which prices values are given.
    fn new(
        mesh: &Mesh,
        variances: &'a Variances,
        swing: &Swing<T>,
        stretch: &Stretch<T>,
        is_fixed: &[bool],
    ) -> Self {
        let none = [T::from(0.0); 3];
        let last = variances.len() - 1;
        let growth = -stretch.fall.ln();
        let years = stretch.years;
        let mut flow = Self {
            width: mesh.len(),
            drift: Vec::with_capacity(mesh.len()),
            spread: Vec::with_capacity(mesh.len()),
            swing: Vec::with_capacity(last + 1),
            across: Vec::with_capacity(mesh.len()),
            both: Vec::with_capacity(last + 1),
            nodes: &variances.nodes,
        };
        for (i, (&rest, &is_fixed)) in stretch.rests.iter().zip(is_fixed).enumerate() {
            let (first, second) = mesh.differences(i);
            if is_fixed {
                flow.drift.push(none);
                flow.spread.push(none);
                flow.across.push(none);
                continue;
            }
            let drift = growth * mesh.prices[i];
            let half = rest * rest * (0.5 * years);
            flow.drift.push(first.map(|w| drift * w));
            flow.spread.push(second.map(|w| half * w));
            // Values are straight lines beyond the ends, where nothing would damp this.
            let is_end = i == 0 || i + 1 == mesh.len();
            let across = if is_end {
                none
            } else {
                first.map(|w| rest * w)
            };
            flow.across.push(across);
        }
        let square = swing.size * swing.size * (0.5 * years);
        let joint = swing.correlation * swing.size * years;
        for (j, &v) in variances.nodes.iter().enumerate() {
            let (first, second) = variances.differences(j);
            let mut drift = swing.speed * (swing.level - T::from(v)) * years;
            if j == 0 && drift.value() < 0.0 {
                // There is nothing below to drift to.
                drift = T::from(0.0);
            }
            let own = |k: usize| drift * first[k] + square * (v * second[k]);
            flow.swing.push([own(0), own(1), own(2)]);
            let is_end = j == 0 || j == last;
            flow.both.push(if is_end {
                none
            } else {
                first.map(|w| joint * (v * w))
            });
        }
        flow
    }

    /// Weights at a variance and a price.
    #[inline]
    fn weights(&self, j: usize, i: usize) -> Weights<T> {
        let (a, b, v) = (&self.drift[i], &self.spread[i], self.nodes[j]);
        [a[0] + b[0] * v, a[1] + b[1] * v, a[2] + b[2] * v]
    }

    /// Change by moves of the price alone.
    fn by_price(&self, values: &[T], out: &mut [T]) {
        let rows = values
            .chunks_exact(self.width)
            .zip(out.chunks_exact_mut(self.width));
        for (j, (row, out)) in rows.enumerate() {
            let last = self.width - 1;
            for (i, x) in out.iter_mut().enumerate() {
                let w = self.weights(j, i);
                let mut total = w[1] * row[i];
                if i > 0 {
                    total += w[0] * row[i - 1];
                }
                if i < last {
                    total += w[2] * row[i + 1];
                }
                *x = total;
            }
        }
    }

    /// Sums over the variances next to each one.
    fn along(&self, weights: &[Weights<T>], values: &[T], out: &mut [T]) {
        let (n, last) = (self.width, weights.len() - 1);
        for (j, (w, out)) in weights.iter().zip(out.chunks_exact_mut(n)).enumerate() {
            let row = |j: usize| &values[j * n..(j + 1) * n];
            for (x, y) in out.iter_mut().zip(row(j)) {
                *x = w[1] * *y;
            }
            if j > 0 {
                for (x, y) in out.iter_mut().zip(row(j - 1)) {
                    *x += w[0] * *y;
                }
            }
            if j < last {
                for (x, y) in out.iter_mut().zip(row(j + 1)) {
                    *x += w[2] * *y;
                }
            }
        }
    }

    /// Change by joint moves. `work` is as large as the values.
    fn by_both(&self, values: &[T], work: &mut [T], out: &mut [T]) {
        self.along(&self.both, values, work);
        let last = self.width - 1;
        let rows = work
            .chunks_exact(self.width)
            .zip(out.chunks_exact_mut(self.width));
        for (row, out) in rows {
            (out[0], out[last]) = (T::from(0.0), T::from(0.0));
            for i in 1..last {
                let w = &self.across[i];
                out[i] = w[0] * row[i - 1] + w[1] * row[i] + w[2] * row[i + 1];
            }
        }
    }

    /// What is needed to solve for a share of the change by the variance.
    fn swing_factors(&self, share: f64) -> Vec<Weights<T>> {
        let mut ratio = T::from(0.0);
        let one = |w: &Weights<T>| {
            let below = w[0] * -share;
            let inverse = T::from(1.0) / (w[1] * -share + 1.0 - below * ratio);
            ratio = w[2] * -share * inverse;
            [below, inverse, ratio]
        };
        self.swing.iter().map(one).collect()
    }

    /// Solves `x` less the share of its change by the variance for `x`.
    fn solve_swing(&self, factors: &[Weights<T>], x: &mut [T]) {
        let n = self.width;
        for (j, f) in factors.iter().enumerate() {
            let (before, now) = x.split_at_mut(j * n);
            let now = &mut now[..n];
            if j == 0 {
                now.iter_mut().for_each(|x| *x *= f[1]);
                continue;
            }
            for (x, y) in now.iter_mut().zip(&before[(j - 1) * n..]) {
                *x = (*x - f[0] * *y) * f[1];
            }
        }
        for (j, f) in factors.iter().enumerate().rev().skip(1) {
            let (now, after) = x.split_at_mut((j + 1) * n);
            for (x, y) in now[j * n..].iter_mut().zip(&after[..n]) {
                *x = *x - f[2] * *y;
            }
        }
    }

    fn price_factors(&self, share: f64) -> Vec<Weights<T>> {
        let mut factors = Vec::with_capacity(self.width * self.nodes.len());
        for j in 0..self.nodes.len() {
            let mut ratio = T::from(0.0);
            for i in 0..self.width {
                let w = self.weights(j, i);
                let below = w[0] * -share;
                let inverse = T::from(1.0) / (w[1] * -share + 1.0 - below * ratio);
                ratio = w[2] * -share * inverse;
                factors.push([below, inverse, ratio]);
            }
        }
        factors
    }

    /// Solves `x` less the share of its change by the price for `x`.
    fn solve_price(&self, factors: &[Weights<T>], x: &mut [T]) {
        let rows = factors
            .chunks_exact(self.width)
            .zip(x.chunks_exact_mut(self.width));
        for (factors, x) in rows {
            let mut last = T::from(0.0);
            for (f, x) in factors.iter().zip(x.iter_mut()) {
                last = (*x - f[0] * last) * f[1];
                *x = last;
            }
            let mut last = T::from(0.0);
            for (f, x) in factors.iter().zip(x.iter_mut()).rev() {
                last = *x - f[2] * last;
                *x = last;
            }
        }
    }

    /// The opposite of [`by_price`](Self::by_price): where chances move.
    fn by_price_back(&self, chances: &[T], out: &mut [T]) {
        let rows = chances
            .chunks_exact(self.width)
            .zip(out.chunks_exact_mut(self.width));
        for (j, (row, out)) in rows.enumerate() {
            // What the node before sends up, and what this one keeps, until the next is known.
            let (mut up, mut kept) = (T::from(0.0), T::from(0.0));
            for (i, x) in row.iter().enumerate() {
                let w = self.weights(j, i);
                if i > 0 {
                    out[i - 1] = kept + w[0] * *x;
                }
                kept = up + w[1] * *x;
                up = w[2] * *x;
            }
            out[self.width - 1] = kept;
        }
    }

    /// The opposite of [`by_both`](Self::by_both).
    fn by_both_back(&self, chances: &[T], work: &mut [T], out: &mut [T]) {
        let last = self.width - 1;
        let rows = chances
            .chunks_exact(self.width)
            .zip(work.chunks_exact_mut(self.width));
        for (row, work) in rows {
            work.fill(T::from(0.0));
            for i in 1..last {
                let w = &self.across[i];
                work[i - 1] += w[0] * row[i];
                work[i] += w[1] * row[i];
                work[i + 1] += w[2] * row[i];
            }
        }
        self.along(&transposed(&self.both), work, out);
    }

    /// The opposite of [`solve_swing`](Self::solve_swing).
    fn solve_swing_back(&self, factors: &[Weights<T>], x: &mut [T]) {
        let n = self.width;
        for j in 1..factors.len() {
            let (before, now) = x.split_at_mut(j * n);
            for (x, y) in now[..n].iter_mut().zip(&before[(j - 1) * n..]) {
                *x = *x - factors[j - 1][2] * *y;
            }
        }
        for j in (0..factors.len()).rev() {
            let (now, after) = x.split_at_mut((j + 1) * n);
            let now = &mut now[j * n..];
            if let Some(next) = factors.get(j + 1) {
                for (x, y) in now.iter_mut().zip(&after[..n]) {
                    *x = *x - next[0] * *y;
                }
            }
            now.iter_mut().for_each(|x| *x *= factors[j][1]);
        }
    }

    /// The opposite of [`solve_price`](Self::solve_price).
    fn solve_price_back(&self, factors: &[Weights<T>], x: &mut [T]) {
        let rows = factors
            .chunks_exact(self.width)
            .zip(x.chunks_exact_mut(self.width));
        for (factors, x) in rows {
            for i in 1..x.len() {
                x[i] = x[i] - factors[i - 1][2] * x[i - 1];
            }
            for i in (0..x.len()).rev() {
                let after = match factors.get(i + 1) {
                    Some(next) => next[0] * x[i + 1],
                    None => T::from(0.0),
                };
                x[i] = (x[i] - after) * factors[i][1];
            }
        }
    }

    /// Takes the chances of all states forward through the step, by the transpose of
    /// [`step`](Self::step) without early exercise. So values and chances agree on what an
    /// option is worth.
    ///
    /// Returns the chances that moves within the step start from. For each price, the variance
    /// of its moves is the average under these.
    fn spread_out(&self, chances: &mut [T], is_damped: bool) -> Vec<T> {
        // With A for all moves and K for both solutions, a step adds K (A + C K A) to values,
        // where C is the correction of the modified scheme.
        let share = if is_damped { 1.0 } else { SHARE };
        let zero = vec![T::from(0.0); chances.len()];
        let (mut work, mut part) = (zero.clone(), zero);
        let (swings, prices) = (self.swing_factors(share), self.price_factors(share));
        let across = transposed(&self.swing);
        // Adds moves with a weight for joint ones and one for others.
        let mut moved = |from: &[T], to: &mut [T], both: f64, own: f64| {
            self.by_both_back(from, &mut work, &mut part);
            (to.iter_mut().zip(&part)).for_each(|(x, y)| *x += *y * both);
            self.by_price_back(from, &mut part);
            (to.iter_mut().zip(&part)).for_each(|(x, y)| *x += *y * own);
            self.along(&across, from, &mut part);
            (to.iter_mut().zip(&part)).for_each(|(x, y)| *x += *y * own);
        };
        let solve = |x: &mut [T]| {
            self.solve_swing_back(&swings, x);
            self.solve_price_back(&prices, x);
        };
        let mut found = chances.to_vec();
        solve(&mut found);
        if !is_damped {
            let mut more = vec![T::from(0.0); found.len()];
            moved(&found, &mut more, 0.5, 0.5 - share);
            solve(&mut more);
            found.iter_mut().zip(&more).for_each(|(x, y)| *x += *y);
        }
        moved(&found, chances, 1.0, 1.0);
        found
    }

    /// Takes values back through the step.
    ///
    /// Where values have a kink, `is_damped` gives the scheme of Douglas with fully implicit
    /// parts, which smooths it. Otherwise this is the modified scheme of Craig and Sneyd.
    ///
    /// `gains` is what early exercise is expected to add.
    fn step(&self, values: &mut [T], gains: &[T], is_damped: bool) {
        let share = if is_damped { 1.0 } else { SHARE };
        let zero = vec![T::from(0.0); values.len()];
        let (mut both, mut price, mut swing) = (zero.clone(), zero.clone(), zero.clone());
        let mut work = zero;
        self.by_both(values, &mut work, &mut both);
        self.by_price(values, &mut price);
        self.along(&self.swing, values, &mut swing);
        let (swings, prices) = (self.swing_factors(share), self.price_factors(share));
        // The price comes first. Joint moves are large where the price moves much, and only this
        // damps them. The other way round, they reach variances close to zero undamped, and
        // errors grow without limit.
        let implicit = |x: &mut [T]| {
            for (x, p) in x.iter_mut().zip(&price) {
                *x = *x - *p * share;
            }
            self.solve_price(&prices, x);
            for (x, s) in x.iter_mut().zip(&swing) {
                *x = *x - *s * share;
            }
            self.solve_swing(&swings, x);
        };
        let mut explicit: Vec<T> = (values.iter().zip(&both).zip(price.iter().zip(&swing)))
            .map(|((x, b), (p, s))| *x + *b + *p + *s)
            .collect();
        explicit.iter_mut().zip(gains).for_each(|(x, g)| *x += *g);
        let mut next = explicit.clone();
        implicit(&mut next);
        if !is_damped {
            let gaps: Vec<T> = next
                .iter()
                .zip(values.iter())
                .map(|(x, y)| *x - *y)
                .collect();
            next = explicit;
            let mut change = vec![T::from(0.0); gaps.len()];
            self.by_both(&gaps, &mut work, &mut change);
            // Joint moves count with a share of one third, and all moves with what is left to a half.
            next.iter_mut()
                .zip(&change)
                .for_each(|(x, c)| *x += *c * 0.5);
            self.by_price(&gaps, &mut change);
            (next.iter_mut().zip(&change)).for_each(|(x, c)| *x += *c * (0.5 - share));
            self.along(&self.swing, &gaps, &mut change);
            (next.iter_mut().zip(&change)).for_each(|(x, c)| *x += *c * (0.5 - share));
            implicit(&mut next);
        }
        values.copy_from_slice(&next);
    }
}

/// Share of each step that the modified scheme of Craig and Sneyd solves for.
const SHARE: f64 = 1.0 / 3.0;

/// Rows and columns of a matrix swapped.
fn transposed<T: Real>(weights: &[Weights<T>]) -> Vec<Weights<T>> {
    let at = |j: usize, k: usize| weights.get(j).map_or(T::from(0.0), |w| w[k]);
    (0..weights.len())
        .map(|j| [at(j.wrapping_sub(1), 2), weights[j][1], at(j + 1, 0)])
        .collect()
}

/// Steps after a kink that are damped.
const DAMPED: usize = 2;

/// Steps from today in which the leverage is found more than once, because it changes fast.
const CAREFUL: usize = 4;

/// Chances below this say nothing about the variance.
const RARE: f64 = 1e-10;

/// The chances of all prices and variances, which move forward from today and tell by how much
/// a random variance has to be scaled at each price to agree with a surface.
///
/// The leverage $L(S, t)$ solves $L^2 E[v \mid S] = \sigma^2(S, t)$, where the local
/// volatility $\sigma$ comes from the surface. The expectation is that under the chances from
/// which the moves of a step start. Then the chances of prices alone follow the equation of a
/// local volatility exactly, whatever the size of the steps. With the chances before or after
/// each step, prices would move too little where the variance is mostly close to zero.
pub(crate) struct Crowd<'a, T> {
    variances: &'a Variances,
    swing: Swing<T>,
    /// Length of each step in years.
    years: Vec<f64>,
    /// By variance and then by price.
    chances: Vec<T>,
    /// The variance to expect at each price, within the last step.
    means: Vec<T>,
    pub(crate) stretches: Vec<Stretch<T>>,
}

impl<'a, T: Real> Crowd<'a, T> {
    /// All chances at the spot price and the variance of today.
    pub(crate) fn new(
        mesh: &Mesh,
        variances: &'a Variances,
        swing: Swing<T>,
        years: Vec<f64>,
    ) -> Self {
        let (width, nodes) = (mesh.len(), &variances.nodes);
        let mut chances = vec![T::from(0.0); width * nodes.len()];
        let after = nodes.partition_point(|&v| v < swing.now.value());
        let after = after.clamp(1, nodes.len() - 1);
        let gap = nodes[after] - nodes[after - 1];
        let share = ((swing.now.value() - nodes[after - 1]) / gap).clamp(0.0, 1.0);
        chances[(after - 1) * width + mesh.spot] = T::from(1.0 - share);
        chances[after * width + mesh.spot] = T::from(share);
        Self {
            means: vec![swing.now; width],
            variances,
            swing,
            years,
            chances,
            stretches: Vec::new(),
        }
    }

    /// The variance to expect at each price under some chances. Where the price hardly ever is,
    /// that of the closest price at which this is known.
    fn expected(&self, mesh: &Mesh, chances: &[T]) -> Vec<T> {
        let (width, nodes) = (mesh.len(), &self.variances.nodes);
        let mut sums = vec![[T::from(0.0); 2]; width];
        for (row, &v) in chances.chunks_exact(width).zip(nodes) {
            for (sum, &x) in sums.iter_mut().zip(row) {
                sum[0] += x;
                sum[1] += x * v;
            }
        }
        let range = nodes[0]..nodes[nodes.len() - 1];
        let mut found = vec![self.swing.now; width];
        let mut fill = |places: &mut dyn Iterator<Item = usize>| {
            let mut last = self.swing.now;
            for i in places {
                let [chance, total] = sums[i];
                if chance.value() > RARE {
                    let mean = total / chance;
                    if range.contains(&mean.value()) {
                        last = mean;
                    }
                }
                found[i] = last;
            }
        };
        fill(&mut (mesh.spot..width));
        fill(&mut (0..=mesh.spot).rev());
        found
    }

    /// Takes the chances through the next step, in which the price has the local volatility of
    /// `step`, and returns those of each price.
    pub(crate) fn advance(&mut self, mesh: &Mesh, step: &Step<T>) -> Vec<T> {
        let width = mesh.len();
        let k = self.stretches.len();
        let years = self.years[k];
        let halves = match &step.spread {
            Spread::Nodes(halves) => halves.clone(),
            Spread::Same(half) => mesh.prices.iter().map(|p| *half * (p * p)).collect(),
        };
        let is_fixed = vec![false; width];
        // The variance to expect hardly changes from step to step, except at the start.
        let count = if k < CAREFUL { 3 } else { 1 };
        let before = if count > 1 {
            self.chances.clone()
        } else {
            Vec::new()
        };
        for pass in 1..=count {
            let rest = |(half, mean): (&T, &T)| {
                let square = *half * 2.0 / (*mean * years);
                if square.value() > 0.0 {
                    square.sqrt()
                } else {
                    T::from(0.0)
                }
            };
            let stretch = Stretch {
                fall: step.fall,
                discount: step.discount,
                years,
                rests: halves.iter().zip(&self.means).map(rest).collect(),
                event: step.event,
            };
            let flow = Flow::new(mesh, self.variances, &self.swing, &stretch, &is_fixed);
            if pass > 1 {
                self.chances.copy_from_slice(&before);
            }
            let within = flow.spread_out(&mut self.chances, k < DAMPED);
            self.means = self.expected(mesh, &within);
            if pass == count {
                self.stretches.push(stretch);
            }
        }
        let mut sums = vec![T::from(0.0); width];
        for row in self.chances.chunks_exact_mut(width) {
            if step.event.drop > 0.0 {
                let fallen = mesh.fallen(row, step.event.drop);
                row.copy_from_slice(&fallen);
            }
            sums.iter_mut().zip(row).for_each(|(x, y)| *x += *y);
        }
        sums
    }
}

/// Values of a claim at the start of the first step.
pub(crate) fn solve<T: Real>(
    claim: &Claim,
    mesh: &Mesh,
    variances: &Variances,
    swing: &Swing<T>,
    stretches: &[Stretch<T>],
) -> Surface<T> {
    let width = mesh.len();
    let mut values: Vec<T> = (0..variances.len())
        .flat_map(|_| claim.payoff.iter().map(|&x| T::from(x)))
        .collect();
    let fixed: Vec<Option<f64>> = (0..width).map(|i| claim.fixed(i)).collect();
    let is_fixed: Vec<bool> = fixed.iter().map(Option::is_some).collect();
    // What early exercise adds in each step, if it is possible.
    let is_early = claim.exercise == Exercise::Always;
    let mut gains = vec![T::from(0.0); if is_early { values.len() } else { 0 }];
    let mut last = 0.0;
    let mut since = 0;
    for (k, stretch) in stretches.iter().enumerate().rev() {
        let (event, is_last) = (stretch.event, k + 1 == stretches.len());
        if is_last || event != Event::default() {
            since = 0;
            gains.fill(T::from(0.0));
            for row in values.chunks_exact_mut(width) {
                let mut own = row.to_vec();
                claim.meet(mesh, event, is_last, &mut own);
                row.copy_from_slice(&own);
            }
        }
        for row in values.chunks_exact_mut(width) {
            for (x, fixed) in row.iter_mut().zip(&fixed) {
                *x = fixed.map_or(*x * stretch.discount, T::from);
            }
        }
        let flow = Flow::new(mesh, variances, swing, stretch, &is_fixed);
        // S. Ikonen and J. Toivanen: the gain of one step is the guess for the next.
        let share = if last > 0.0 {
            stretch.years / last
        } else {
            0.0
        };
        gains.iter_mut().for_each(|x| *x *= T::from(share));
        flow.step(&mut values, &gains, since < DAMPED);
        since += 1;
        last = stretch.years;
        if is_early {
            let rows = values.chunks_exact_mut(width);
            for (row, gains) in rows.zip(gains.chunks_exact_mut(width)) {
                for (i, (x, gain)) in row.iter_mut().zip(gains).enumerate() {
                    if is_fixed[i] {
                        continue;
                    }
                    let kept = *x - *gain;
                    let pays = T::from(claim.exercised[i]);
                    if pays.value() > kept.value() {
                        *gain = pays - kept;
                        *x = pays;
                    } else {
                        *gain = T::from(0.0);
                        *x = kept;
                    }
                }
            }
        }
    }
    let settled = values.chunks_exact(width).map(|row| {
        is_early
            && row[mesh.spot].value() <= claim.exercised[mesh.spot]
            && claim.exercised[mesh.spot] > 0.0
    });
    Surface {
        settled: settled.collect(),
        rows: values.chunks_exact(width).map(<[T]>::to_vec).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What an option is worth does not depend on whether its values move back or chances move
    /// forward.
    #[test]
    fn chances_mirror_values() {
        let mesh = Mesh::new((60.0, 150.0), 100.0, &[95.0], &[], (0.3, CROWD), 23);
        let swing = Swing {
            now: 0.04,
            speed: 1.2,
            level: 0.05,
            size: 0.7,
            correlation: -0.6,
        };
        let variances = Variances::new(&swing, 1.0, 11);
        let stretch = Stretch {
            fall: 0.99,
            discount: 1.0,
            years: 0.1,
            rests: mesh.prices.iter().map(|p| p * (p / 100.0)).collect(),
            event: Event::default(),
        };
        let free = vec![false; mesh.len()];
        let flow = Flow::new(&mesh, &variances, &swing, &stretch, &free);
        let some = |k: usize| ((k * 7919) % 101) as f64 / 101.0 - 0.4;
        let count = mesh.len() * variances.len();
        for is_damped in [false, true] {
            let mut values: Vec<f64> = (0..count).map(some).collect();
            let mut chances: Vec<f64> = (0..count).map(|k| some(3 * k + 5)).collect();
            let (old, first) = (values.clone(), chances.clone());
            flow.step(&mut values, &[], is_damped);
            flow.spread_out(&mut chances, is_damped);
            let sum = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
            let (a, b) = (sum(&first, &values), sum(&chances, &old));
            assert!((a - b).abs() < 1e-10 * a.abs().max(1.0), "{a} {b}");
        }
    }
}
