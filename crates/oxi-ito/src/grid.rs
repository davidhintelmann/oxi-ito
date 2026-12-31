// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. The calibration of local volatility follows B. Dupire,
// "Pricing with a smile" (1994), with the forward equation taken on the grid itself.

//! Finite differences for one price: a mesh, implicit steps through time, and the
//! local volatility at which the mesh returns given option values.

use oxi_ito_math::Real;
use oxi_ito_math::{atan, exp, ln};

use crate::OptionKind;
use crate::black::black;
use crate::plane::Crowd;

/// Weights of the values at the node before, at the node and after it.
type Weights = [f64; 3];

/// Prices at which values are computed, and differences between them.
pub(crate) struct Mesh {
    pub(crate) prices: Vec<f64>,
    /// Position of the spot price.
    pub(crate) spot: usize,
    density: Density,
    first: Vec<Weights>,
    second: Vec<Weights>,
}

/// How many nodes there are up to a logarithm of the price, up to a factor.
#[derive(Debug, Clone)]
struct Density {
    middles: Vec<f64>,
    near: f64,
    crowd: f64,
}

impl Density {
    fn below(&self, x: f64) -> f64 {
        let crowded = self.middles.iter().map(|m| atan((x - m) / self.near));
        x + self.crowd * self.near * crowded.sum::<f64>()
    }

    fn at(&self, x: f64) -> f64 {
        let one = |m: &f64| 1.0 / (1.0 + ((x - m) / self.near).powi(2));
        1.0 + self.crowd * self.middles.iter().map(one).sum::<f64>()
    }

    /// The point in a range at which [`below`](Self::below) reaches a number.
    fn find(&self, goal: f64, (mut under, mut over): (f64, f64)) -> f64 {
        let mut x = under;
        // The function always rises, so bisection helps out if Newton's method leaves
        // the range.
        for _ in 0..60 {
            let gap = self.below(x) - goal;
            if gap < 0.0 {
                under = x;
            } else {
                over = x;
            }
            let next = x - gap / self.at(x);
            let next = if next > under && next < over {
                next
            } else {
                0.5 * (under + over)
            };
            let done = (next - x).abs() < 1e-12;
            x = next;
            if done {
                break;
            }
        }
        x
    }
}

/// How much closer nodes are near a centre, and how near that is, in deviations.
pub(crate) const CROWD: f64 = 4.0;
const NEAR: f64 = 0.4;

/// Prices closer than this share are the same.
const SAME: f64 = 1e-9;

impl Mesh {
    /// About `count` nodes from one price to another, closer together near the
    /// centres and with a node on each. Other `nodes` only need one of their own.
    /// `deviation` is that of the logarithm of the price, and `crowd` how much closer.
    pub(crate) fn new(
        (low, high): (f64, f64),
        spot: f64,
        centres: &[f64],
        nodes: &[f64],
        (deviation, crowd): (f64, f64),
        count: usize,
    ) -> Self {
        let middles: Vec<f64> = match centres {
            [] => vec![ln(spot)],
            _ => centres.iter().map(|c| ln(*c)).collect(),
        };
        let density = Density {
            crowd: crowd / middles.len() as f64,
            near: NEAR * deviation,
            middles,
        };
        let inside = |c: &&f64| **c > low && **c < high;
        let all = centres.iter().chain(nodes);
        let mut fixed: Vec<f64> = all.filter(inside).copied().collect();
        fixed.extend([low, high]);
        fixed.sort_by(f64::total_cmp);
        fixed.dedup_by(|a, b| *a - *b < SAME * *a);

        let whole = density.below(ln(high)) - density.below(ln(low));
        let mut prices = vec![low];
        for pair in fixed.windows(2) {
            let range = (ln(pair[0]), ln(pair[1]));
            let (start, end) = (density.below(range.0), density.below(range.1));
            let parts = (count as f64 * (end - start) / whole).round().max(1.0) as usize;
            for i in 1..parts {
                let goal = start + (end - start) * i as f64 / parts as f64;
                prices.push(exp(density.find(goal, range)));
            }
            prices.push(pair[1]);
        }

        // The spot price replaces the nearest node, or gets one of its own if that is a
        // centre.
        let after = prices
            .partition_point(|&p| p < spot)
            .clamp(1, prices.len() - 1);
        let is_lower = spot - prices[after - 1] < prices[after] - spot;
        let nearest = if is_lower { after - 1 } else { after };
        let position = if (prices[nearest] - spot).abs() <= SAME * spot {
            nearest
        } else if fixed.contains(&prices[nearest]) {
            prices.insert(after, spot);
            after
        } else {
            prices[nearest] = spot;
            nearest
        };
        Self::from_nodes(prices, position, density)
    }

    /// The same nodes and one more between each two.
    pub(crate) fn refined(&self) -> Self {
        let mut prices = vec![self.prices[0]];
        for pair in self.prices.windows(2) {
            let range = (ln(pair[0]), ln(pair[1]));
            let (start, end) = (self.density.below(range.0), self.density.below(range.1));
            prices.push(exp(self.density.find(0.5 * (start + end), range)));
            prices.push(pair[1]);
        }
        Self::from_nodes(prices, 2 * self.spot, self.density.clone())
    }

    fn from_nodes(prices: Vec<f64>, spot: usize, density: Density) -> Self {
        let last = prices.len() - 1;
        let (mut first, mut second) = (Vec::new(), Vec::new());
        for i in 0..=last {
            // Values are straight lines beyond the ends.
            if i == 0 {
                let h = prices[1] - prices[0];
                first.push([0.0, -1.0 / h, 1.0 / h]);
                second.push([0.0; 3]);
            } else if i == last {
                let h = prices[last] - prices[last - 1];
                first.push([-1.0 / h, 1.0 / h, 0.0]);
                second.push([0.0; 3]);
            } else {
                let (l, r) = (prices[i] - prices[i - 1], prices[i + 1] - prices[i]);
                let (a, c) = (-r / (l * (l + r)), l / (r * (l + r)));
                first.push([a, -(a + c), c]);
                let (a, c) = (2.0 / (l * (l + r)), 2.0 / (r * (l + r)));
                second.push([a, -(a + c), c]);
            }
        }
        Self {
            prices,
            spot,
            density,
            first,
            second,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.prices.len()
    }

    /// Weights of the first and second derivative at a node.
    pub(crate) fn differences(&self, i: usize) -> ([f64; 3], [f64; 3]) {
        (self.first[i], self.second[i])
    }

    /// The range of prices closer to a node than to any other.
    pub(crate) fn cell(&self, i: usize) -> (f64, f64) {
        let p = &self.prices;
        let low = if i == 0 {
            p[0]
        } else {
            0.5 * (p[i - 1] + p[i])
        };
        let high = p.get(i + 1).map_or(p[i], |next| 0.5 * (p[i] + next));
        (low, high)
    }

    /// First and second derivative at the spot price, using nodes from one position
    /// up to another.
    pub(crate) fn slopes(&self, values: &[f64], (from, to): (usize, usize)) -> (f64, f64) {
        let count = (to + 1 - from).min(5);
        let start = self.spot.saturating_sub(2).clamp(from, to + 1 - count);
        let x: Vec<f64> = (start..start + count)
            .map(|i| self.prices[i] - self.prices[self.spot])
            .collect();
        // Newton's divided differences, then the derivatives of the polynomial at 0.
        let mut d = values[start..start + count].to_vec();
        for k in 1..count {
            for i in (k..count).rev() {
                d[i] = (d[i] - d[i - 1]) / (x[i] - x[i - k]);
            }
        }
        let (mut p, mut p1, mut p2) = (0.0, 0.0, 0.0);
        for i in (0..count).rev() {
            p2 = p1 * 2.0 - x[i] * p2;
            p1 = p - x[i] * p1;
            p = d[i] - x[i] * p;
        }
        (p1, p2)
    }

    /// The node closest to a price.
    pub(crate) fn nearest(&self, price: f64) -> usize {
        let after = self.prices.partition_point(|&p| p < price);
        let gap = |i: usize| {
            self.prices
                .get(i)
                .map_or(f64::INFINITY, |p| (p - price).abs())
        };
        match after.checked_sub(1) {
            Some(before) if gap(before) < gap(after) => before,
            _ => after,
        }
    }

    /// Values just before the price falls by an amount.
    pub(crate) fn dropped<T: Real>(&self, values: &[T], drop: f64) -> Vec<T> {
        let shifted = |&price: &f64| {
            let (start, weights) = self.interpolation(price - drop);
            let mut total = T::from(0.0);
            for (&x, weight) in values[start..].iter().zip(weights) {
                total += x * weight;
            }
            total
        };
        self.prices.iter().map(shifted).collect()
    }

    /// Chances of each node after the price falls by an amount: the opposite of
    /// [`dropped`](Self::dropped).
    pub(crate) fn fallen<T: Real>(&self, chances: &[T], drop: f64) -> Vec<T> {
        let mut fallen = vec![T::from(0.0); chances.len()];
        for (&price, &chance) in self.prices.iter().zip(chances) {
            let (first, weights) = self.interpolation(price - drop);
            for (x, weight) in fallen[first..].iter_mut().zip(weights) {
                *x += chance * weight;
            }
        }
        fallen
    }

    /// Weights of four nodes that give the value at a price.
    pub(crate) fn interpolation(&self, price: f64) -> (usize, [f64; 4]) {
        let p = &self.prices;
        if price <= p[0] {
            return (0, [1.0, 0.0, 0.0, 0.0]);
        }
        let start = p
            .partition_point(|&x| x <= price)
            .saturating_sub(2)
            .min(p.len() - 4);
        let weights = std::array::from_fn(|i| {
            let others = (0..4).filter(|&j| j != i);
            others
                .map(|j| (price - p[start + j]) / (p[start + i] - p[start + j]))
                .product()
        });
        (start, weights)
    }
}

/// How fast the price spreads over one step: half its variance.
#[derive(Debug, Clone)]
pub(crate) enum Spread<T> {
    /// As a share of the squared price.
    Same(T),
    /// In squared prices, at each node.
    Nodes(Vec<T>),
}

/// One step through time.
#[derive(Debug, Clone)]
pub(crate) struct Step<T> {
    /// Forward price at the start of the step over that at the end.
    pub(crate) fall: T,
    /// Discount factor of the step.
    pub(crate) discount: T,
    pub(crate) spread: Spread<T>,
    /// Fall of the price over the step at each node, on top of `fall`. It can be empty.
    pub(crate) pull: Vec<T>,
    /// What happens at the end of the step.
    pub(crate) event: Event,
}

/// What happens at a moment, in this order.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Event {
    /// The price falls by a cash dividend.
    pub(crate) drop: f64,
    /// The price enters an average.
    pub(crate) average: bool,
    /// Barriers watched on some days only are looked at.
    pub(crate) look: bool,
    /// Options with a choice of days can be exercised.
    pub(crate) exercise: bool,
}

/// When an option can be exercised before it expires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Exercise {
    Never,
    /// At events.
    Sometimes,
    Always,
}

/// Levels that replace the value of a claim, by node.
#[derive(Debug, Clone)]
pub(crate) struct Knocked {
    /// Share of the prices around each node that is on or beyond a level.
    pub(crate) share: Vec<f64>,
    pub(crate) value: Vec<f64>,
    /// Whether levels count at all times, or only when looked at.
    pub(crate) always: bool,
}

/// What is valued, by node. If the last step ends with a dividend, the payoff is by price
/// before it.
#[derive(Debug, Clone)]
pub(crate) struct Claim {
    pub(crate) payoff: Vec<f64>,
    pub(crate) exercise: Exercise,
    /// What exercise pays, which can differ from the payoff where that is averaged.
    pub(crate) exercised: Vec<f64>,
    pub(crate) knocked: Option<Knocked>,
    /// The same by price before it falls by a dividend, for each amount.
    pub(crate) dropped: Vec<(f64, Knocked)>,
}

/// The equations of one step: each node's value from itself and its neighbours.
pub(crate) struct Rows<T> {
    below: Vec<T>,
    own: Vec<T>,
    above: Vec<T>,
}

/// Least spread at a node for which no weight is negative.
fn least_spread<T: Real>(mesh: &Mesh, drift: T, i: usize) -> T {
    let p = &mesh.prices;
    if i == 0 || i + 1 == p.len() {
        return 0.0.into();
    }
    if drift.value() > 0.0 {
        drift * (0.5 * p[i] * (p[i + 1] - p[i]))
    } else {
        -drift * (0.5 * p[i] * (p[i] - p[i - 1]))
    }
}

impl<T: Real> Rows<T> {
    pub(crate) fn new(mesh: &Mesh, step: &Step<T>) -> Self {
        let count = mesh.len();
        let common = -step.fall + 1.0;
        let mut rows = Self {
            below: Vec::with_capacity(count),
            own: Vec::with_capacity(count),
            above: Vec::with_capacity(count),
        };
        for i in 0..count {
            let price = mesh.prices[i];
            let spread = match &step.spread {
                Spread::Same(half) => *half * (price * price),
                Spread::Nodes(halves) => halves[i],
            };
            let drift = match step.pull.get(i) {
                Some(&pull) => common - pull / price,
                None => common,
            };
            let least = least_spread(mesh, drift, i);
            let spread = if spread.value() < least.value() {
                least
            } else {
                spread
            };
            let (first, second) = (mesh.first[i], mesh.second[i]);
            let weight = |k: usize| -(spread * second[k] + drift * (price * first[k]));
            rows.below.push(weight(0));
            rows.own.push(weight(1) + 1.0);
            rows.above.push(weight(2));
        }
        rows
    }

    /// The part of the work that many values of one step share. It starts at the lowest
    /// node if `upwards`, and at the highest otherwise.
    pub(crate) fn eliminated(&self, upwards: bool) -> Eliminated<T> {
        let count = self.own.len();
        let (from, to) = if upwards {
            (&self.below, &self.above)
        } else {
            (&self.above, &self.below)
        };
        let mut shared = Eliminated {
            upwards,
            pull: Vec::with_capacity(count),
            inverse: Vec::with_capacity(count),
            ratio: Vec::with_capacity(count),
        };
        let mut last = T::from(0.0);
        for k in 0..count {
            let i = if upwards { k } else { count - 1 - k };
            let inverse = T::from(1.0) / (self.own[i] - from[i] * last);
            last = to[i] * inverse;
            shared.pull.push(from[i] * inverse);
            shared.inverse.push(inverse);
            shared.ratio.push(last);
        }
        shared
    }

    fn transposed(self) -> Self {
        let zero = T::from(0.0);
        let last = self.own.len() - 1;
        let below = std::iter::once(zero)
            .chain(self.above[..last].iter().copied())
            .collect();
        let above = self.below[1..]
            .iter()
            .copied()
            .chain(std::iter::once(zero))
            .collect();
        Self {
            below,
            own: self.own,
            above,
        }
    }

    /// Solves for the values, some of which are given.
    fn solve(&self, right: &[T], given: impl Fn(usize) -> Option<T>) -> Vec<T> {
        let count = right.len();
        let mut ratios: Vec<T> = Vec::with_capacity(count);
        let mut x: Vec<T> = Vec::with_capacity(count);
        for i in 0..count {
            if let Some(value) = given(i) {
                ratios.push(0.0.into());
                x.push(value);
                continue;
            }
            let (mut own, mut value) = (self.own[i], right[i]);
            if i > 0 {
                own = own - self.below[i] * ratios[i - 1];
                value = value - self.below[i] * x[i - 1];
            }
            let inverse = T::from(1.0) / own;
            ratios.push(self.above[i] * inverse);
            x.push(value * inverse);
        }
        for i in (0..count - 1).rev() {
            x[i] = x[i] - ratios[i] * x[i + 1];
        }
        x
    }

    fn plain(&self) -> Rows<f64> {
        let plain = |x: &[T]| x.iter().map(|x| x.value()).collect();
        Rows {
            below: plain(&self.below),
            own: plain(&self.own),
            above: plain(&self.above),
        }
    }
}

/// [`Rows`] of which one side is solved for, by position in the order of elimination.
pub(crate) struct Eliminated<T> {
    upwards: bool,
    pull: Vec<T>,
    inverse: Vec<T>,
    ratio: Vec<T>,
}

impl<T: Real> Eliminated<T> {
    /// Solves for the first `count` values in the order of elimination, times a factor on
    /// the right-hand side. The others are zero and stay so.
    pub(crate) fn solve(&self, values: &mut [T], factor: T, count: usize) {
        let last = values.len() - 1;
        let place = |k: usize| if self.upwards { k } else { last - k };
        let mut before = T::from(0.0);
        for k in 0..count {
            let x = &mut values[place(k)];
            before = *x * factor * self.inverse[k] - self.pull[k] * before;
            *x = before;
        }
        let mut after = T::from(0.0);
        for k in (0..count).rev() {
            let x = &mut values[place(k)];
            after = *x - self.ratio[k] * after;
            *x = after;
        }
    }
}

/// Finds where exercise is best, starting from a guess: there the value is what
/// exercise pays, and elsewhere it is more.
fn choose(rows: &Rows<f64>, right: &[f64], claim: &Claim, best: &mut [bool]) {
    let pays = &claim.exercised;
    let last = right.len() - 1;
    let fixed = |i: usize| claim.fixed(i);
    // Every round improves the choice, so it ends. The limit guards against rounding.
    for _ in 0..100 {
        let x = rows.solve(right, |i| fixed(i).or(best[i].then_some(pays[i])));
        let mut changed = false;
        for i in 0..=last {
            let noise = 1e-13 * (1.0 + pays[i].abs());
            let next = if best[i] {
                let mut left = rows.own[i] * x[i];
                if i > 0 {
                    left += rows.below[i] * x[i - 1];
                }
                if i < last {
                    left += rows.above[i] * x[i + 1];
                }
                left >= right[i] - noise
            } else {
                x[i] < pays[i] - noise
            };
            changed |= next != best[i];
            best[i] = next;
        }
        if !changed {
            break;
        }
    }
}

impl Claim {
    /// The value at a node that is always beyond a level.
    pub(crate) fn fixed(&self, i: usize) -> Option<f64> {
        let k = self.knocked.as_ref()?;
        (k.always && k.share[i] >= 1.0).then_some(k.value[i])
    }

    /// Applies the levels to values by price before a dividend.
    fn look<T: Real>(&self, values: &mut [T], drop: f64) {
        let shifted = self.dropped.iter().find(|x| x.0 == drop).map(|x| &x.1);
        if let Some(k) = shifted.or(self.knocked.as_ref()) {
            for (i, x) in values.iter_mut().enumerate() {
                if k.share[i] > 0.0 {
                    *x = *x * (1.0 - k.share[i]) + k.share[i] * k.value[i];
                }
            }
        }
    }

    fn exercise<T: Real>(&self, values: &mut [T]) {
        for (x, &pays) in values.iter_mut().zip(&self.exercised) {
            if pays > x.value() {
                *x = pays.into();
            }
        }
    }

    /// First and last node around the spot price up to which no level is crossed.
    /// Beyond one, values follow another line.
    pub(crate) fn inside(&self, mesh: &Mesh) -> (usize, usize) {
        let inside = |i: &usize| self.knocked.as_ref().is_none_or(|k| k.share[*i] < 1.0);
        let from = (0..=mesh.spot).rev().take_while(inside).last();
        let to = (mesh.spot..mesh.len()).take_while(inside).last();
        match (from, to) {
            // The first node beyond is on the level.
            (Some(from), Some(to)) => (from.saturating_sub(1), (to + 1).min(mesh.len() - 1)),
            _ => (0, mesh.len() - 1),
        }
    }

    /// Values at the start of the first step. The second result says whether
    /// exercise is best at the spot price.
    pub(crate) fn solve<T: Real>(&self, mesh: &Mesh, steps: &[Step<T>]) -> (Vec<T>, bool) {
        let mut values: Vec<T> = self.payoff.iter().map(|&x| T::from(x)).collect();
        let mut best = vec![false; values.len()];
        for (k, step) in steps.iter().enumerate().rev() {
            self.meet(mesh, step.event, k + 1 == steps.len(), &mut values);
            values = self.advance(mesh, step, &values, &mut best);
        }
        (values, best[mesh.spot])
    }

    /// Takes values back through the event at the end of a step.
    pub(crate) fn meet<T: Real>(
        &self,
        mesh: &Mesh,
        event: Event,
        is_last: bool,
        values: &mut Vec<T>,
    ) {
        if !is_last {
            if event.exercise && self.exercise == Exercise::Sometimes {
                self.exercise(values);
            }
            if event.drop > 0.0 {
                *values = mesh.dropped(values, event.drop);
            }
        }
        // Values jump at a level only after a look, so the dividend comes first.
        let always = self.knocked.as_ref().is_some_and(|k| k.always);
        if if always { is_last } else { event.look } {
            self.look(values, event.drop);
        }
        if event.drop > 0.0 && self.exercise == Exercise::Always {
            self.exercise(values);
        }
    }

    /// Values at the start of a step from those just before the event at its end. `best` is where exercise
    /// was best before, and then where it is now.
    fn advance<T: Real>(
        &self,
        mesh: &Mesh,
        step: &Step<T>,
        values: &[T],
        best: &mut [bool],
    ) -> Vec<T> {
        let rows = Rows::new(mesh, step);
        let right: Vec<T> = values.iter().map(|&x| x * step.discount).collect();
        if self.exercise == Exercise::Always {
            let plain: Vec<f64> = right.iter().map(|x| x.value()).collect();
            choose(&rows.plain(), &plain, self, best);
        }
        rows.solve(&right, |i| {
            let exercised = || best[i].then_some(self.exercised[i]);
            self.fixed(i).or_else(exercised).map(T::from)
        })
    }
}

/// The distribution of the price at a moment.
///
/// Dividends still to come have a known value, below which the price cannot fall. The
/// variance is that of the rest of the price.
#[derive(Debug, Clone)]
pub(crate) struct Moment<T> {
    /// Forward value of the rest.
    pub(crate) risky: T,
    /// Value of the dividends to come.
    pub(crate) floor: T,
    /// Total implied variance of the rest, by node.
    pub(crate) variances: Vec<T>,
}

/// What a local volatility has to agree with at the end of a step.
pub(crate) struct Target<T> {
    pub(crate) end: Moment<T>,
    /// The same once a dividend is paid then.
    pub(crate) after: Option<Moment<T>>,
    /// Time up to the end of the step, and length of the step, over the whole time.
    pub(crate) time: f64,
    pub(crate) length: f64,
}

/// Chances below this are too small to repair anything with.
const RARE: f64 = 1e-9;

/// How fast missing option value is made up for, relative to the whole time, and the
/// time up to which this is phased in.
const REPAIR: f64 = 60.0;
const PHASE: f64 = 0.5;

/// Sets the spread of every step to the local volatility that agrees with implied
/// variances. `start` is the distribution today.
///
/// This is Dupire's formula, with derivatives in the strike taken on the mesh. What the
/// steps so far have missed of the values of European options is added little by
/// little, so that the mesh returns these values as far as they allow no arbitrage.
/// Adding it at once would make the spread uneven, which spoils deltas and gammas.
///
/// With a random variance, `crowd` takes the steps instead.
pub(crate) fn calibrate<T: Real>(
    mesh: &Mesh,
    steps: &mut [Step<T>],
    start: &Moment<T>,
    targets: &[Target<T>],
    mut crowd: Option<&mut Crowd<'_, T>>,
) {
    let (prices, count) = (&mesh.prices, mesh.len());
    let zero = T::from(0.0);
    // Logarithms of the rest of the price at each node, if it can get there.
    let measure = |floor: T| -> Vec<Option<T>> {
        let one = |&p: &f64| (p > floor.value()).then(|| (-floor + p).ln());
        prices.iter().map(one).collect()
    };
    let mut start = start;
    let mut logs = measure(start.floor);
    let mut chances = vec![zero; count];
    chances[mesh.spot] = 1.0.into();
    // Option values at the start of the step.
    let mut values: Option<Vec<T>> = None;
    for (step, target) in steps.iter_mut().zip(targets) {
        let (end, next) = (&target.end, &target.end.variances);
        let same_floor = end.floor.value() == 0.0 && start.floor.value() == 0.0;
        let before_logs = (!same_floor).then(|| std::mem::replace(&mut logs, measure(end.floor)));
        // How far the forward of the rest moves.
        let growth = (end.risky / start.risky).ln();
        let centre = end.risky.ln();

        // What options are worth at the prices where the steps so far arrived: puts up
        // to the spot price and calls above it.
        let mut missed = vec![zero; count];
        if let Some(values) = &values {
            let mut sums = [zero; 2];
            for i in 0..=mesh.spot {
                missed[i] = values[i] - (sums[0] * prices[i] - sums[1]);
                sums[0] += chances[i];
                sums[1] += chances[i] * prices[i];
            }
            let mut sums = [zero; 2];
            for i in (mesh.spot + 1..count).rev() {
                missed[i] = values[i] - (sums[1] - sums[0] * prices[i]);
                sums[0] += chances[i];
                sums[1] += chances[i] * prices[i];
            }
        }
        let phase = (target.time / PHASE).min(1.0);
        let repair = (REPAIR * target.length * phase * phase).min(1.0);

        let mut spreads = vec![zero; count];
        for i in 1..count - 1 {
            let w = next[i];
            let (Some(before), Some(own), Some(after)) = (logs[i - 1], logs[i], logs[i + 1]) else {
                continue;
            };
            let rest = -end.floor + prices[i];
            let (l, r) = (own - before, after - own);
            let (before, after) = ((w - next[i - 1]) / l, (next[i + 1] - w) / r);
            let slope = (before * r + after * l) / (l + r);
            let bend = (after - before) * 2.0 / (l + r);
            let y = own - centre;
            // Chance of the price over that without a smile.
            let ratio = y / w;
            let relative = -(ratio * slope)
                + 1.0
                + (ratio * ratio - T::from(1.0) / w - 0.25) * slope * slope * 0.25
                + bend * 0.5;
            let square = rest * rest * 0.5;
            // The node moves against the forward of the rest.
            let moved = match &before_logs {
                Some(before) => before[i].map_or(zero, |b| own - b) - growth,
                None => -growth,
            };
            let mut found = (w - start.variances[i] - slope * moved) * square / relative;

            let (l, r) = (prices[i] - prices[i - 1], prices[i + 1] - prices[i]);
            let d2 = -(y / w.sqrt()) - w.sqrt() * 0.5;
            let normal = (d2 * d2 * -0.5).exp() * (0.5 * std::f64::consts::FRAC_1_PI).sqrt();
            let chance = relative * normal * (0.5 * (l + r)) / (rest * w.sqrt());
            if chance.value() > RARE {
                found += missed[i] * (repair * 0.5 * (l + r)) / chance;
            }
            let usual = w * (square * target.length / target.time);
            let (least, most) = (usual * 0.01, usual * 25.0);
            // Without a chance to be there, there is arbitrage.
            spreads[i] = if relative.value() <= 0.0 || found.value() > most.value() {
                most
            } else if found.value() < least.value() {
                least
            } else {
                found
            };
        }
        step.spread = Spread::Nodes(spreads);
        chances = match &mut crowd {
            Some(crowd) => crowd.advance(mesh, step),
            None => {
                let next = Rows::new(mesh, step).transposed().solve(&chances, |_| None);
                if step.event.drop > 0.0 {
                    mesh.fallen(&next, step.event.drop)
                } else {
                    next
                }
            }
        };
        start = target.after.as_ref().unwrap_or(end);
        if target.after.is_some() {
            logs = measure(start.floor);
        }
        let value = |i: usize| {
            let kind = if i <= mesh.spot {
                OptionKind::Put
            } else {
                OptionKind::Call
            };
            let rest = -start.floor + prices[i];
            if rest.value() <= 0.0 {
                return zero;
            }
            rest * black(
                kind,
                start.risky / rest,
                1.0,
                start.variances[i].sqrt(),
                1.0.into(),
            )
        };
        values = Some((0..count).map(value).collect());
    }
}
