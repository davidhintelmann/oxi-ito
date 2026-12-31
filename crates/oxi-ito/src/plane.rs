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

use crate::grid::{Claim, Event, Exercise, Mesh};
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
    /// The part of the price at each node that varies.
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

    /// Takes values back through the step.
    ///
    /// Where values have a kink, `is_damped` gives the scheme of Douglas with fully implicit
    /// parts, which smooths it. Otherwise this is the modified scheme of Craig and Sneyd.
    ///
    /// `gains` is what early exercise is expected to add.
    fn step(&self, values: &mut [T], gains: &[T], is_damped: bool) {
        let share = if is_damped { 1.0 } else { 1.0 / 3.0 };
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

/// Steps after a kink that are damped.
const DAMPED: usize = 2;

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
