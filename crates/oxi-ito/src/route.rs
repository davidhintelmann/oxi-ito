// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. Steps with local volatility are the second-order weak scheme of
// P. E. Kloeden and E. Platen, "Numerical Solution of Stochastic Differential Equations"
// (1992), section 15.1.

//! The moves of one underlying from step to step of a simulation.

use std::cell::RefCell;
use std::collections::BTreeMap;

use oxi_ito_math::{exp, exp_all, ln};

use crate::Result;
use crate::finite_difference::Job;
use crate::grid::Spread;

/// How the price gets from one moment to the next.
///
/// The price is the sum of a part that varies and the known value of dividends to come.
#[derive(Debug, Clone)]
pub(crate) struct Stage {
    /// Days since the start, at the end of the stage.
    pub(crate) day: f64,
    /// Growth of the part that varies.
    growth: f64,
    spread: Variance,
    /// A cash dividend at the end, if it was not known.
    drop: f64,
    /// The known part after that.
    floor: f64,
}

/// Variance over a stage.
#[derive(Debug, Clone)]
enum Variance {
    Same(f64),
    /// By the logarithm of the varying part over its forward.
    Local(Table),
}

/// A function given at evenly spaced places, and constant beyond them.
#[derive(Debug, Clone)]
struct Table {
    start: f64,
    /// Places per unit.
    density: f64,
    values: Vec<f64>,
    /// How much the logarithm falls for each unit of deviation.
    pull: f64,
}

impl Table {
    #[inline]
    fn at(&self, x: f64) -> f64 {
        let last = (self.values.len() - 1) as f64;
        let place = ((x - self.start) * self.density).clamp(0.0, last - 1e-9 * last);
        let i = place as usize;
        let (low, high) = (self.values[i], self.values[i + 1]);
        low + (high - low) * (place - i as f64)
    }
}

/// All stages up to expiry.
#[derive(Debug, Clone)]
pub(crate) struct Route {
    spot: f64,
    pub(crate) stages: Vec<Stage>,
    /// Time at the end of each stage, for the [`Bridge`](crate::bridge::Bridge).
    pub(crate) times: Vec<f64>,
    /// Discount factor to expiry, from the day on which the spot price is paid.
    pub(crate) discount: f64,
    /// Forward of the varying part at the end of each stage.
    forwards: Vec<f64>,
}

impl Job<'_> {
    /// Stages with ends at all days in `watched`, at dividends and at expiry. Local
    /// volatility gets about `per_year` stages for each year.
    pub(crate) fn route(&self, watched: &[i32], per_year: usize) -> Result<Route> {
        let source = self.plain();
        let whole = f64::from(self.days);
        let mut events = self.events()?;
        for &day in watched.iter().filter(|&&d| d > 0 && d < self.days) {
            events.entry(day).or_default();
        }
        let known = self.known(&source)?;
        let discount = self.discount(&source, 2, whole)?;
        let mut stages = Vec::new();
        let mut forwards = Vec::new();
        if !self.uses_local() {
            let strike = self.strike.unwrap_or(self.underlying.spot());
            let seen = RefCell::new(BTreeMap::new());
            let on = |day: f64| {
                Ok::<f64, crate::Error>(self.variances(&source, day, &[strike], &seen)?[0])
            };
            let total = on(whole)?;
            let along = if total > 0.0 {
                self.pull_size() / total.sqrt()
            } else {
                0.0
            };
            let (mut variance, mut growth) = (0.0, 1.0);
            for (&day, event) in &events {
                let day = f64::from(day);
                // At a single strike of a smile, variance grows evenly.
                let next = if self.surface.has_smile() {
                    total * (day / whole)
                } else {
                    on(day)?
                };
                let next_growth = self.growth(&source, day)?;
                let step = (next - variance).max(0.0);
                stages.push(Stage {
                    day,
                    growth: next_growth / growth * exp(-along * step),
                    spread: Variance::Same(step),
                    drop: if self.known.is_empty() {
                        event.drop
                    } else {
                        0.0
                    },
                    floor: self.split(&known, next_growth, day, true).1,
                });
                (variance, growth) = (next, next_growth);
            }
        } else {
            let mesh = self.mesh(&events)?.0.refined();
            let moments = self.moments(&events, 4);
            let steps = self.steps(&source, &mesh, &moments, &RefCell::new(BTreeMap::new()))?;
            // Local volatility changes fastest at the start, so stages are shorter there.
            let count = (per_year as f64 * whole / 365.0).ceil().max(8.0);
            let goal = |day: f64| (day / whole).sqrt() * count;
            let mut start = 0;
            let mut growth = 1.0;
            for (i, &(day, _)) in moments.iter().enumerate() {
                let begun = if start == 0 {
                    0.0
                } else {
                    moments[start - 1].0
                };
                let is_event = day == day.floor() && events.contains_key(&(day as i32));
                let next = moments.get(i + 1).map_or(f64::INFINITY, |m| goal(m.0));
                if !is_event && next - goal(begun) <= 1.0 {
                    continue;
                }
                let next_growth = self.growth(&source, day)?;
                let end = self.split(&known, next_growth, day, true);
                let mut slices = Vec::with_capacity(i + 1 - start);
                for (step, &(at, _)) in steps[start..=i].iter().zip(&moments[start..=i]) {
                    let Spread::Nodes(halves) = &step.spread else {
                        continue;
                    };
                    let (forward, floor) = self.split(&known, self.growth(&source, at)?, at, false);
                    // Nodes at the edges have no volatility.
                    let inner = 1..mesh.len() - 1;
                    let rests = inner.map(|k| (mesh.prices[k] - floor, halves[k]));
                    let good = rests.filter(|&(rest, half)| rest > 0.0 && half > 0.0);
                    let points =
                        good.map(|(rest, half)| (ln(rest / forward), 2.0 * half / (rest * rest)));
                    slices.push(points.collect::<Vec<_>>());
                }
                let length = ((day - begun) / whole).sqrt();
                stages.push(Stage {
                    day,
                    growth: next_growth / growth,
                    spread: Variance::Local(table(&slices, self.pull_size() * length)),
                    drop: 0.0,
                    floor: end.1,
                });
                growth = next_growth;
                start = i + 1;
            }
        }
        let mut forward = known.rest;
        for stage in &stages {
            forward *= stage.growth;
            forwards.push(forward);
        }
        let times = stages.iter().map(|s| s.day / whole).collect();
        Ok(Route {
            spot: known.rest,
            stages,
            times,
            discount,
            forwards,
        })
    }
}

/// Adds up variances given at uneven places, on places that are even.
fn table(slices: &[Vec<(f64, f64)>], pull: f64) -> Table {
    const COUNT: usize = 400;
    let ends = slices
        .iter()
        .filter_map(|s| Some((s.first()?.0, s.last()?.0)));
    let (start, end) = ends.fold((f64::INFINITY, f64::NEG_INFINITY), |all, own| {
        (all.0.min(own.0), all.1.max(own.1))
    });
    let step = (end - start) / COUNT as f64;
    let mut values = vec![0.0; COUNT + 1];
    for slice in slices {
        let mut k = 0;
        for (i, value) in values.iter_mut().enumerate() {
            let x = start + step * i as f64;
            while k + 2 < slice.len() && slice[k + 1].0 < x {
                k += 1;
            }
            let ((x0, y0), (x1, y1)) = (slice[k], slice[k + 1]);
            *value += y0 + (y1 - y0) * ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
        }
    }
    Table {
        start,
        density: step.recip(),
        values,
        pull,
    }
}

impl Route {
    /// Follows paths through all stages. `moves` holds a normal draw of each of `width`
    /// paths for one stage after another. `see` is given prices at the end of every stage,
    /// after any dividend.
    pub(crate) fn walk(
        &self,
        moves: &[f64],
        width: usize,
        mut see: impl FnMut(usize, &[f64]) -> Result<()>,
    ) -> Result<()> {
        // The varying part, or its logarithm over the forward.
        let mut state = vec![0.0; width];
        let is_local = matches!(
            self.stages.first(),
            Some(Stage {
                spread: Variance::Local(_),
                ..
            })
        );
        if !is_local {
            state.fill(self.spot);
        }
        let mut prices = vec![0.0; width];
        for (i, stage) in self.stages.iter().enumerate() {
            let z = &moves[i * width..(i + 1) * width];
            match &stage.spread {
                Variance::Same(variance) => {
                    let root = variance.sqrt();
                    let fixed = ln(stage.growth) - 0.5 * variance;
                    for (p, z) in prices.iter_mut().zip(z) {
                        *p = fixed + root * z;
                    }
                    exp_all(&mut prices);
                    for (p, x) in prices.iter_mut().zip(state.iter_mut()) {
                        *x = (*x * *p - stage.drop).max(0.0);
                        *p = *x + stage.floor;
                    }
                }
                Variance::Local(table) => {
                    let drift = |v: f64, root: f64| -0.5 * v - table.pull * root;
                    for (x, &z) in state.iter_mut().zip(z) {
                        let v = table.at(*x);
                        let b = v.sqrt();
                        let a = drift(v, b);
                        let moved = *x + a;
                        let next = table.at(moved + b * z);
                        let up = table.at(moved + b).sqrt();
                        let down = table.at(moved - b).sqrt();
                        *x += 0.5 * (drift(next, next.sqrt()) + a)
                            + 0.25 * (up + down + 2.0 * b) * z
                            + 0.25 * (up - down) * (z * z - 1.0);
                    }
                    prices.copy_from_slice(&state);
                    exp_all(&mut prices);
                    let forward = self.forwards[i];
                    for p in &mut prices {
                        *p = forward * *p + stage.floor;
                    }
                }
            }
            see(i, &prices)?;
        }
        Ok(())
    }
}
