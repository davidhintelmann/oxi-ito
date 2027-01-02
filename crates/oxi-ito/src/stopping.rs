// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. Integrating backwards from one date to the next follows A. Andricopoulos,
// M. Widdicks, P. Duck and D. Newton, "Universal option valuation using quadrature methods" (2003).

//! The best time to exercise, if all payments move with one normal variable.

use std::ops::Range;
use std::sync::OnceLock;

use oxi_ito_math::{Real, gauss_legendre};

use crate::exponentials::{Flow, Worth};
use crate::{Error, Result};

/// The right to receive some payments instead of whatever follows, on one date.
#[derive(Debug, Clone)]
pub(crate) struct Choice<T> {
    /// Years until the decision.
    pub(crate) time: f64,
    /// Whether whoever receives the payments decides. Otherwise it is who makes them.
    pub(crate) by_receiver: bool,
    /// Loadings are those of payments seen from the time of the decision, less that of the last
    /// decision.
    pub(crate) flows: Vec<Flow<T>>,
}

/// How the normal variable gets from one decision to the next: it is multiplied by `decay`, and
/// then moved by a normal number with variance `added`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Passage<T> {
    pub(crate) decay: T,
    pub(crate) added: T,
}

/// All choices for one value of the normal variable. There is more than one if nothing random
/// happens in between.
#[derive(Debug, Clone)]
struct Stage<T> {
    /// From the stage before.
    passage: Passage<T>,
    variance: T,
    choices: Vec<Choice<T>>,
}

/// Decisions in order of time.
#[derive(Debug, Clone)]
pub(crate) struct Decisions<T> {
    stages: Vec<Stage<T>>,
}

/// Less randomness than this share of all before it counts as none.
const NOTHING: f64 = 1e-9;

impl<T: Real> Decisions<T> {
    /// `passage` tells how the normal variable moves from one time to another.
    pub(crate) fn new(
        choices: Vec<Choice<T>>,
        passage: impl Fn(f64, f64) -> Passage<T>,
    ) -> Result<Self> {
        let mut stages: Vec<Stage<T>> = Vec::with_capacity(choices.len());
        let mut from = 0.0;
        for mut choice in choices {
            merge(&mut choice.flows);
            let passage = passage(from, choice.time);
            let before = stages.last().map_or(T::from(0.0), |s| s.variance);
            let kept = before * passage.decay * passage.decay;
            // The first date always gets a stage, also if nothing is random before it.
            if let Some(last) = stages.last_mut()
                && passage.added.value() <= NOTHING * kept.value()
            {
                for flow in &mut choice.flows {
                    flow.loading *= passage.decay;
                }
                last.choices.push(choice);
                continue;
            }
            from = choice.time;
            stages.push(Stage {
                passage,
                variance: kept + passage.added,
                choices: vec![choice],
            });
        }
        let decisions = Self { stages };
        // Payments move by more than a number can hold.
        if !(decisions.tilts().iter()).all(|tilt| *tilt < 30.0) {
            return Err(Error::OutOfRange(
                "the volatility and reversion of the model move rates beyond all bounds".to_owned(),
            ));
        }
        Ok(decisions)
    }

    /// The largest standard deviation of a payment's logarithm, on this date or later ones.
    fn tilts(&self) -> Vec<f64> {
        let mut largest = 0.0f64;
        let mut all: Vec<f64> = (self.stages.iter().rev())
            .map(|stage| {
                let root = stage.variance.value().sqrt();
                for flow in stage.choices.iter().flat_map(|c| &c.flows) {
                    largest = largest.max((flow.loading.value() * root).abs());
                    if flow.loading.value().is_nan() || root.is_nan() {
                        largest = f64::INFINITY;
                    }
                }
                largest
            })
            .collect();
        all.reverse();
        all
    }
}

/// Adds up payments that move in the same way.
fn merge<T: Real>(flows: &mut Vec<Flow<T>>) {
    flows.sort_by(|a, b| a.loading.value().total_cmp(&b.loading.value()));
    flows.dedup_by(|next, kept| {
        let same = (next.loading.value() - kept.loading.value()).abs() <= 1e-13;
        if same {
            kept.amount += next.amount;
            kept.moves[0] += next.moves[0];
            kept.moves[1] += next.moves[1];
        }
        same
    });
}

/// What a payment is worth for a value of the normal variable, over its amount.
fn growth<T: Real>(loading: T, variance: T, x: f64) -> T {
    (loading * -(loading * variance * 0.5 + x)).exp()
}

/// A value for one number `x`, and its derivatives by a parallel move of rates and by `x`.
#[derive(Debug, Clone, Copy, Default)]
struct Point {
    value: f64,
    delta: f64,
    gamma: f64,
    slope: f64,
}

impl Point {
    /// Value of payments, and the sum of their sizes.
    fn paid(choice: &Choice<f64>, variance: f64, x: f64) -> (Self, f64) {
        let mut point = Self::default();
        let mut size = 0.0;
        for flow in &choice.flows {
            let growth = growth(flow.loading, variance, x);
            let value = flow.amount * growth;
            size += value.abs();
            point.value += value;
            point.delta += flow.moves[0] * growth;
            point.gamma += flow.moves[1] * growth;
            point.slope -= flow.loading * value;
        }
        (point, size)
    }
}

/// A point of integration.
#[derive(Debug, Clone, Copy)]
struct Node {
    x: f64,
    weight: f64,
    /// What is best here: nothing if zero, or else the choice with this number, counted from one.
    best: usize,
    point: Point,
}

/// Where it starts to be best to decide differently.
#[derive(Debug, Clone, Copy)]
struct Edge {
    x: f64,
    /// What a move of the edge adds to gamma.
    gamma: f64,
}

/// What is best on one date.
#[derive(Debug, Clone, Default)]
struct Rule {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

/// The density of arriving at a number.
struct Arrival<T> {
    decay: T,
    /// `-1 / (2 v)` for a variance of `v`.
    speed: T,
    height: T,
    /// Distance beyond which nothing arrives.
    reach: f64,
}

impl<T: Real> Arrival<T> {
    fn new(passage: Passage<T>) -> Self {
        let root = passage.added.sqrt();
        Self {
            decay: passage.decay,
            speed: T::from(-0.5) / passage.added,
            height: T::from(0.398_942_280_401_432_7) / root,
            reach: REACH * root.value(),
        }
    }

    fn density(&self, from: T, to: f64) -> T {
        let distance = -from + to;
        (distance * distance * self.speed).exp() * self.height
    }

    /// Which nodes can be reached from a number, which is given after its decay.
    fn near(&self, nodes: &[Node], from: f64) -> Range<usize> {
        let low = nodes.partition_point(|n| n.x < from - self.reach);
        low..nodes.partition_point(|n| n.x <= from + self.reach).max(low)
    }
}

/// Points of a panel on -1 to 1, with their weights.
fn rule() -> &'static [(f64, f64)] {
    static RULE: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
    RULE.get_or_init(|| gauss_legendre(16))
}

/// Standard deviations beyond which nothing counts. Less than 1e-17 of all numbers lie there. With
/// 7.5, values are off by 1e-12.
const REACH: f64 = 8.6;

/// Width of a panel, for a function that varies over a distance of one. Slopes are off by 2e-14 at
/// most, and by 1e-12 with 6.5.
const PANEL: f64 = 5.5;

/// Finds what is best on one date, when what follows it is known.
struct Search<'a> {
    stage: &'a Stage<f64>,
    /// The next date.
    after: Option<(Arrival<f64>, &'a Rule)>,
}

impl Search<'_> {
    /// Value of waiting.
    fn wait(&self, x: f64) -> Point {
        let mut point = Point::default();
        let Some((arrival, after)) = &self.after else {
            return point;
        };
        let from = arrival.decay * x;
        for node in &after.nodes[arrival.near(&after.nodes, from)] {
            let weight = node.weight * arrival.density(from, node.x);
            point.value += weight * node.point.value;
            point.delta += weight * node.point.delta;
            point.gamma += weight * node.point.gamma;
            point.slope += weight * node.point.value * (from - node.x);
        }
        point.slope *= 2.0 * arrival.speed * arrival.decay;
        for edge in &after.edges {
            point.gamma += edge.gamma * arrival.density(from, edge.x);
        }
        point
    }

    fn of(&self, choice: usize, x: f64) -> Point {
        match choice {
            0 => self.wait(x),
            i => Point::paid(&self.stage.choices[i - 1], self.stage.variance, x).0,
        }
    }

    /// The best choice and its value.
    fn best(&self, x: f64) -> (usize, Point) {
        let mut found = (0, self.wait(x));
        // Of several choices at the same time, the last one is made last.
        for (i, choice) in self.stage.choices.iter().enumerate().rev() {
            let (paid, size) = Point::paid(choice, self.stage.variance, x);
            // Waiting is best if there is no difference, apart from rounding.
            let gain = match choice.by_receiver {
                true => paid.value - found.1.value,
                false => found.1.value - paid.value,
            };
            if gain > 1e-12 * size {
                found = (i + 1, paid);
            }
        }
        found
    }

    fn nodes(&self, low: f64, high: f64) -> impl Iterator<Item = Node> {
        let (middle, half) = (0.5 * (low + high), 0.5 * (high - low));
        rule().iter().map(move |&(at, weight)| {
            let x = middle + half * at;
            let (best, point) = self.best(x);
            Node {
                x,
                weight: weight * half,
                best,
                point,
            }
        })
    }

    /// Where one choice starts to be better than another, between two nodes.
    fn edge(&self, left: &Node, right: &Node) -> Edge {
        let difference = |x: f64| {
            let (a, b) = (self.of(left.best, x), self.of(right.best, x));
            (b.value - a.value, b.slope - a.slope, b.delta - a.delta)
        };
        let (mut low, mut high) = (left.x, right.x);
        let rising = difference(high).0 > difference(low).0;
        let mut x = 0.5 * (low + high);
        let mut at = difference(x);
        // Steps of Newton's method are that much smaller each time, so the last one is exact. Slopes
        // need this, though values barely depend on a small error of the edge.
        let enough = 1e-10 * (high - low);
        for _ in 0..60 {
            if (at.0 > 0.0) == rising {
                high = x;
            } else {
                low = x;
            }
            let next = x - at.0 / at.1;
            let done = (next - x).abs() <= enough;
            // Rounding can put the last step on or just beyond the end of the range. Otherwise stay
            // inside, also if the step is not a number.
            x = if done || (next > low && next < high) {
                next
            } else {
                0.5 * (low + high)
            };
            at = difference(x);
            if done {
                break;
            }
        }
        let gamma = at.2 * at.2 / at.1;
        Edge {
            x,
            gamma: if gamma.is_finite() { gamma } else { 0.0 },
        }
    }

    /// The rule on a range on both sides of zero, with panels of about the given width.
    fn rule(&self, range: f64, width: f64) -> Rule {
        let count = (2.0 * range / width).ceil().max(1.0) as usize;
        let step = 2.0 * range / count as f64;
        let end = |i: usize| step * i as f64 - range;
        let even: Vec<Node> = (0..count)
            .flat_map(|i| self.nodes(end(i), end(i + 1)))
            .collect();
        let pairs = even.windows(2).filter(|w| w[0].best != w[1].best);
        let edges: Vec<Edge> = pairs.map(|w| self.edge(&w[0], &w[1])).collect();
        if edges.is_empty() {
            return Rule { nodes: even, edges };
        }
        // Panels end where the best choice changes, because the value has a bend there.
        let mut nodes = Vec::with_capacity(even.len() + edges.len() * rule().len());
        for (i, panel) in even.chunks(rule().len()).enumerate() {
            let (low, high) = (end(i), end(i + 1));
            let cuts: Vec<f64> = (edges.iter().map(|e| e.x))
                .filter(|x| *x > low && *x < high)
                .collect();
            if cuts.is_empty() {
                nodes.extend(panel);
                continue;
            }
            let ends: Vec<f64> = [low].into_iter().chain(cuts).chain([high]).collect();
            for w in ends.windows(2) {
                nodes.extend(self.nodes(w[0], w[1]));
            }
        }
        Rule { nodes, edges }
    }
}

/// When to exercise, and what that is worth.
#[derive(Debug, Clone)]
pub(crate) struct Policy {
    rules: Vec<Rule>,
    pub(crate) worth: Worth,
}

impl Policy {
    /// Finds the best choice on every date, from the last one backwards.
    pub(crate) fn best(decisions: &Decisions<f64>) -> Result<Self> {
        Self::with_panels(decisions, PANEL)
    }

    fn with_panels(decisions: &Decisions<f64>, panel: f64) -> Result<Self> {
        let stages = &decisions.stages;
        let tilts = decisions.tilts();
        let mut rules: Vec<Rule> = vec![Rule::default(); stages.len()];
        for (i, stage) in stages.iter().enumerate().rev() {
            let (before, later) = rules.split_at_mut(i + 1);
            let next = later.first().zip(stages.get(i + 1));
            let search = Search {
                stage,
                after: next.map(|(rule, next)| (Arrival::new(next.passage), rule)),
            };
            let root = stage.variance.sqrt();
            before[i] = if root == 0.0 {
                let (best, point) = search.best(0.0);
                let node = Node {
                    x: 0.0,
                    weight: 1.0,
                    best,
                    point,
                };
                Rule {
                    nodes: vec![node],
                    edges: Vec::new(),
                }
            } else {
                // Everything that varies within a panel: how likely its points are, what follows,
                // and the payments.
                let mut narrow = 1.0 / stage.passage.added + (tilts[i] / root) * (tilts[i] / root);
                if let Some(next) = stages.get(i + 1) {
                    narrow += next.passage.decay * next.passage.decay / next.passage.added;
                }
                search.rule((REACH + tilts[i]) * root, panel / narrow.sqrt())
            };
        }
        let worth = match (stages.first(), rules.first()) {
            (Some(stage), Some(rule)) if stage.variance == 0.0 => {
                let point = rule.nodes[0].point;
                Worth {
                    npv: point.value,
                    delta: point.delta,
                    gamma: point.gamma,
                }
            }
            (Some(stage), Some(rule)) => {
                let start = Stage {
                    passage: stage.passage,
                    variance: 0.0,
                    choices: Vec::new(),
                };
                let search = Search {
                    stage: &start,
                    after: Some((Arrival::new(stage.passage), rule)),
                };
                let point = search.wait(0.0);
                Worth {
                    npv: point.value,
                    delta: point.delta,
                    gamma: point.gamma,
                }
            }
            _ => Worth::default(),
        };
        if !(worth.npv.is_finite() && worth.delta.is_finite() && worth.gamma.is_finite()) {
            return Err(Error::OutOfRange(
                "the model has no finite value for this option".to_owned(),
            ));
        }
        Ok(Self { rules, worth })
    }

    /// The value in any number type, if the decisions stay as they are. Their small changes do not
    /// change the value, because both choices are worth the same where one becomes the best.
    pub(crate) fn value<T: Real>(&self, decisions: &Decisions<T>) -> T {
        let mut later: Vec<T> = Vec::new();
        let mut after: Option<(Arrival<T>, &Rule)> = None;
        let wait = |after: &Option<(Arrival<T>, &Rule)>, later: &[T], x: f64| {
            let mut total = T::from(0.0);
            if let Some((arrival, rule)) = after {
                let from = arrival.decay * x;
                let near = arrival.near(&rule.nodes, from.value());
                for (node, value) in rule.nodes[near.clone()].iter().zip(&later[near]) {
                    total += *value * arrival.density(from, node.x) * node.weight;
                }
            }
            total
        };
        for (stage, rule) in decisions.stages.iter().zip(&self.rules).rev() {
            let values = rule.nodes.iter().map(|node| match node.best {
                0 => wait(&after, &later, node.x),
                i => {
                    let mut total = T::from(0.0);
                    for flow in &stage.choices[i - 1].flows {
                        total += flow.amount * growth(flow.loading, stage.variance, node.x);
                    }
                    total
                }
            });
            later = values.collect();
            if stage.variance.value() == 0.0 {
                return later[0];
            }
            after = Some((Arrival::new(stage.passage), rule));
        }
        wait(&after, &later, 0.0)
    }

    /// What one more unit of every payment is worth, for each payment of each choice.
    pub(crate) fn shares(&self, decisions: &Decisions<f64>) -> Vec<Vec<f64>> {
        let mut all = Vec::new();
        // How likely the nodes of a date are, if nothing has been exercised before.
        let mut waiting: Vec<(f64, f64)> = vec![(0.0, 1.0)];
        for (stage, rule) in decisions.stages.iter().zip(&self.rules) {
            let mut arrived = vec![0.0; rule.nodes.len()];
            if stage.variance == 0.0 {
                arrived[0] = 1.0;
            } else {
                let arrival = Arrival::new(stage.passage);
                for (x, mass) in waiting {
                    let from = arrival.decay * x;
                    let near = arrival.near(&rule.nodes, from);
                    for (node, to) in rule.nodes[near.clone()].iter().zip(&mut arrived[near]) {
                        *to += mass * node.weight * arrival.density(from, node.x);
                    }
                }
            }
            let sizes = stage.choices.iter().map(|c| vec![0.0; c.flows.len()]);
            let mut shares: Vec<Vec<f64>> = sizes.collect();
            for (node, mass) in rule.nodes.iter().zip(&arrived) {
                if node.best > 0 {
                    let flows = &stage.choices[node.best - 1].flows;
                    for (share, flow) in shares[node.best - 1].iter_mut().zip(flows) {
                        *share += mass * growth(flow.loading, stage.variance, node.x);
                    }
                }
            }
            all.extend(shares);
            let nodes = rule.nodes.iter().zip(&arrived);
            waiting = nodes
                .filter(|(node, _)| node.best == 0)
                .map(|(node, mass)| (node.x, *mass))
                .collect();
        }
        all
    }
}

impl<T: Real> Decisions<T> {
    /// Value of all payments, each times its share.
    pub(crate) fn weighted(&self, shares: &[Vec<f64>]) -> T {
        let mut total = T::from(0.0);
        let choices = self.stages.iter().flat_map(|s| &s.choices);
        for (choice, shares) in choices.zip(shares) {
            for (flow, share) in choice.flows.iter().zip(shares) {
                total += flow.amount * *share;
            }
        }
        total
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::exponentials::Claim;
    use oxi_ito_math::{exp, exp_m1};

    /// Options to receive `rate` less a falling curve every year until the last of `years`, for a
    /// reversion and a volatility.
    fn swaptions(
        times: &[f64],
        years: u32,
        rate: f64,
        (reversion, volatility): (f64, f64),
    ) -> Decisions<f64> {
        let reach = |t: f64| -exp_m1(-reversion * t) / reversion;
        let last = times[times.len() - 1];
        let one = |&time: &f64| {
            let flow = |amount: f64, pay: f64| {
                let amount = amount * exp(-0.03 * pay);
                Flow::new(amount, reach(pay - time) - reach(last - time), pay)
            };
            let first = time.ceil() as u32;
            let mut flows = vec![flow(-1.0, f64::from(first)), flow(1.0, f64::from(years))];
            flows.extend((first + 1..=years).map(|y| flow(rate, f64::from(y))));
            Choice {
                time,
                by_receiver: true,
                flows,
            }
        };
        let passage = |from: f64, to: f64| Passage {
            decay: exp(reversion * (from - to)),
            added: volatility * volatility * -exp_m1(2.0 * reversion * (from - to))
                / (2.0 * reversion),
        };
        Decisions::new(times.iter().map(one).collect(), passage).unwrap()
    }

    fn cases() -> Vec<Decisions<f64>> {
        let yearly: Vec<f64> = (1..10).map(f64::from).collect();
        let weekly: Vec<f64> = (1..104).map(|w| f64::from(w) / 52.0).collect();
        // Close together, and far apart.
        let uneven = [0.001, 0.002, 4.0, 4.0027, 15.0, 29.0];
        vec![
            swaptions(&yearly, 10, 0.03, (0.03, 0.01)),
            swaptions(&yearly, 10, 0.036, (-0.05, 0.012)),
            swaptions(&yearly, 10, 0.025, (1.5, 0.02)),
            swaptions(&yearly, 30, 0.031, (0.001, 0.02)),
            swaptions(&weekly, 7, 0.03, (0.05, 0.009)),
            swaptions(&uneven, 40, 0.032, (0.02, 0.011)),
        ]
    }

    #[test]
    fn narrower_panels_change_nothing() {
        for (i, decisions) in cases().iter().enumerate() {
            let found = Policy::best(decisions).unwrap().worth;
            let finer = Policy::with_panels(decisions, 0.5 * PANEL).unwrap().worth;
            for (a, b, tolerance) in [
                (found.npv, finer.npv, 1e-13),
                (found.delta, finer.delta, 1e-11),
                (found.gamma, finer.gamma, 1e-7),
            ] {
                assert!((a - b).abs() < tolerance, "{i}: {a} and {b}");
            }
        }
    }

    #[test]
    fn one_date_has_a_closed_form() {
        let models = [
            (1.0, (0.03, 0.01)),
            (8.0, (-0.02, 0.02)),
            (0.01, (0.5, 0.01)),
        ];
        // Many rates, because an error in the search for the edge shows for only some of them.
        let rates = (0..12).map(|i| 0.01 + 0.004 * f64::from(i));
        for (rate, (time, model)) in rates.flat_map(|r| models.map(|m| (r, m))) {
            let decisions = swaptions(&[time], 10, rate, model);
            let claim = Claim {
                flows: decisions.stages[0].choices[0].flows.clone(),
                variance: decisions.stages[0].variance,
                count: 1.0,
            };
            let (found, expected) = (Policy::best(&decisions).unwrap(), claim.worth().unwrap());
            let worth = found.worth;
            assert!(
                (worth.npv - expected.npv).abs() < 1e-14,
                "{worth:?} {expected:?}"
            );
            assert!((worth.delta - expected.delta).abs() < 1e-12);
            assert!((worth.gamma - expected.gamma).abs() < 1e-10);
        }
    }

    #[test]
    fn values_agree_with_shares() {
        for decisions in cases() {
            let policy = Policy::best(&decisions).unwrap();
            let npv = policy.worth.npv;
            let shares = policy.shares(&decisions);
            assert!((policy.value(&decisions) - npv).abs() < 1e-14);
            assert!((decisions.weighted(&shares) - npv).abs() < 1e-14);
        }
    }
}
