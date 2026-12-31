// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. The best and worst of two follow R. Stulz, "Options on the
// minimum or the maximum of two risky assets" (1982); spreads follow E. Kirk, "Correlation
// in the energy markets" (1995), and P. Bjerksund and G. Stensland, "Closed form spread
// option valuation" (2014); weighted baskets follow J. Choi, "Sum of all
// Black-Scholes-Merton models: an efficient pricing method for spread, basket, and Asian
// options" (2018), with other factors and with every root of the sum.

//! Expected payoffs on several prices at one date, with their derivatives.
//!
//! The prices are lognormal together. For such prices, the derivative with respect to a
//! covariance is a second derivative with respect to the forwards, so exact methods need
//! only the latter.

use oxi_ito_math::{exp, hypot, ln};
use std::sync::OnceLock;

use oxi_ito_math::{
    Curved, Real, bivariate_normal_cdf, gauss_hermite, normal_cdf, normal_density, symmetric_eigen,
};

use crate::OptionKind;
use crate::black::black;

/// Prices at one date.
#[derive(Debug, Clone)]
pub(crate) struct Joint {
    pub(crate) forwards: Vec<f64>,
    /// Standard deviations of the logarithms.
    pub(crate) deviations: Vec<f64>,
    /// Row by row.
    pub(crate) correlations: Vec<f64>,
}

/// Expected payoff and its derivatives.
#[derive(Debug, Clone, Default)]
pub(crate) struct Worth {
    pub(crate) value: f64,
    /// With respect to the logarithm of each forward.
    pub(crate) forwards: Vec<f64>,
    /// Second derivatives with respect to two forwards, times both, row by row.
    pub(crate) seconds: Vec<f64>,
    pub(crate) deviations: Vec<f64>,
    /// With respect to the correlation of each pair, row by row.
    pub(crate) correlations: Vec<f64>,
}

impl Joint {
    fn len(&self) -> usize {
        self.forwards.len()
    }

    /// Adds what follows from second derivatives.
    fn complete(&self, value: f64, forwards: Vec<f64>, seconds: Vec<f64>) -> Worth {
        let (n, s) = (self.len(), &self.deviations);
        let along = |i: usize| -> f64 {
            let one = |j: usize| seconds[i * n + j] * self.correlations[i * n + j] * s[j];
            (0..n).map(one).sum()
        };
        let pair = |k: usize| {
            let (i, j) = (k / n, k % n);
            if i == j {
                0.0
            } else {
                seconds[k] * s[i] * s[j]
            }
        };
        Worth {
            value,
            forwards,
            deviations: (0..n).map(along).collect(),
            correlations: (0..n * n).map(pair).collect(),
            seconds,
        }
    }

    /// The payoff at the forwards, for prices that are certain.
    fn certain(&self, sign: f64, weights: &[f64], strike: f64) -> Worth {
        let n = self.len();
        let sum: f64 = self.forwards.iter().zip(weights).map(|(f, w)| f * w).sum();
        let gain = sign * (sum - strike);
        let on = f64::from(u8::from(gain > 0.0));
        let slopes = self.forwards.iter().zip(weights);
        self.complete(
            gain.max(0.0),
            slopes.map(|(f, w)| on * sign * f * w).collect(),
            vec![0.0; n * n],
        )
    }
}

/// An option on the best or the worst of two prices.
pub(crate) fn best_or_worst(joint: &Joint, kind: OptionKind, is_best: bool, strike: f64) -> Worth {
    let (f, s) = (&joint.forwards, &joint.deviations);
    let (sign, pick, rho) = (
        kind.sign(),
        if is_best { 1.0 } else { -1.0 },
        joint.correlations[1],
    );
    // Deviation of the ratio of both prices, without cancellation if they move together.
    let apart = ((s[0] - s[1]).powi(2) + 2.0 * s[0] * s[1] * (1.0 - rho)).sqrt();
    let ratio = ln(f[0] / f[1]);
    if apart < 1e-9 {
        // The same price wins in every case.
        let first = if pick * ratio >= 0.0 { 1.0 } else { 0.0 };
        return basket(joint, kind, &[first, 1.0 - first], strike);
    }
    // Between infinite distances and those at which nothing moves.
    let over = |x: f64, deviation: f64| {
        if deviation > 1e-12 {
            x / deviation
        } else if x > 0.0 {
            f64::INFINITY
        } else {
            f64::NEG_INFINITY
        }
    };
    let mut value = 0.0;
    let (mut forwards, mut seconds) = (vec![0.0; 2], vec![0.0; 4]);
    for (i, j) in [(0, 1), (1, 0)] {
        // Chances that this price is the one that counts, and that it is worth exercising.
        let own = if strike > 0.0 {
            over(ln(f[i] / strike), s[i])
        } else {
            f64::INFINITY
        };
        let toward = if i == 0 { ratio } else { -ratio };
        let correlation = (sign * pick * (s[i] - rho * s[j]) / apart).clamp(-1.0, 1.0);
        let root = s[j] * ((1.0 - rho) * (1.0 + rho)).sqrt() / apart;
        // With the price itself as the unit of value, and with cash.
        let a = sign * (own + 0.5 * s[i]);
        let b = pick * (toward / apart + 0.5 * apart);
        let shift = 0.5 * (s[j] * s[j] - s[i] * s[i]);
        let (a0, b0) = (sign * (own - 0.5 * s[i]), pick * (toward + shift) / apart);
        let asset = sign * f[i] * bivariate_normal_cdf(a, b, correlation);
        value += asset;
        if strike > 0.0 {
            value -= sign * strike * bivariate_normal_cdf(a0, b0, correlation);
        }
        forwards[i] = asset;
        // How likely one limit is met if the other is exactly.
        let given = |x: f64, y: f64| {
            let rest = y - correlation * x;
            if rest == 0.0 {
                0.5
            } else {
                normal_cdf(rest / root.max(1e-300))
            }
        };
        let at_strike = if a.is_finite() {
            f[i] * normal_density(a) * given(a, b) / s[i]
        } else {
            0.0
        };
        let at_tie = if a.is_finite() {
            normal_density(b) * given(b, a)
        } else if a > 0.0 {
            normal_density(b)
        } else {
            0.0
        };
        let at_tie = sign * pick * f[i] * at_tie / apart;
        seconds[i * 2 + i] = at_strike + at_tie;
        // Equal for both, so they are averaged.
        seconds[1] -= 0.5 * at_tie;
        seconds[2] -= 0.5 * at_tie;
    }
    joint.complete(value.max(0.0), forwards, seconds)
}

/// How a spread option is valued by a formula.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Spread {
    Kirk,
    BjerksundStensland,
}

impl Spread {
    /// Value for a strike of zero or more.
    fn value<T: Real>(self, sign: f64, [f1, f2]: [T; 2], [s1, s2]: [T; 2], rho: T, k: f64) -> T {
        let whole = f2 + k;
        let share = f2 / whole;
        let variance = s1 * s1 + share * share * s2 * s2 - rho * share * s1 * s2 * 2.0;
        if variance.value() <= 1e-24 {
            let gain = (f1 - whole) * sign;
            return if gain.value() > 0.0 { gain } else { 0.0.into() };
        }
        let deviation = variance.sqrt();
        let value = match self {
            // The second price and the strike together are taken to be lognormal.
            Self::Kirk => {
                let kind = if sign > 0.0 {
                    OptionKind::Call
                } else {
                    OptionKind::Put
                };
                black(kind, f1 / whole, 1.0, deviation, 1.0.into()) * whole
            }
            // What is gained by exercising if the first price is above a power of the
            // second, which is close to the best choice.
            Self::BjerksundStensland => {
                let place = (f1 / whole).ln();
                let chance = |shift: T| (((place + shift) / deviation) * sign).normal_cdf();
                let first = chance(variance * 0.5);
                let across = rho * s1 * s2;
                let second = chance(across - s1 * s1 * 0.5 + s2 * s2 * share * (share * 0.5 - 1.0));
                let cash = chance((share * share * s2 * s2 - s1 * s1) * 0.5);
                (f1 * first - f2 * second - cash * k) * sign
            }
        };
        if value.value() > 0.0 {
            value
        } else {
            0.0.into()
        }
    }

    /// An option on the first price less the second.
    pub(crate) fn worth(self, joint: &Joint, kind: OptionKind, strike: f64) -> Worth {
        if strike < 0.0 {
            // A call then gives up the second price for the first and cash: it is a put on
            // the second less the first.
            let swapped = Joint {
                forwards: vec![joint.forwards[1], joint.forwards[0]],
                deviations: vec![joint.deviations[1], joint.deviations[0]],
                correlations: joint.correlations.clone(),
            };
            let other = match kind {
                OptionKind::Call => OptionKind::Put,
                OptionKind::Put => OptionKind::Call,
            };
            let mut worth = self.worth(&swapped, other, -strike);
            worth.forwards.reverse();
            worth.seconds.reverse();
            worth.deviations.reverse();
            return worth;
        }
        let (f, s) = (&joint.forwards, &joint.deviations);
        // Second derivatives along the logarithms, less the first ones.
        let along = |first: f64, second: f64| {
            let unit = Curved::<4>::variable(1.0, 0);
            let one = |f: f64, moves: f64| (unit * moves + (1.0 - moves)) * f;
            self.value(
                kind.sign(),
                [one(f[0], first), one(f[1], second)],
                [Curved::variable(s[0], 1), Curved::variable(s[1], 2)],
                Curved::variable(joint.correlations[1], 3),
                strike,
            )
        };
        let (first, second, both) = (along(1.0, 0.0), along(0.0, 1.0), along(1.0, 1.0));
        let [d1, v1, v2, rho] = first.slopes();
        let across = 0.5 * (both.second() - first.second() - second.second());
        Worth {
            value: first.value(),
            forwards: vec![d1, second.slopes()[0]],
            seconds: vec![first.second(), across, across, second.second()],
            deviations: vec![v1, v2],
            correlations: vec![0.0, rho, rho, 0.0],
        }
    }
}

/// Aim for the error of leaving out a factor or a point, relative to the size of the
/// moves of the sum.
const TOLERANCE: f64 = 1e-10;
/// Most points of a Gauss-Hermite rule. Evenly spaced points take over beyond it.
const POINTS: usize = 24;
/// Aim for the joint effect of factors that are left to add up.
const JOINT: f64 = 1e-8;
/// Most points for all factors together.
const NODES: f64 = 20_000.0;
/// Products of weights below this are left out.
const LEAST: f64 = 1e-11;
/// How far from the middle prices are followed, in deviations.
const REACH: f64 = 9.0;
/// The same for evenly spaced points.
const EVEN_REACH: f64 = 6.3;

fn rule(n: usize) -> &'static [(f64, f64)] {
    static RULES: [OnceLock<Vec<(f64, f64)>>; POINTS + 1] = [const { OnceLock::new() }; POINTS + 1];
    RULES[n].get_or_init(|| gauss_hermite(n))
}

/// How to integrate over a factor.
#[derive(Debug, Clone, Copy)]
enum Points {
    Hermite(f64),
    /// This many, at equal distances. Smooth functions converge fast with them too, and
    /// faster if they change quickly.
    Even(f64),
}

impl Points {
    /// Enough for a factor that moves the sum by `ratio` times as much as the first one
    /// does, which smooths the bend of the payoff.
    fn enough(ratio: f64) -> Self {
        let square = ratio * ratio;
        let hermite = (ln(TOLERANCE) / ln(square / (1.0 + square))).ceil() + 1.0;
        let even = (2.0 * EVEN_REACH * (1.0 + square).sqrt()).ceil();
        if hermite <= POINTS as f64 && hermite <= even {
            Self::Hermite(hermite)
        } else {
            Self::Even(even)
        }
    }

    fn count(self) -> f64 {
        match self {
            Self::Hermite(n) | Self::Even(n) => n,
        }
    }

    /// Points with their weights. `own` has the deviations of the prices.
    fn list(self, own: &[f64]) -> Vec<(f64, f64)> {
        match self {
            Self::Hermite(n) => rule(n as usize).to_vec(),
            Self::Even(n) => {
                // Weighted by a price, the middle moves by its deviation.
                let low = own.iter().fold(0.0f64, |m, v| m.min(*v)) - EVEN_REACH;
                let high = own.iter().fold(0.0f64, |m, v| m.max(*v)) + EVEN_REACH;
                let step = 2.0 * EVEN_REACH / n;
                let count = ((high - low) / step).ceil() as usize;
                let point = |k: usize| low + step * (k as f64 + 0.5);
                (0..count)
                    .map(|k| (point(k), step * normal_density(point(k))))
                    .collect()
            }
        }
    }
}

/// A factor other than the first.
struct Other {
    /// Deviation of each price.
    own: Vec<f64>,
    /// How much it matters: its effect on the sum, over that of the first factor.
    weight: f64,
    points: Points,
}

/// A way to split prices into independent normal factors.
struct Split {
    /// The factor that is integrated in closed form.
    first: Vec<f64>,
    /// The others, from the most important on.
    others: Vec<Other>,
    /// How many of them are integrated together. Each of the rest is so little important
    /// that it is integrated with the rest of these at zero.
    together: usize,
    nodes: f64,
}

/// Points of a rule: the weight, and what every price is multiplied by.
type Table = Vec<(f64, Vec<f64>)>;

/// Independent normal factors that add up to the logarithms of prices.
struct Factors {
    first: Vec<f64>,
    together: Vec<Table>,
    single: Vec<Table>,
}

impl Split {
    /// Splits prices with these amounts, of which none is zero, into a given first factor
    /// and those that remain. `rest` has them as moves of each amount.
    fn new(
        amounts: &[f64],
        mut first: Vec<f64>,
        rest: impl Iterator<Item = Vec<f64>>,
        strike: f64,
    ) -> Self {
        let sum = |x: &mut dyn Iterator<Item = f64>| x.sum::<f64>();
        let slope = sum(&mut amounts.iter().zip(&first).map(|(a, v)| a * v));
        if slope < 0.0 {
            first.iter_mut().for_each(|v| *v = -*v);
        }
        let bend = sum(&mut amounts.iter().zip(&first).map(|(a, v)| a * v * v));
        // How much the sum moves with the first factor.
        let size = hypot(slope, bend * std::f64::consts::FRAC_1_SQRT_2);
        let total = sum(&mut amounts.iter().map(|a| a.abs()));
        let line = Line {
            amounts: amounts.into(),
            first: &first,
            strike,
        };
        let rises = line.rises();
        let trend = line.trend();
        let mut turns = trend.is_none();
        let mut others: Vec<Other> = Vec::new();
        for moves in rest {
            let own: Vec<f64> = moves.iter().zip(amounts).map(|(m, a)| m / a).collect();
            let shift = sum(&mut moves.iter().copied()).abs();
            let curve = 0.5 * sum(&mut moves.iter().zip(&own).map(|(m, v)| (m * v).abs()));
            let joint = sum(&mut moves.iter().zip(&first).map(|(m, v)| m * v)).abs();
            let largest = shift.max(curve).max(joint);
            if largest <= 1e-13 * total {
                continue;
            }
            // Without a limit, a first factor that moves nothing would need endless points.
            let ratio = (largest / size).min(1e4);
            if ratio * ratio <= TOLERANCE {
                continue;
            }
            if !rises {
                // The other factors can bring the turn closer.
                let same = |z: &f64| line.moved(&own, *z).trend() == trend;
                turns = turns || ![-4.0, 4.0].iter().all(same);
            }
            let ratio = if turns {
                ratio
            } else {
                ratio.max(line.steepest(&own)).min(1e4)
            };
            others.push(Other {
                own,
                weight: largest / size,
                points: Points::enough(ratio),
            });
        }
        others.sort_by(|a, b| b.weight.total_cmp(&a.weight));
        fn counts(some: &[Other]) -> impl Iterator<Item = f64> {
            some.iter().map(|o| o.points.count())
        }
        // What is lost is the joint effect of two factors, of which neither matters much.
        let (mut together, mut squares, mut lost) = (others.len(), 0.0, 0.0);
        while together > 0 {
            let square = others[together - 1].weight.powi(2);
            lost += square * squares;
            squares += square;
            let all: f64 = counts(&others[..together]).product();
            if lost > JOINT && all <= NODES {
                break;
            }
            together -= 1;
        }
        let (some, rest) = others.split_at(together);
        // Where the sum turns back near the strike, values are not smooth in the other
        // factors, and more points hardly help.
        let nodes = if turns {
            10.0 * NODES
        } else {
            counts(some).product::<f64>() * (1.0 + counts(rest).sum::<f64>())
        };
        Self {
            first,
            others,
            together,
            nodes,
        }
    }

    fn tabulated(self) -> Factors {
        let table = |other: &Other| {
            let own = &other.own;
            let points = other.points.list(own);
            let mut table: Table = (points.iter())
                .map(|&(z, weight)| {
                    let factors = own.iter().map(|v| exp(v * (z - 0.5 * v)));
                    (weight, factors.collect())
                })
                .collect();
            let whole: f64 = table.iter().map(|t| t.0).sum();
            table.iter_mut().for_each(|t| t.0 /= whole);
            // Forwards stay exactly as they are, whatever the number of points.
            for i in 0..own.len() {
                let mean: f64 = table.iter().map(|(w, x)| w * x[i]).sum();
                table.iter_mut().for_each(|(_, x)| x[i] /= mean);
            }
            table
        };
        let (together, single) = self.others.split_at(self.together);
        Factors {
            together: together.iter().map(table).collect(),
            single: single.iter().map(table).collect(),
            first: self.first,
        }
    }
}

impl Factors {
    /// The split that needs the fewest points, or `None` if nothing moves. `covariance`
    /// is that of the logarithms.
    fn best(amounts: &[f64], covariance: &[f64], strike: f64) -> Option<Self> {
        let n = amounts.len();
        // Covariances of the amounts.
        let moves: Vec<f64> = (0..n * n)
            .map(|k| amounts[k / n] * amounts[k % n] * covariance[k])
            .collect();
        let total: f64 = amounts.iter().map(|a| a * a).sum();
        let scaled = |found: Vec<(f64, Vec<f64>)>| {
            let some = found.into_iter().filter(|f| f.0 > 0.0);
            some.map(|(l, u)| u.iter().map(|u| u * l.sqrt()).collect::<Vec<f64>>())
        };
        // The direction in which amounts move the most.
        let found = symmetric_eigen(&moves);
        if found.first().is_none_or(|f| f.0 <= 1e-24 * total) {
            return None;
        }
        let mut parts = scaled(found);
        let first = parts.next()?;
        let first = first.iter().zip(amounts).map(|(m, a)| m / a).collect();
        let widest = Split::new(amounts, first, parts, strike);

        let mut best = widest;
        // A first factor given by its moves of each amount, and what remains without it.
        let mut consider = |along: &[f64]| {
            let mut rest = moves.clone();
            for (k, x) in rest.iter_mut().enumerate() {
                *x -= along[k / n] * along[k % n];
            }
            let first = along.iter().zip(amounts).map(|(m, a)| m / a).collect();
            let found = Split::new(amounts, first, scaled(symmetric_eigen(&rest)), strike);
            if found.nodes <= best.nodes {
                best = found;
            }
        };
        // The direction in which the sum itself moves: no other factor then shifts it.
        let mut along: Vec<f64> = moves.chunks(n).map(|row| row.iter().sum()).collect();
        let variance: f64 = along.iter().sum();
        if variance > 1e-20 * total {
            along.iter_mut().for_each(|x| *x /= variance.sqrt());
            consider(&along);
            if along.iter().any(|&x| x < 0.0) {
                // The same if amounts that would move against the sum are held, so that it
                // only rises.
                if let Some(along) = held(&moves, n) {
                    consider(&along);
                }
            }
        }
        Some(best.tabulated())
    }

    /// Calls `f` with the amounts at each point of the other factors and its weight.
    fn visit(&self, amounts: &[f64], f: &mut impl FnMut(&[f64], f64)) {
        fn descend(tables: &[Table], amounts: &[f64], weight: f64, f: &mut dyn FnMut(&[f64], f64)) {
            let Some((table, rest)) = tables.split_first() else {
                return f(amounts, weight);
            };
            let mut moved = vec![0.0; amounts.len()];
            for (share, factors) in table {
                if weight * share < LEAST {
                    continue;
                }
                for i in 0..amounts.len() {
                    moved[i] = amounts[i] * factors[i];
                }
                descend(rest, &moved, weight * share, f);
            }
        }
        let count = self.single.len() as f64;
        descend(&self.together, amounts, 1.0, &mut |amounts, weight| {
            // The effects of the single factors add up.
            if count != 1.0 {
                f(amounts, weight * (1.0 - count));
            }
            for table in self.single.chunks(1) {
                descend(table, amounts, weight, f);
            }
        });
    }
}

/// Moves of amounts in the direction of their sum, with some of them held so that none
/// moves against it.
fn held(moves: &[f64], n: usize) -> Option<Vec<f64>> {
    let mut left = moves.to_vec();
    let mut free = vec![true; n];
    loop {
        let along: Vec<f64> = left.chunks(n).map(|row| row.iter().sum()).collect();
        let against = (0..n).filter(|&i| free[i] && along[i] < 0.0);
        let Some(i) = against.min_by(|&i, &j| along[i].total_cmp(&along[j])) else {
            let variance: f64 = along.iter().sum();
            let whole: f64 = moves.iter().sum();
            return (variance > 1e-6 * whole)
                .then(|| along.iter().map(|x| x.max(0.0) / variance.sqrt()).collect());
        };
        // What is left of the others once this one is known.
        let own = left[i * n + i];
        let row: Vec<f64> = left[i * n..(i + 1) * n].to_vec();
        for (k, x) in left.iter_mut().enumerate() {
            *x = if k / n == i || k % n == i {
                0.0
            } else {
                *x - row[k / n] * row[k % n] / own
            };
        }
        free[i] = false;
    }
}

/// A sum of amounts that grow with one factor, less the strike.
struct Line<'a> {
    amounts: std::borrow::Cow<'a, [f64]>,
    first: &'a [f64],
    strike: f64,
}

impl Line<'_> {
    /// The sum less the strike, and its slope.
    fn at(&self, z: f64) -> (f64, f64) {
        let (mut total, mut slope) = (-self.strike, 0.0);
        for (a, v) in self.amounts.iter().zip(self.first) {
            let amount = a * exp(v * (z - 0.5 * v));
            total += amount;
            slope += amount * v;
        }
        (total, slope)
    }

    /// Whether no amount moves against the sum.
    fn rises(&self) -> bool {
        (self.amounts.iter().zip(self.first)).all(|(a, v)| a * v >= 0.0)
    }

    /// The same once another factor has moved to a place.
    fn moved(&self, other: &[f64], place: f64) -> Self {
        let one = |(a, v): (&f64, &f64)| a * exp(v * (place - 0.5 * v));
        Self {
            amounts: self.amounts.iter().zip(other).map(one).collect(),
            ..*self
        }
    }

    /// Whether the sum rises in all places that prices often reach, or falls in all of
    /// them. `None` if it turns.
    fn trend(&self) -> Option<bool> {
        const NEAR: f64 = 6.0;
        if self.rises() {
            return Some(true);
        }
        let least = self.first.iter().fold(0.0f64, |m, v| m.min(*v));
        let most = self.first.iter().fold(0.0f64, |m, v| m.max(*v));
        let mut rises = (0..=24).map(|k| {
            let z = -NEAR + least + (2.0 * NEAR + most - least) * f64::from(k) / 24.0;
            self.at(z).1 > 0.0
        });
        let first = rises.next()?;
        rises.all(|r| r == first).then_some(first)
    }

    /// How far the root of a sum moves with another factor, at most.
    fn steepest(&self, other: &[f64]) -> f64 {
        // Each amount alone would move it by this much, and the sum by less.
        let alone = other.iter().zip(self.first).map(|(o, v)| (o / v).abs());
        let limit = if self.rises() {
            alone.fold(0.0, f64::max)
        } else {
            f64::INFINITY
        };
        if limit <= 1.0 {
            return limit;
        }
        // How far the root moves, if both factors often get there together.
        let at = |place: f64| {
            let line = self.moved(other, place);
            let root = line.any_root();
            if hypot(root, place) > 6.0 {
                return None;
            }
            let (mut own, mut across) = (0.0, 0.0);
            for (i, a) in line.amounts.iter().enumerate() {
                let v = self.first[i];
                let amount = a * exp(v * (root - 0.5 * v));
                own += amount * v;
                across += amount * other[i];
            }
            // Fewer points will do where prices are rare.
            let square = (across / own).powi(2);
            let rarity = 0.5 * (root * root + place * place) / ln(TOLERANCE.recip());
            Some(((1.0 + square) * (1.0 - rarity) - 1.0).max(0.0).sqrt())
        };
        let mut most = 0.0f64;
        let mut last: Option<f64> = None;
        for place in (-10..=10).map(|k| 0.5 * f64::from(k)) {
            let found = at(place);
            most = most.max(found.unwrap_or(0.0));
            if place > -5.0 && found.is_some() != last.is_some() {
                // It is steepest just before it disappears.
                let (mut with, mut without) = if found.is_some() {
                    (place, place - 0.5)
                } else {
                    (place - 0.5, place)
                };
                for _ in 0..8 {
                    let middle = 0.5 * (with + without);
                    match at(middle) {
                        Some(ratio) => {
                            most = most.max(ratio);
                            with = middle;
                        }
                        None => without = middle,
                    }
                }
            }
            last = found;
        }
        most.min(limit)
    }

    /// The root of a sum that only rises, if it has one within reach. Otherwise, infinity
    /// if it is always below zero, and minus infinity if above.
    fn only_root(&self, guess: f64) -> f64 {
        const FAR: f64 = 40.0;
        let (mut under, mut over) = (-FAR, FAR);
        let mut z = guess.clamp(-FAR, FAR);
        for _ in 0..200 {
            // Amounts gained and given up, each with its slope.
            let mut gained = ((-self.strike).max(0.0), 0.0);
            let mut given = (self.strike.max(0.0), 0.0);
            for (a, v) in self.amounts.iter().zip(self.first) {
                let amount = a * exp(v * (z - 0.5 * v));
                let side = if *a > 0.0 { &mut gained } else { &mut given };
                side.0 += amount.abs();
                side.1 += amount * v;
            }
            if given.0 <= 0.0 {
                return f64::NEG_INFINITY;
            }
            if gained.0 <= 0.0 {
                return f64::INFINITY;
            }
            // The logarithm of the ratio is almost a straight line.
            let gap = ln(gained.0 / given.0);
            if gap < 0.0 {
                under = z;
            } else {
                over = z;
            }
            if over - under < 1e-12 {
                break;
            }
            let step = gap / (gained.1 / gained.0 + given.1 / given.0);
            let next = z - step;
            if (next - z).abs() < 1e-10 {
                z = next;
                break;
            }
            z = if next > under && next < over {
                next
            } else {
                0.5 * (under + over)
            };
        }
        if z >= FAR - 1e-6 {
            f64::INFINITY
        } else if z <= 1e-6 - FAR {
            f64::NEG_INFINITY
        } else {
            z
        }
    }

    /// The first root of a sum, or infinity.
    fn any_root(&self) -> f64 {
        if self.rises() {
            return self.only_root(0.0);
        }
        let mut found = Vec::new();
        self.roots(&mut found);
        found.first().copied().unwrap_or(f64::INFINITY)
    }

    /// Where the sign of a function changes between two points.
    fn between(mut low: f64, mut high: f64, f: impl Fn(f64) -> (f64, f64)) -> f64 {
        let rises = f(high).0 > 0.0;
        let mut z = 0.5 * (low + high);
        for _ in 0..80 {
            let (value, slope) = f(z);
            if (value > 0.0) == rises {
                high = z;
            } else {
                low = z;
            }
            let next = z - value / slope;
            if (next - z).abs() < 1e-11 || high - low < 1e-12 {
                break;
            }
            z = if next > low && next < high {
                next
            } else {
                0.5 * (low + high)
            };
        }
        z
    }

    /// All roots within reach of a sum that can rise and fall.
    fn roots(&self, found: &mut Vec<f64>) {
        const STEP: f64 = 0.5;
        let least = self.first.iter().fold(0.0f64, |m, v| m.min(*v));
        let most = self.first.iter().fold(0.0f64, |m, v| m.max(*v));
        let mut z = -REACH + least;
        let mut last = self.at(z);
        while z < REACH + most {
            let end = z + STEP;
            let next = self.at(end);
            if (last.0 > 0.0) != (next.0 > 0.0) {
                found.push(Self::between(z, end, |z| self.at(z)));
            } else if last.0 * last.1 < 0.0 && next.0 * next.1 > 0.0 {
                // It turns back in between, perhaps after crossing.
                let (mut low, mut high) = (z, end);
                for _ in 0..40 {
                    let middle = 0.5 * (low + high);
                    if self.at(middle).1 * last.1 > 0.0 {
                        low = middle;
                    } else {
                        high = middle;
                    }
                }
                let turn = 0.5 * (low + high);
                if (self.at(turn).0 > 0.0) != (last.0 > 0.0) {
                    found.push(Self::between(z, turn, |z| self.at(z)));
                    found.push(Self::between(turn, end, |z| self.at(z)));
                }
            }
            (z, last) = (end, next);
        }
    }
}

/// An option on a weighted sum of prices, by integration over the factors that move them.
pub(crate) fn basket(joint: &Joint, kind: OptionKind, weights: &[f64], strike: f64) -> Worth {
    let (all, sign) = (joint.len(), kind.sign());
    // Prices that do not count or do not move need no factors.
    let used: Vec<usize> = (0..all).filter(|&i| weights[i] != 0.0).collect();
    let n = used.len();
    let amounts: Vec<f64> = (used.iter())
        .map(|&i| weights[i] * joint.forwards[i])
        .collect();
    let covariance: Vec<f64> = (0..n * n)
        .map(|k| {
            let (i, j) = (used[k / n], used[k % n]);
            joint.deviations[i] * joint.deviations[j] * joint.correlations[i * all + j]
        })
        .collect();
    let Some(factors) = Factors::best(&amounts, &covariance, strike) else {
        return joint.certain(sign, weights, strike);
    };
    let first = &factors.first;
    let rises = amounts.iter().zip(first).all(|(a, v)| a * v >= 0.0);

    let (mut cash, mut slopes, mut second) = (0.0, vec![0.0; n], vec![0.0; n * n]);
    let (mut roots, mut guess, mut moved) = (Vec::new(), 0.0, vec![0.0; n]);
    factors.visit(&amounts, &mut |amounts, weight| {
        let line = Line {
            amounts: amounts.into(),
            first,
            strike,
        };
        roots.clear();
        // Whether the sum is above the strike to the left of the first root.
        let mut above = false;
        if rises {
            let root = line.only_root(guess);
            if root.is_finite() {
                guess = root;
                roots.push(root);
            } else {
                above = root < 0.0;
            }
        } else {
            line.roots(&mut roots);
            let place = roots.first().map_or(0.0, |z| z - 1e-3);
            above = line.at(place).0 > 0.0;
        }
        // Chance of exercise if the factor has this mean.
        let chance = |mean: f64| {
            let mut total = 0.0;
            let mut inside = above == (sign > 0.0);
            let mut start = f64::NEG_INFINITY;
            for &end in roots.iter().chain(&[f64::INFINITY]) {
                if inside {
                    // The smaller tails are the accurate ones.
                    total += if start > mean {
                        normal_cdf(mean - start) - normal_cdf(mean - end)
                    } else {
                        normal_cdf(end - mean) - normal_cdf(start - mean)
                    };
                }
                inside = !inside;
                start = end;
            }
            total
        };
        cash += weight * chance(0.0);
        for i in 0..n {
            slopes[i] += weight * sign * amounts[i] * chance(first[i]);
        }
        // Second derivatives of the payoff are a spike where the sum is the strike.
        for &z in &roots {
            let mut slope = 0.0;
            for i in 0..n {
                moved[i] = amounts[i] * exp(first[i] * (z - 0.5 * first[i]));
                slope += moved[i] * first[i];
            }
            let spike = weight * normal_density(z) / slope.abs();
            if spike.is_finite() && spike > 0.0 {
                for i in 0..n {
                    for j in 0..=i {
                        second[i * n + j] += spike * moved[i] * moved[j];
                    }
                }
            }
        }
    });
    let value = slopes.iter().sum::<f64>() - sign * strike * cash;
    let (mut forwards, mut seconds) = (vec![0.0; all], vec![0.0; all * all]);
    for (i, &to) in used.iter().enumerate() {
        forwards[to] = slopes[i];
        for (j, &other) in used[..=i].iter().enumerate() {
            seconds[to * all + other] = second[i * n + j];
            seconds[other * all + to] = second[i * n + j];
        }
    }
    joint.complete(value.max(0.0), forwards, seconds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxi_ito_math::gauss_legendre;
    use proptest::prelude::*;

    /// Expected payoff of a function of two or three prices whose bends are smooth in the
    /// first: Black's formula for it, integrated over the others.
    fn by_integral(joint: &Joint, kind: OptionKind, weights: &[f64], strike: f64) -> f64 {
        let (n, f, s) = (joint.len(), &joint.forwards, &joint.deviations);
        let r = |i: usize, j: usize| joint.correlations[i * n + j];
        // The first price given the others: loadings on two independent factors.
        let r12 = if n > 2 { r(1, 2) } else { 0.0 };
        let r02 = if n > 2 { r(0, 2) } else { 0.0 };
        let root = (1.0 - r12 * r12).sqrt();
        let (b1, b2) = (r(0, 1), (r02 - r(0, 1) * r12) / root);
        let left = (1.0 - b1 * b1 - b2 * b2).max(0.0).sqrt() * s[0];
        let (sign, rule) = (kind.sign(), gauss_legendre(16));
        // Many short pieces, as the payoff bends sharply if the prices move together.
        let pieces = if n > 2 { 40 } else { 1500 };
        let half = 9.0 / f64::from(pieces);
        let points: Vec<(f64, f64)> = (0..pieces)
            .flat_map(|k| {
                let middle = -9.0 + half * f64::from(2 * k + 1);
                rule.iter()
                    .map(move |&(x, w)| (middle + half * x, w * half))
                    .collect::<Vec<_>>()
            })
            .map(|(z, w)| (z, w * normal_density(z)))
            .collect();
        let second = if n > 2 {
            points.clone()
        } else {
            vec![(0.0, 1.0)]
        };
        let mut total = 0.0;
        for &(z1, w1) in &points {
            for &(z2, w2) in &second {
                let one = f[1] * (s[1] * z1 - 0.5 * s[1] * s[1]).exp();
                let mut rest = strike - weights[1] * one;
                if n > 2 {
                    let z = r12 * z1 + root * z2;
                    rest -= weights[2] * f[2] * (s[2] * z - 0.5 * s[2] * s[2]).exp();
                }
                let load = s[0] * (b1 * z1 + b2 * z2);
                let shift = load - 0.5 * s[0] * s[0] * (b1 * b1 + b2 * b2);
                // The first weight is 1.
                let own = f[0] * shift.exp();
                let value = if rest <= 0.0 {
                    if sign > 0.0 { own - rest } else { 0.0 }
                } else {
                    black(kind, own, rest, left, 1.0)
                };
                total += w1 * w2 * value;
            }
        }
        total
    }

    fn joint(f: &[f64], s: &[f64], r: &[f64]) -> Joint {
        let n = f.len();
        let mut correlations = vec![1.0; n * n];
        let mut next = r.iter();
        for i in 0..n {
            for j in i + 1..n {
                let value = *next.next().unwrap();
                correlations[i * n + j] = value;
                correlations[j * n + i] = value;
            }
        }
        Joint {
            forwards: f.to_vec(),
            deviations: s.to_vec(),
            correlations,
        }
    }

    type Method = Box<dyn Fn(&Joint, OptionKind) -> Worth>;

    /// Every method, on two prices.
    fn methods(k: f64) -> [Method; 6] {
        [
            Box::new(move |j, kind| best_or_worst(j, kind, true, k)),
            Box::new(move |j, kind| best_or_worst(j, kind, false, k)),
            Box::new(move |j, kind| basket(j, kind, &[0.6, 0.4], k)),
            Box::new(move |j, kind| basket(j, kind, &[1.0, -1.0], k - 90.0)),
            Box::new(move |j, kind| Spread::Kirk.worth(j, kind, k - 90.0)),
            Box::new(move |j, kind| Spread::BjerksundStensland.worth(j, kind, k - 90.0)),
        ]
    }

    #[test]
    fn baskets_match_an_independent_integral() {
        for w in [[1.0, 1.0], [1.0, -1.0], [1.0, -2.0]] {
            for r in [-0.9, -0.3, 0.5, 0.95] {
                for s in [[0.1, 0.1], [0.1, 0.4], [0.5, 0.5], [1.0, 0.3]] {
                    for f in [[100.0, 100.0], [60.0, 110.0]] {
                        let j = joint(&f, &s, &[r]);
                        for shift in [-20.0, 0.0, 15.0] {
                            let k = f[0] * w[0] + f[1] * w[1] + shift;
                            for kind in [OptionKind::Call, OptionKind::Put] {
                                let expected = by_integral(&j, kind, &w, k);
                                let found = basket(&j, kind, &w, k).value;
                                assert!(
                                    (found - expected).abs() < 5e-4,
                                    "{w:?} {r} {s:?} {f:?} {k}: {found} {expected}"
                                );
                            }
                        }
                    }
                }
            }
        }
        let j = joint(&[100.0, 80.0, 40.0], &[0.3, 0.2, 0.5], &[0.4, -0.2, 0.3]);
        for (w, k) in [([1.0, 1.0, 1.0], 230.0), ([1.0, -1.0, 0.5], 35.0)] {
            let expected = by_integral(&j, OptionKind::Call, &w, k);
            let found = basket(&j, OptionKind::Call, &w, k).value;
            assert!((found - expected).abs() < 1e-5, "{found} {expected}");
        }
    }

    #[test]
    fn best_and_worst_add_up() {
        for r in [-1.0, -0.4, 0.0, 0.7, 1.0] {
            for s in [[0.2, 0.2], [0.0, 0.3], [0.1, 0.5]] {
                let j = joint(&[100.0, 95.0], &s, &[r]);
                for kind in [OptionKind::Call, OptionKind::Put] {
                    for k in [0.0, 80.0, 100.0] {
                        let sum = best_or_worst(&j, kind, true, k).value
                            + best_or_worst(&j, kind, false, k).value;
                        let one = |i: usize| match k {
                            0.0 if kind == OptionKind::Call => j.forwards[i],
                            0.0 => 0.0,
                            _ => black(kind, j.forwards[i], k, s[i], 1.0),
                        };
                        let expected = one(0) + one(1);
                        assert!(
                            (sum - expected).abs() < 1e-9,
                            "{r} {s:?} {k}: {sum} {expected}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn prices_that_are_certain_pay_the_difference() {
        let j = joint(&[100.0, 90.0], &[0.0, 0.0], &[0.3]);
        for (k, method) in methods(95.0).iter().enumerate() {
            let expected = [5.0, 0.0, 1.0, 5.0, 5.0, 5.0][k];
            let found = method(&j, OptionKind::Call);
            assert!((found.value - expected).abs() < 1e-12, "{k} {found:?}");
            assert!(found.seconds.iter().all(|x| x.abs() < 1e-12));
        }
    }

    /// A put or call on 0.6 and 0.4 of two prices against an integral over the second price,
    /// with its derivatives. `basket` changes its number of points where inputs move, which
    /// makes tiny steps in its values, so that differences over short moves say little.
    fn check_basket(f: [f64; 2], s: [f64; 2], r: f64, k: f64, kind: OptionKind) {
        let w = [0.6, 0.4];
        // Value of the call, two first and three second derivatives.
        let mut call = [0.0; 6];
        let own = s[0] * (1.0 - r * r).sqrt();
        let step = 2e-3;
        for i in -5000..=5000 {
            let z = f64::from(i) * step;
            let share = step * normal_density(z);
            let a = w[0] * f[0] * (r * s[0] * z - 0.5 * r * r * s[0] * s[0]).exp();
            let b = w[1] * f[1] * (s[1] * z - 0.5 * s[1] * s[1]).exp();
            let left = k - b;
            if left <= 0.0 {
                call[0] += share * (a - left);
                call[1] += share * a;
                call[2] += share * b;
                continue;
            }
            let d = (a / left).ln() / own + 0.5 * own;
            let spike = share * a * normal_density(d) / own;
            call[0] += share * (a * normal_cdf(d) - left * normal_cdf(d - own));
            call[1] += share * a * normal_cdf(d);
            call[2] += share * b * normal_cdf(d - own);
            call[3] += spike;
            call[4] += spike * b / left;
            call[5] += spike * (b / left).powi(2);
        }
        let [mut value, mut f0, mut f1, g00, g01, g11] = call;
        if kind == OptionKind::Put {
            (f0, f1) = (f0 - w[0] * f[0], f1 - w[1] * f[1]);
            value -= w[0] * f[0] + w[1] * f[1] - k;
        }
        let found = basket(&joint(&f, &s, &[r]), kind, &w, k);
        for (name, found, expected, most) in [
            ("value", found.value, value, 2e-4),
            ("f0", found.forwards[0], f0, 4e-4),
            ("f1", found.forwards[1], f1, 4e-4),
            ("g00", found.seconds[0], g00, 1e-2),
            ("g01", found.seconds[1], g01, 1e-2),
            ("g11", found.seconds[3], g11, 1e-2),
            ("v0", found.deviations[0], s[0] * g00 + r * s[1] * g01, 1e-2),
            ("v1", found.deviations[1], s[1] * g11 + r * s[0] * g01, 1e-2),
            ("rho", found.correlations[1], s[0] * s[1] * g01, 1e-2),
        ] {
            assert!(
                (found - expected).abs() < most,
                "{name}: {found} {expected} for {f:?} {s:?} {r} {k} {kind:?}"
            );
        }
    }

    #[test]
    fn derivatives_are_right_where_the_number_of_points_changes() {
        check_basket(
            [90.39266012468944, 86.50467624620983],
            [0.1721815284185194, 0.19823074675176983],
            0.2370135075960589,
            94.67230219112703,
            OptionKind::Put,
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(60))]
        #[test]
        fn derivatives_match_differences(
            f in [70.0f64..130.0, 70.0f64..130.0],
            s in [0.1f64..0.6, 0.1f64..0.6],
            r in -0.9f64..0.9,
            k in 70.0f64..120.0,
            is_call in any::<bool>(),
        ) {
            let kind = if is_call { OptionKind::Call } else { OptionKind::Put };
            check_basket(f, s, r, k, kind);
            for (m, method) in methods(k).iter().enumerate().filter(|x| x.0 != 2) {
                let at = |a: f64, b: f64, c: f64, d: f64, e: f64| {
                    method(
                        &joint(&[f[0] * a.exp(), f[1] * b.exp()], &[s[0] + c, s[1] + d], &[r + e]),
                        kind,
                    )
                };
                let middle = at(0.0, 0.0, 0.0, 0.0, 0.0);
                // The approximation can be below zero for options worth next to nothing, and its
                // value then stops at zero, where it has no derivatives.
                if m == 5 && middle.value < 1e-4 {
                    continue;
                }
                // Differences over four points, by one input.
                let slope = |input: usize, of: &dyn Fn(&Worth) -> f64| {
                    let h = 5e-4;
                    let one = |x: f64| {
                        let mut by = [0.0; 5];
                        by[input] = x;
                        of(&at(by[0], by[1], by[2], by[3], by[4]))
                    };
                    (8.0 * (one(h) - one(-h)) - (one(2.0 * h) - one(-2.0 * h))) / (12.0 * h)
                };
                let (f0, f1) = (middle.forwards[0], middle.forwards[1]);
                for (name, found, expected) in [
                    ("f0", f0, slope(0, &|w| w.value)),
                    ("f1", f1, slope(1, &|w| w.value)),
                    ("g00", middle.seconds[0], slope(0, &|w| w.forwards[0]) - f0),
                    ("g01", middle.seconds[1], slope(0, &|w| w.forwards[1])),
                    ("g11", middle.seconds[3], slope(1, &|w| w.forwards[1]) - f1),
                    ("v0", middle.deviations[0], slope(2, &|w| w.value)),
                    ("v1", middle.deviations[1], slope(3, &|w| w.value)),
                    ("rho", middle.correlations[1], slope(4, &|w| w.value)),
                ] {
                    let most = if m == 3 { 3e-3 } else { 1e-4 } + 1e-6 * expected.abs();
                    prop_assert!((found - expected).abs() < most, "{m} {name} {found} {expected}");
                }
            }
        }
    }
}
