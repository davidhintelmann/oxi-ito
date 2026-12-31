// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. Steps with local volatility are the second-order weak scheme of
// P. E. Kloeden and E. Platen, "Numerical Solution of Stochastic Differential Equations"
// (1992), section 15.1.

//! The moves of one underlying from step to step of a simulation.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use oxi_ito_math::{exp, exp_all, ln};

use crate::Result;
use crate::finite_difference::{Job, Known, Source};
use crate::grid::{Event, Spread};
use crate::heston;
use crate::swing::{Leap, Leverage};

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
    /// Random itself.
    Random(Leap),
    /// Random, and multiplied by the square of a leverage.
    Scaled(Leap, Leverage),
}

/// Where some paths are.
#[derive(Debug, Clone, Default)]
pub(crate) struct States {
    /// The varying part of the price, or its logarithm over the forward.
    prices: Vec<f64>,
    /// The variance of each path, or nothing if it is not random.
    pub(crate) variances: Vec<f64>,
}

impl States {
    /// Keeps only some paths.
    pub(crate) fn retain(&mut self, keep: &[bool]) {
        for own in [&mut self.prices, &mut self.variances] {
            let mut keep = keep.iter();
            own.retain(|_| keep.next().is_some_and(|&x| x));
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.prices.len()
    }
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
    /// The varying part today, and the known part.
    pub(crate) spot: f64,
    pub(crate) start: f64,
    pub(crate) stages: Vec<Stage>,
    /// Time at the end of each stage, for the [`Bridge`](crate::bridge::Bridge).
    pub(crate) times: Vec<f64>,
    /// Forward of the varying part at the end of each stage.
    pub(crate) forwards: Vec<f64>,
    /// The variance today, if it is random.
    variance: Option<f64>,
}

/// Days on which stages have to end, and whether they need steps in between.
#[derive(Debug, Clone)]
pub(crate) struct Timetable {
    /// All dividends, dates to look at and expiry.
    days: BTreeSet<i32>,
    /// About how many stages there are in a year, if any price has local volatility or a
    /// random variance.
    per_year: Option<usize>,
    is_local: bool,
}

impl Timetable {
    /// For prices that move together, and so have the same stages.
    pub(crate) fn new(jobs: &[Job], watched: &[i32], per_year: usize) -> Result<Self> {
        let mut days: BTreeSet<i32> = watched.iter().copied().filter(|&d| d > 0).collect();
        for job in jobs {
            days.extend(job.events()?.into_keys());
        }
        let is_local = jobs.iter().any(|j| j.uses_local() && !j.is_random());
        Ok(Self {
            days,
            per_year: (is_local || jobs.iter().any(Job::is_random)).then_some(per_year),
            is_local,
        })
    }
}

impl Job<'_> {
    /// Stages up to expiry in a market given by `source`.
    pub(crate) fn route(&self, source: &Source<f64>, table: &Timetable) -> Result<Route> {
        let whole = f64::from(self.days);
        let known = self.known(source)?;
        let mut route = Route {
            spot: known.rest,
            start: self.split(&known, 1.0, 0.0, true).1,
            stages: Vec::new(),
            times: Vec::new(),
            forwards: Vec::new(),
            variance: None,
        };
        if self.is_random() {
            route.variance = Some(self.swing(source)?.now);
        }
        if self.days <= 0 {
            return Ok(route);
        }
        let mut events = self.events()?;
        for &day in &table.days {
            events.entry(day).or_default();
        }
        let moments = match table.per_year {
            Some(_) if table.is_local => self.moments(&events, 4, 1.0),
            Some(per_year) => evenly(&events, per_year),
            None => events.iter().map(|(&d, &e)| (f64::from(d), e)).collect(),
        };
        // Local volatility changes fastest at the start, so stages are shorter there.
        let count = table.per_year.map_or(f64::INFINITY, |per_year| {
            (per_year as f64 * whole / 365.0).ceil().max(8.0)
        });
        let goal = |day: f64| (day / whole).sqrt() * count;
        let mut ends = Vec::new();
        let mut begun = 0.0;
        for (i, &(day, _)) in moments.iter().enumerate() {
            let is_event = day == day.floor() && events.contains_key(&(day as i32));
            let next = moments.get(i + 1).map_or(f64::INFINITY, |m| goal(m.0));
            if !table.is_local || is_event || next - goal(begun) > 1.0 {
                ends.push(i);
                begun = day;
            }
        }
        if self.is_random() {
            self.random_stages(source, &moments, &ends, &known, &mut route)?;
            if self.is_blended() {
                self.scale_stages(source, &events, &known, &mut route)?;
            }
        } else if self.uses_local() {
            self.local_stages(source, &moments, &ends, &events, &known, &mut route)?;
        } else {
            self.plain_stages(source, &moments, &ends, &known, &mut route)?;
        }
        let mut forward = known.rest;
        for stage in &route.stages {
            forward *= stage.growth;
            route.forwards.push(forward);
        }
        route.times = route.stages.iter().map(|s| s.day / whole).collect();
        Ok(route)
    }

    fn plain_stages(
        &self,
        source: &Source<f64>,
        moments: &[(f64, Event)],
        ends: &[usize],
        known: &Known<f64>,
        route: &mut Route,
    ) -> Result<()> {
        let whole = f64::from(self.days);
        let strike = self.strike.unwrap_or(self.underlying.spot());
        let seen = RefCell::new(BTreeMap::new());
        let on =
            |day: f64| Ok::<f64, crate::Error>(self.variances(source, day, &[strike], &seen)?[0]);
        let total = on(whole)?;
        let along = if total > 0.0 {
            self.pull_size() / total.sqrt()
        } else {
            0.0
        };
        let (mut variance, mut growth) = (0.0, 1.0);
        for &i in ends {
            let (day, event) = moments[i];
            // At a single strike of a smile, variance grows evenly.
            let next = if self.surface.has_smile() {
                total * (day / whole)
            } else {
                on(day)?
            };
            let next_growth = self.growth(source, day)?;
            let step = (next - variance).max(0.0);
            route.stages.push(Stage {
                day,
                growth: next_growth / growth * exp(-along * step),
                spread: Variance::Same(step),
                drop: if self.known.is_empty() {
                    event.drop
                } else {
                    0.0
                },
                floor: self.split(known, next_growth, day, true).1,
            });
            (variance, growth) = (next, next_growth);
        }
        Ok(())
    }

    fn random_stages(
        &self,
        source: &Source<f64>,
        moments: &[(f64, Event)],
        ends: &[usize],
        known: &Known<f64>,
        route: &mut Route,
    ) -> Result<()> {
        let swing = self.swing(source)?;
        let quotes = [swing.now, swing.speed, swing.level, swing.size, 0.0];
        let (mut years, mut growth, mut variance) = (0.0, 1.0, 0.0);
        for &i in ends {
            let day = moments[i].0;
            let next_growth = self.growth(source, day)?;
            let next_years = self.years(day)?;
            let next = heston::expected_variance(&quotes, next_years);
            let leap = Leap::new(&swing, next_years - years, next - variance);
            route.stages.push(Stage {
                day,
                growth: next_growth / growth,
                spread: Variance::Random(leap),
                drop: 0.0,
                floor: self.split(known, next_growth, day, true).1,
            });
            (years, growth, variance) = (next_years, next_growth, next);
        }
        Ok(())
    }

    /// Adds the leverage that makes a random variance agree with the surface.
    fn scale_stages(
        &self,
        source: &Source<f64>,
        events: &BTreeMap<i32, Event>,
        known: &Known<f64>,
        route: &mut Route,
    ) -> Result<()> {
        let mesh = self.mesh(events)?.0.refined();
        let (moments, stretches) = self.leverage(source, events, &mesh)?;
        // Steps of the grid: their start, their end, and the leverage by place.
        let mut slices = Vec::with_capacity(moments.len());
        let mut start = 0.0;
        for (&(day, _), stretch) in moments.iter().zip(&stretches) {
            let growth = self.growth(source, day)?;
            let (forward, floor) = self.split(known, growth, day, false);
            // Nodes at the edges do not move.
            let inner = 1..mesh.len() - 1;
            let points = inner.filter_map(|k| {
                let (rest, scaled) = (mesh.prices[k] - floor, stretch.rests[k]);
                (rest > 0.0 && scaled > 0.0).then(|| (ln(rest / forward), (scaled / rest).powi(2)))
            });
            slices.push((start, day, points.collect::<Vec<_>>()));
            start = day;
        }
        let mut start = 0.0;
        for stage in &mut route.stages {
            let end = stage.day;
            let mut parts = Vec::new();
            for (from, to, points) in &slices {
                let share = (to.min(end) - from.max(start)) / (end - start);
                if share > 1e-9 {
                    parts.push(points.iter().map(|&(x, y)| (x, y * share)).collect());
                }
            }
            let Variance::Random(leap) = &mut stage.spread else {
                continue;
            };
            let squares = table(&parts, 0.0, leap.expected);
            let levers: Vec<f64> = squares.values.iter().map(|x| x.sqrt()).collect();
            let leverage = Leverage::new(squares.start, squares.density.recip(), &levers);
            leap.expected *= leverage.at(0.0).powi(2);
            stage.spread = Variance::Scaled(leap.clone(), leverage);
            start = end;
        }
        Ok(())
    }

    fn local_stages(
        &self,
        source: &Source<f64>,
        moments: &[(f64, Event)],
        ends: &[usize],
        events: &BTreeMap<i32, Event>,
        known: &Known<f64>,
        route: &mut Route,
    ) -> Result<()> {
        let whole = f64::from(self.days);
        let mesh = self.mesh(events)?.0.refined();
        let steps = self.steps(source, &mesh, moments, &RefCell::new(BTreeMap::new()), None)?;
        let mut start = 0;
        let mut growth = 1.0;
        for &i in ends {
            let day = moments[i].0;
            let begun = if start == 0 {
                0.0
            } else {
                moments[start - 1].0
            };
            let next_growth = self.growth(source, day)?;
            let end = self.split(known, next_growth, day, true);
            let mut slices = Vec::with_capacity(i + 1 - start);
            for (step, &(at, _)) in steps[start..=i].iter().zip(&moments[start..=i]) {
                let Spread::Nodes(halves) = &step.spread else {
                    continue;
                };
                let (forward, floor) = self.split(known, self.growth(source, at)?, at, false);
                // Nodes at the edges have no volatility.
                let inner = 1..mesh.len() - 1;
                let rests = inner.map(|k| (mesh.prices[k] - floor, halves[k]));
                let good = rests.filter(|&(rest, half)| rest > 0.0 && half > 0.0);
                let points =
                    good.map(|(rest, half)| (ln(rest / forward), 2.0 * half / (rest * rest)));
                slices.push(points.collect::<Vec<_>>());
            }
            let length = ((day - begun) / whole).sqrt();
            route.stages.push(Stage {
                day,
                growth: next_growth / growth,
                spread: Variance::Local(table(&slices, self.pull_size() * length, 1.0)),
                drop: 0.0,
                floor: end.1,
            });
            growth = next_growth;
            start = i + 1;
        }
        Ok(())
    }
}

/// Moments between events that are at most a share of a year apart.
fn evenly(events: &BTreeMap<i32, Event>, per_year: usize) -> Vec<(f64, Event)> {
    let last = events.keys().next_back().copied().unwrap_or(0);
    // At least eight up to expiry.
    let longest = (365.0 / per_year as f64).min(f64::from(last) / 8.0);
    let mut moments = Vec::new();
    let mut start = 0.0;
    for (&day, &event) in events {
        let end = f64::from(day);
        let count = ((end - start) / longest).ceil().max(1.0) as usize;
        for i in 1..count {
            let share = i as f64 / count as f64;
            moments.push((start + (end - start) * share, Event::default()));
        }
        moments.push((end, event));
        start = end;
    }
    moments
}

/// Adds up variances given at uneven places, on places that are even. `usual` is what they are
/// multiplied by in a step.
///
/// Where straight lines between quotes bend, prices stay longer: the variance is close to zero at
/// one place, and its reciprocal, which gives the time spent there, is very large. So reciprocals
/// are averaged, over about the length of a move in one step and over twice that. Together these
/// spread such places without flattening a variance that merely curves.
fn table(slices: &[Vec<(f64, f64)>], pull: f64, usual: f64) -> Table {
    const COUNT: usize = 400;
    let ends = slices
        .iter()
        .filter_map(|s| Some((s.first()?.0, s.last()?.0)));
    let (start, end) = ends.fold((f64::INFINITY, f64::NEG_INFINITY), |all, own| {
        (all.0.min(own.0), all.1.max(own.1))
    });
    let times: Vec<Vec<(f64, f64)>> = slices.iter().map(|slice| times(slice)).collect();
    // The usual length of a move from the middle.
    let mut reach = 0.02;
    for _ in 0..6 {
        let all = times.iter().map(|t| Window::new(t, reach).at(0.0));
        reach = (all.sum::<f64>() * usual).sqrt();
    }
    let step = (end - start) / COUNT as f64;
    let mut values = vec![0.0; COUNT + 1];
    for t in &times {
        let mut window = Window::new(t, reach);
        for (i, value) in values.iter_mut().enumerate() {
            *value += window.at(start + step * i as f64);
        }
    }
    Table {
        start,
        density: step.recip(),
        values,
        pull,
    }
}

/// Sums of reciprocals of the variance up to the middle between each two places.
fn times(slice: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut last = (slice.first().map_or(0.0, |point| point.0), 0.0);
    let mut all = vec![last];
    for (k, &(x, variance)) in slice.iter().enumerate() {
        let end = slice.get(k + 1).map_or(x, |next| 0.5 * (x + next.0));
        last = (end, last.1 + (end - last.0) / variance);
        all.push(last);
    }
    all
}

/// The variance around one place after another, in rising order.
struct Window<'a> {
    reach: f64,
    /// At the ends of the narrow and the wide part.
    ends: [Line<'a>; 4],
}

impl<'a> Window<'a> {
    fn new(times: &'a [(f64, f64)], reach: f64) -> Self {
        let line = || Line {
            points: times,
            next: 1,
        };
        Self {
            reach,
            ends: [line(), line(), line(), line()],
        }
    }

    fn at(&mut self, x: f64) -> f64 {
        let reach = self.reach;
        let [a, b, c, d] = &mut self.ends;
        let near = (b.at(x + reach) - a.at(x - reach)) / (2.0 * reach);
        let far = (d.at(x + 2.0 * reach) - c.at(x - 2.0 * reach)) / (4.0 * reach);
        ((4.0 * near - far) / 3.0).max(0.5 * near).recip()
    }
}

/// A straight line between points, and beyond them, for one place after another.
struct Line<'a> {
    points: &'a [(f64, f64)],
    next: usize,
}

impl Line<'_> {
    fn at(&mut self, x: f64) -> f64 {
        while self.next + 1 < self.points.len() && self.points[self.next].0 < x {
            self.next += 1;
        }
        let ((x0, y0), (x1, y1)) = (self.points[self.next - 1], self.points[self.next]);
        y0 + (y1 - y0) * (x - x0) / (x1 - x0)
    }
}

impl Route {
    /// Variance of each stage, if the varying part is lognormal.
    pub(crate) fn variances(&self) -> Option<Vec<f64>> {
        let one = |stage: &Stage| match stage.spread {
            Variance::Same(variance) if stage.drop == 0.0 => Some(variance),
            _ => None,
        };
        self.stages.iter().map(one).collect()
    }

    /// The known part of the price at the end of a stage.
    pub(crate) fn floor(&self, stage: usize) -> f64 {
        self.stages[stage].floor
    }

    /// About the standard deviation of the logarithm of the varying part at expiry.
    pub(crate) fn deviation(&self) -> f64 {
        let one = |stage: &Stage| match &stage.spread {
            Variance::Same(variance) => *variance,
            Variance::Local(table) => table.at(0.0),
            Variance::Random(leap) | Variance::Scaled(leap, _) => leap.expected,
        };
        self.stages.iter().map(one).sum::<f64>().sqrt()
    }

    /// How far a price at the end of a stage is above its forward, as a share.
    pub(crate) fn excess(&self, stage: usize, price: f64, lift: f64) -> f64 {
        (price - self.stages[stage].floor) / (self.forwards[stage] * lift) - 1.0
    }

    /// Whether the average of the price is its forward, on every day from every state before.
    pub(crate) fn is_fair(&self) -> bool {
        self.stages.iter().all(|stage| match &stage.spread {
            Variance::Same(_) => stage.drop == 0.0,
            Variance::Local(_) | Variance::Scaled(..) => false,
            Variance::Random(leap) => leap.is_fair(),
        })
    }

    /// Whether the variance is random, which takes a draw of its own.
    pub(crate) fn is_random(&self) -> bool {
        self.variance.is_some()
    }

    /// Whether the state of a path is a logarithm.
    fn is_logarithm(&self) -> bool {
        let is_plain = |stage: &Stage| matches!(stage.spread, Variance::Same(_));
        self.stages.first().is_some_and(|stage| !is_plain(stage))
    }

    /// The states of `width` paths today.
    pub(crate) fn begin(&self, lift: f64, width: usize) -> States {
        let price = match (self.is_logarithm(), lift == 1.0) {
            (true, true) => 0.0,
            (true, false) => ln(lift),
            (false, _) => self.spot * lift,
        };
        self.states(price, self.variance, width)
    }

    fn states(&self, price: f64, variance: Option<f64>, width: usize) -> States {
        States {
            prices: vec![price; width],
            variances: variance.map_or_else(Vec::new, |v| vec![v; width]),
        }
    }

    /// The states of `width` paths that start from the price and the variance of one path at the
    /// end of a stage.
    pub(crate) fn resume(
        &self,
        stage: usize,
        price: f64,
        variance: Option<f64>,
        width: usize,
    ) -> States {
        let rest = price - self.stages[stage].floor;
        let state = if self.is_logarithm() {
            ln((rest / self.forwards[stage]).max(1e-300))
        } else {
            rest.max(0.0)
        };
        self.states(state, variance, width)
    }

    /// Follows paths through all stages, from a varying part that is larger today by the
    /// factor `lift`. `moves` holds a normal draw of each of `width` paths for one stage
    /// after another, and `own` those of a random variance. `see` is given prices and variances
    /// at the end of every stage, after any dividend.
    pub(crate) fn walk(
        &self,
        lift: f64,
        moves: &[f64],
        own: &[f64],
        width: usize,
        mut see: impl FnMut(usize, &[f64], &[f64]),
    ) {
        let mut states = self.begin(lift, width);
        let mut prices = vec![0.0; width];
        for i in 0..self.stages.len() {
            let part = i * width..(i + 1) * width;
            let own = own.get(part.clone()).unwrap_or(&[]);
            self.step(i, &moves[part], own, &mut states, &mut prices);
            see(i, &prices, &states.variances);
        }
    }

    /// Takes the states of paths through one stage with a normal draw for each, and gives the
    /// prices at its end.
    /// A random variance needs further draws of its `own`.
    pub(crate) fn step(
        &self,
        i: usize,
        z: &[f64],
        own: &[f64],
        states: &mut States,
        prices: &mut [f64],
    ) {
        let stage = &self.stages[i];
        let state = &mut states.prices[..];
        match &stage.spread {
            Variance::Same(variance) => {
                let root = variance.sqrt();
                let fixed = ln(stage.growth) - 0.5 * variance;
                for (p, z) in prices.iter_mut().zip(z) {
                    *p = fixed + root * z;
                }
                exp_all(prices);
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
                self.raise(i, state, prices);
            }
            Variance::Random(leap) => {
                let paths = state.iter_mut().zip(&mut states.variances);
                for ((x, v), (&z, &own)) in paths.zip(z.iter().zip(own)) {
                    (*x, *v) = leap.step(*x, *v, z, own);
                }
                self.raise(i, state, prices);
            }
            Variance::Scaled(leap, leverage) => {
                let paths = state.iter_mut().zip(&mut states.variances);
                for ((x, v), (&z, &own)) in paths.zip(z.iter().zip(own)) {
                    (*x, *v) = leap.step_with(leverage, *x, *v, z, own);
                }
                self.raise(i, state, prices);
            }
        }
    }

    /// Prices from their logarithms over the forward at the end of a stage.
    fn raise(&self, stage: usize, logarithms: &[f64], prices: &mut [f64]) {
        prices.copy_from_slice(logarithms);
        exp_all(prices);
        let (forward, floor) = (self.forwards[stage], self.stages[stage].floor);
        for p in prices.iter_mut() {
            *p = forward * *p + floor;
        }
    }
}
