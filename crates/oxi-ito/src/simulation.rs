// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. Randomised Sobol points follow A. B. Owen, "Monte Carlo
// variance of scrambled net quadrature" (1997), and variances are joined as by T. F. Chan,
// G. H. Golub and R. J. LeVeque, "Algorithms for computing the sample variance" (1983).

use oxi_ito_math::{Philox, Sobol, exp, normal_quantiles, symmetric_eigen, unit_interval};
use oxi_ito_time::Date;

use crate::batch::run;
use crate::bridge::Bridge;
use crate::claim::{Control, Payoff, Seen, Simulated};
use crate::contract::Contract;
use crate::finite_difference::{Gridded, Job, Part, Shift};
use crate::route::{Route, Stage, Timetable};
use crate::{
    AsianOption, BarrierOption, BasketOption, DigitalOption, Error, EuropeanOption,
    FiniteDifferenceEngine, LookbackOption, Market, PathOption, PayoffOption, PricingEngine,
    RainbowOption, Result, SpreadOption, TouchOption, UnderlyingRisk,
};

/// Independent rounds of Sobol points. Their spread gives the standard error.
const ROUNDS: usize = 16;

/// Paths computed together. Results depend on it, so it is the same everywhere.
const WIDTH: usize = 1024;

const FEWEST: usize = 1024;
const MOST: usize = 1 << 30;

/// Values options by simulating paths of the price.
///
/// # Model
///
/// The same as in the [`FiniteDifferenceEngine`]: Black-Scholes with the volatility of the
/// option's strike, or local volatility after
/// [`with_local_volatility`](Self::with_local_volatility) and for options without a strike of
/// their own. The price falls by cash dividends on their dates.
///
/// # Method
///
/// The value is the average of what the option pays over many paths, discounted. Paths come
/// from Sobol points, which fill the space of possible paths evenly and so need far fewer
/// paths than random numbers. 16 rounds of them are scrambled independently, and the
/// standard error follows from how much the rounds differ. Without volatility that depends on
/// the price, steps are exact and go from one date that matters to the next. With it, a step
/// is accurate to second order.
///
/// An arithmetic average is compared with the geometric average on the same path, whose value
/// is known, so that only their difference is left to chance (Kemna and Vorst 1990). That
/// needs volatility that does not depend on the price, and no cash dividends if the average is
/// the strike.
///
/// Several underlyings have correlated steps. With local volatility, each keeps its whole
/// smile, and the correlation is that of the steps.
///
/// Every path has its own random numbers, and sums are always added in the same order.
/// Results are thus the same to the last bit for any number of threads and on every platform.
///
/// # Greeks
///
/// After [`with_greeks`](Self::with_greeks), the same paths are followed again after small
/// moves of each spot price, volatility and dividend yield and of interest rates. For payoffs
/// without jumps, first derivatives use a move so small that it gives the derivative along
/// each path. For payoffs that jump, which are digital, barrier and touch options and every
/// [`PathOption`], they use 5% of the standard deviation at expiry. Second derivatives use 10%
/// of it, or 20% if the payoff jumps, which adds a bias of about one percent. Deltas and gammas
/// keep the volatility of the strike or, with local volatility, that at each price and time.
/// There is no theta and no derivative by correlation: value the option in another market with
/// the same seed for those.
///
/// # Assumptions
///
/// - Barriers and extremes are watched daily or on given dates. For continuous watching, use
///   closed forms or finite differences.
/// - The standard error covers chance only. Local volatility has a further error from the
///   length of the steps, which [`with_steps_per_year`](Self::with_steps_per_year) reduces.
///
/// # References
///
/// Glasserman (2003), "Monte Carlo Methods in Financial Engineering". Owen (1997), "Monte
/// Carlo variance of scrambled net quadrature". Kemna and Vorst (1990), "A pricing method for
/// options based on average asset values".
///
/// # QuantLib counterpart
///
/// `MCEuropeanEngine`, `MCDiscreteArithmeticAPEngine`, `MCDiscreteArithmeticASEngine`,
/// `MCBarrierEngine` and `MCEuropeanBasketEngine`, whose standard errors are only meant for
/// pseudo-random numbers.
///
/// # Example
///
/// ```
/// use oxi_ito::{Date, DayCount, DiscountCurve, EuropeanOption, Market, OptionKind::Call};
/// use oxi_ito::{MonteCarloEngine, PricingEngine, Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
/// let option = EuropeanOption::new("ACME", Call, 105.0, Date::new(2026, 12, 18)?)?;
///
/// let simulated = MonteCarloEngine::default().price(&option, &market)?;
/// let exact = option.price(&market)?.npv;
/// assert!((simulated.npv - exact).abs() < 4.0 * simulated.standard_error);
/// assert!(simulated.standard_error < 0.001);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonteCarloEngine {
    paths: usize,
    accuracy: Option<f64>,
    seed: u64,
    random: bool,
    local: bool,
    per_year: usize,
    greeks: bool,
}

impl Default for MonteCarloEngine {
    fn default() -> Self {
        Self {
            paths: 1 << 16,
            accuracy: None,
            seed: 42,
            random: false,
            local: false,
            per_year: 50,
            greeks: false,
        }
    }
}

impl MonteCarloEngine {
    /// Sets the number of paths, 65,536 by default. It is rounded up to a power of two with
    /// Sobol points, and to a multiple of 1,024 with random numbers.
    pub fn with_paths(mut self, paths: usize) -> Result<Self> {
        if !(1..=MOST).contains(&paths) {
            return Err(Error::invalid(format!(
                "a simulation needs 1 to {MOST} paths, got {paths}"
            )));
        }
        self.paths = paths;
        self.accuracy = None;
        Ok(self)
    }

    /// Doubles the number of paths until the standard error of the value, for the whole
    /// quantity, is no larger than this. It is an error if that takes more than `most`
    /// paths.
    pub fn with_accuracy(mut self, standard_error: f64, most: usize) -> Result<Self> {
        self = self.with_paths(most)?;
        self.accuracy = Some(crate::contract::check_level(
            "the standard error",
            standard_error,
        )?);
        Ok(self)
    }

    /// Chooses other random numbers. The same seed always gives the same result.
    pub fn with_seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }

    /// Uses random numbers instead of Sobol points. The error is then usually larger.
    pub fn with_random_numbers(mut self) -> Self {
        self.random = true;
        self
    }

    /// Uses the local volatility of the whole surface instead of one volatility for each
    /// option.
    pub fn with_local_volatility(mut self) -> Self {
        self.local = true;
        self
    }

    /// Sets how many steps local volatility takes for a year, 50 by default. There are at
    /// least 8. Other volatilities need no steps.
    pub fn with_steps_per_year(mut self, steps: usize) -> Result<Self> {
        if !(1..=10_000).contains(&steps) {
            return Err(Error::invalid(format!(
                "a simulation needs 1 to 10,000 steps per year, got {steps}"
            )));
        }
        self.per_year = steps;
        Ok(self)
    }

    /// Also finds Greeks, which takes several times as long.
    ///
    /// Theta is not among them. An accuracy that was asked for applies to the value only.
    pub fn with_greeks(mut self) -> Self {
        self.greeks = true;
        self
    }

    /// Whether it finds Greeks.
    pub fn has_greeks(&self) -> bool {
        self.greeks
    }

    /// Number of paths, or the most there can be if an accuracy was given.
    pub fn paths(&self) -> usize {
        self.paths
    }

    /// Standard error to reach, if one was given.
    pub fn accuracy(&self) -> Option<f64> {
        self.accuracy
    }

    /// The seed.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// Whether it uses random numbers instead of Sobol points.
    pub fn uses_random_numbers(&self) -> bool {
        self.random
    }

    /// Whether it uses local volatility.
    pub fn uses_local_volatility(&self) -> bool {
        self.local
    }

    /// Steps per year with local volatility.
    pub fn steps_per_year(&self) -> usize {
        self.per_year
    }
}

/// The value of an option from a simulation.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct SimulatedValue {
    /// Net present value.
    pub npv: f64,
    /// How far the value is off by chance: two times out of three by less than this. It is
    /// less than twice this 19 times out of 20 with random numbers, and about 9 times out of
    /// 10 with Sobol points, whose error is much smaller but is estimated from 16 rounds.
    pub standard_error: f64,
    /// Number of paths used.
    pub paths: usize,
    /// Greeks, after [`with_greeks`](MonteCarloEngine::with_greeks).
    pub greeks: Option<SimulatedGreeks>,
    /// The standard error of each Greek.
    pub greek_errors: Option<SimulatedGreeks>,
}

/// How a simulated value moves with market data.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct SimulatedGreeks {
    /// Change for one unit in all interest rates, continuously compounded.
    pub rho: f64,
    /// What each underlying does alone, in the order of the option.
    pub underlyings: Vec<UnderlyingRisk>,
}

/// Normal draws of a simulation.
struct Draws {
    random: Philox,
    /// One for each round, or none.
    points: Vec<Sobol>,
    dimensions: usize,
}

/// Tells paths apart from other uses of a seed.
const PATHS: u64 = 0x7061_7468_7300_0001;

impl Draws {
    fn new(engine: &MonteCarloEngine, dimensions: usize) -> Self {
        let rounds = if engine.random { 0 } else { ROUNDS };
        let points = (0..rounds).map(|r| Sobol::new(dimensions, engine.seed, r as u64));
        Self {
            random: Philox::new([engine.seed, PATHS]),
            points: points.collect(),
            dimensions,
        }
    }

    /// Draws of `width` paths for one dimension after another.
    fn fill(&self, round: usize, first: usize, width: usize, out: &mut [f64]) {
        let even = self.points.get(round);
        let spread = even.map_or(0, |_| self.dimensions.min(Sobol::MOST));
        if let Some(points) = even {
            for (dimension, own) in out.chunks_mut(width).enumerate().take(spread) {
                points.fill(dimension, first as u32, own);
            }
        }
        // Dimensions beyond those of Sobol points matter little.
        for (group, own) in out[spread * width..].chunks_mut(4 * width).enumerate() {
            for path in 0..width {
                let counter = [(first + path) as u64, group as u64, round as u64, 0];
                let four = self.random.draw(counter);
                for (k, bits) in four.into_iter().take(own.len() / width).enumerate() {
                    own[k * width + path] = unit_interval(bits);
                }
            }
        }
        normal_quantiles(out);
    }
}

/// Count, mean and squared distances from the mean.
#[derive(Debug, Clone, Copy, Default)]
struct Moments {
    count: f64,
    mean: f64,
    squares: f64,
}

impl Moments {
    fn of(values: &[f64]) -> Self {
        let count = values.len() as f64;
        let mean = values.iter().sum::<f64>() / count;
        let squares = values.iter().map(|x| (x - mean) * (x - mean)).sum();
        Self {
            count,
            mean,
            squares,
        }
    }

    fn join(self, other: Self) -> Self {
        if self.count == 0.0 {
            return other;
        }
        let count = self.count + other.count;
        let gap = other.mean - self.mean;
        Self {
            count,
            mean: self.mean + gap * (other.count / count),
            squares: self.squares + other.squares + gap * gap * (self.count * other.count / count),
        }
    }

    fn error(self) -> f64 {
        (self.squares / (self.count * (self.count - 1.0))).sqrt()
    }
}

/// A market in which all paths are followed once more with the same draws.
struct Scenario {
    /// For each underlying, which of its routes to follow and how much larger the varying
    /// part of its price is today.
    legs: Vec<(usize, f64)>,
    /// Discount factor over that in the market itself.
    discount: f64,
    later: Vec<f64>,
    control: Option<Control>,
}

/// A sum of what is paid in some scenarios.
type Measure = Vec<(usize, f64)>;

/// Everything about a simulation that does not depend on the paths.
struct Plan<'a> {
    jobs: Vec<Job<'a>>,
    payoff: Box<dyn Payoff + 'a>,
    /// Days on which prices are seen, of which the last is expiry.
    days: Vec<i32>,
    table: Timetable,
    /// The curve for discounting and the day of payment, if the first underlying does not
    /// decide them.
    payment: Option<(String, Date)>,
    routes: Vec<Vec<Route>>,
    /// The weight of each factor in the draws of each underlying, row by row.
    weights: Vec<f64>,
    bridge: Bridge,
    /// For each stage, the day on which prices are seen at its end.
    places: Vec<Option<usize>>,
    scenarios: Vec<Scenario>,
    measures: Vec<Measure>,
    /// Units times the discount factor.
    scale: f64,
}

/// A strike and hints on where prices matter, in place of an option.
struct Leg {
    strike: Option<f64>,
    parts: Vec<Part>,
}

impl Gridded for Leg {
    fn parts(&self) -> Vec<Part> {
        self.parts.clone()
    }

    fn single_strike(&self) -> Option<f64> {
        self.strike
    }
}

/// Moves of prices and rates that show how a value changes. The first is small enough to
/// give the derivative along each path, for payoffs that do not jump. The others are shares
/// of the standard deviation at expiry, for second derivatives and for payoffs that jump.
const SMALL: f64 = 1e-4;
const WIDE: f64 = 0.1;
const JUMP: f64 = 0.05;
/// For second derivatives of payoffs that jump: chance is much larger there than the bias of
/// about one percent.
const WIDE_JUMP: f64 = 0.2;

impl<'a> Plan<'a> {
    fn new(
        option: &'a impl Simulated,
        contracts: &'a [Contract],
        engine: &MonteCarloEngine,
        market: &'a Market,
    ) -> Result<Self> {
        let mut grid = FiniteDifferenceEngine::default();
        if engine.local {
            grid = grid.with_local_volatility();
        }
        let (mut days, payoff) = option.payoff(market)?;
        let mut jobs = Vec::with_capacity(contracts.len());
        for (i, contract) in contracts.iter().enumerate() {
            let leg = Leg {
                strike: if engine.local {
                    None
                } else {
                    option.strike(i, market)?
                },
                parts: option.parts(),
            };
            jobs.push(Job::new(&leg, contract, grid, market)?);
        }
        let end = jobs[0].days;
        if days.last() != Some(&end) {
            days.push(end);
        }
        let table = Timetable::new(&jobs, &days, engine.per_year)?;
        let n = jobs.len();
        // Main factors first, because they get the best Sobol points.
        let factors = symmetric_eigen(&option.correlations(market)?);
        let weights =
            (0..n * n).map(|k| factors[k % n].1[k / n] * factors[k % n].0.max(0.0).sqrt());
        let mut plan = Self {
            payoff,
            days,
            table,
            payment: option.payment(market)?,
            routes: Vec::new(),
            weights: weights.collect(),
            bridge: Bridge::new(&[]),
            places: Vec::new(),
            scenarios: Vec::new(),
            measures: vec![vec![(0, 1.0)]],
            scale: 0.0,
            jobs,
        };
        for job in &plan.jobs {
            plan.routes
                .push(vec![job.route(&job.plain(), &plan.table)?]);
        }
        let first = &plan.routes[0][0];
        plan.bridge = Bridge::new(&first.times);
        let place = |stage: &Stage| plan.days.iter().position(|&d| f64::from(d) == stage.day);
        plan.places = first.stages.iter().map(place).collect();
        let units = plan.jobs[0].contract.units();
        plan.scale = plan.discount(units, Shift::default())?;
        plan.add((0..n).map(|_| (0, 1.0)).collect(), Shift::default())?;
        if engine.greeks {
            plan.add_greeks()?;
        }
        Ok(plan)
    }

    /// Units times the discount factor up to the payment.
    fn discount(&self, units: f64, by: Shift) -> Result<f64> {
        let job = &self.jobs[0];
        if let Some((name, date)) = &self.payment {
            let curve = job.market.curve(name)?;
            let factor = units * curve.discount(*date)?;
            return Ok(if by.rates == 0.0 {
                factor
            } else {
                factor * exp(-by.rates * curve.time(*date))
            });
        }
        let source = job.moved(by);
        Ok(units * job.initial(&source)? * job.discount(&source, 2, f64::from(job.days))?)
    }

    fn add(&mut self, legs: Vec<(usize, f64)>, by: Shift) -> Result<usize> {
        let units = self.jobs[0].contract.units();
        let discount = if by.rates == 0.0 || units == 0.0 {
            1.0
        } else {
            self.discount(units, by)? / self.scale
        };
        let mut later = vec![1.0; self.days.len()];
        if self.payment.is_none() {
            let job = &self.jobs[0];
            let source = job.moved(by);
            let end = job.discount(&source, 2, f64::from(job.days))?;
            for (x, &day) in later.iter_mut().zip(&self.days) {
                *x = job.discount(&source, 2, f64::from(day))? / end;
            }
        }
        let control = if self.jobs.len() == 1 {
            let (route, lift) = legs[0];
            let stage = |day: usize| self.places.iter().position(|&p| p == Some(day));
            let stages: Vec<_> = (0..self.days.len()).map(stage).collect();
            self.payoff.control(&self.routes[0][route], lift, &stages)
        } else {
            None
        };
        self.scenarios.push(Scenario {
            legs,
            discount,
            later,
            control,
        });
        Ok(self.scenarios.len() - 1)
    }

    /// Adds a scenario in which all underlyings in `which` have moved, each on its own route.
    fn add_moved(&mut self, which: &[usize], by: Shift) -> Result<usize> {
        let mut legs = vec![(0, 1.0); self.jobs.len()];
        for &i in which {
            let route = self.jobs[i].route(&self.jobs[i].moved(by), &self.table)?;
            self.routes[i].push(route);
            legs[i].0 = self.routes[i].len() - 1;
        }
        self.add(legs, by)
    }

    /// Scenarios for all Greeks. For each underlying these are delta, gamma, vega and the
    /// derivative with respect to dividends, and rho comes last.
    fn add_greeks(&mut self) -> Result<()> {
        let jumps = self.payoff.jumps();
        let n = self.jobs.len();
        let mut largest: f64 = 0.0;
        for i in 0..n {
            let job = &self.jobs[i];
            let years = job
                .market
                .volatility_years(&job.contract.underlying, job.contract.expiry);
            let (rest, deviation) = (self.routes[i][0].spot, self.routes[i][0].deviation());
            largest = largest.max(deviation);
            let size = |share: f64| (share * deviation).clamp(SMALL, 0.3);
            let spot = |plan: &mut Self, by: f64| -> Result<(usize, usize)> {
                let legs = |lift: f64| {
                    let mut legs = vec![(0, 1.0); n];
                    legs[i].1 = lift;
                    legs
                };
                let up = plan.add(legs(1.0 + by), Shift::default())?;
                Ok((up, plan.add(legs(1.0 - by), Shift::default())?))
            };
            let narrow = if jumps { size(JUMP) } else { SMALL };
            let (up, down) = spot(self, narrow)?;
            let slope = 0.5 / (narrow * rest);
            self.measures.push(vec![(up, slope), (down, -slope)]);
            let wide = size(if jumps { WIDE_JUMP } else { WIDE });
            let (up, down) = spot(self, wide)?;
            let bend = 1.0 / (wide * rest * wide * rest);
            self.measures
                .push(vec![(up, bend), (0, -2.0 * bend), (down, bend)]);
            let vega = if jumps && years > 0.0 {
                (JUMP * deviation / years.sqrt()).max(SMALL)
            } else {
                SMALL
            };
            let volatility = |by: f64| Shift {
                volatility: by,
                ..Shift::default()
            };
            self.add_slope(&[i], vega, volatility)?;
            let dividends = |by: f64| Shift {
                dividends: by,
                ..Shift::default()
            };
            self.add_slope(&[i], self.rate_move(deviation), dividends)?;
        }
        let rates = |by: f64| Shift {
            rates: by,
            ..Shift::default()
        };
        let all: Vec<usize> = (0..n).collect();
        self.add_slope(&all, self.rate_move(largest), rates)
    }

    fn rate_move(&self, deviation: f64) -> f64 {
        let years = f64::from(self.jobs[0].days.max(1)) / 365.0;
        if self.payoff.jumps() {
            (JUMP * deviation / years).clamp(SMALL, 0.05)
        } else {
            SMALL
        }
    }

    fn add_slope(
        &mut self,
        which: &[usize],
        size: f64,
        shift: impl Fn(f64) -> Shift,
    ) -> Result<()> {
        let up = self.add_moved(which, shift(size))?;
        let down = self.add_moved(which, shift(-size))?;
        let slope = 0.5 / size;
        self.measures.push(vec![(up, slope), (down, -slope)]);
        Ok(())
    }

    /// Prices of one underlying on all days to look at.
    fn follow(
        &self,
        i: usize,
        (route, lift): (usize, f64),
        moves: &[f64],
        width: usize,
    ) -> Vec<f64> {
        let mut prices = vec![0.0; self.days.len() * width];
        if self.days[0] == 0 {
            let spot = self.jobs[i].underlying.spot();
            let more = self.routes[i][0].spot * (lift - 1.0);
            prices[..width].fill(spot + more);
        }
        self.routes[i][route].walk(lift, moves, width, |stage, now| {
            if let Some(day) = self.places[stage] {
                prices[day * width..(day + 1) * width].copy_from_slice(now);
            }
        });
        prices
    }

    /// The measures of `width` paths, one measure after another. `normals` holds the draws of
    /// all factors for one stage after another.
    fn pay(&self, normals: &[f64], width: usize) -> Result<Vec<f64>> {
        let (n, stages) = (self.jobs.len(), self.bridge.len());
        let size = stages * width;
        let mut factors = vec![0.0; n * size];
        if n == 1 {
            self.bridge.build(normals, &mut factors, width);
        } else {
            let mut own = vec![0.0; size];
            for factor in 0..n {
                for (stage, part) in own.chunks_mut(width).enumerate() {
                    let start = (stage * n + factor) * width;
                    part.copy_from_slice(&normals[start..start + width]);
                }
                let built = &mut factors[factor * size..(factor + 1) * size];
                self.bridge.build(&own, built, width);
            }
        }
        let mixed = if n == 1 {
            factors
        } else {
            let mut mixed = vec![0.0; n * size];
            for i in 0..n {
                for factor in 0..n {
                    let weight = self.weights[i * n + factor];
                    let own = &factors[factor * size..(factor + 1) * size];
                    for (x, z) in mixed[i * size..(i + 1) * size].iter_mut().zip(own) {
                        *x += weight * z;
                    }
                }
            }
            mixed
        };
        let moves = |i: usize| &mixed[i * size..(i + 1) * size];
        let base: Vec<Vec<f64>> = (0..n)
            .map(|i| self.follow(i, (0, 1.0), moves(i), width))
            .collect();
        let mut amounts = vec![0.0; self.measures.len() * width];
        let mut paid = vec![0.0; width];
        for (k, scenario) in self.scenarios.iter().enumerate() {
            let moved: Vec<Option<Vec<f64>>> = (scenario.legs.iter().enumerate())
                .map(|(i, &leg)| (leg != (0, 1.0)).then(|| self.follow(i, leg, moves(i), width)))
                .collect();
            let pairs = moved.iter().zip(&base);
            let seen = Seen {
                width,
                prices: pairs
                    .map(|(own, base)| &own.as_ref().unwrap_or(base)[..])
                    .collect(),
                later: &scenario.later,
            };
            paid.fill(0.0);
            self.payoff.pay(&seen, &mut paid)?;
            if let Some(control) = &scenario.control {
                control.apply(moves(0), &mut paid);
            }
            for (measure, total) in self.measures.iter().zip(amounts.chunks_mut(width)) {
                for &(_, weight) in measure.iter().filter(|m| m.0 == k) {
                    let weight = weight * scenario.discount;
                    total
                        .iter_mut()
                        .zip(&paid)
                        .for_each(|(x, y)| *x += weight * y);
                }
            }
        }
        Ok(amounts)
    }

    /// Puts averages of all measures and their errors together.
    fn value(&self, found: &[(f64, f64)], paths: usize) -> SimulatedValue {
        let greeks = |pick: fn(&(f64, f64)) -> f64, scale: f64| {
            let one = |(job, own): (&Job, &[(f64, f64)])| UnderlyingRisk {
                name: job.contract.underlying.clone(),
                delta: pick(&own[0]) * scale,
                gamma: pick(&own[1]) * scale,
                vega: pick(&own[2]) * scale,
                dividend_rho: pick(&own[3]) * scale,
            };
            (found.len() > 1).then(|| SimulatedGreeks {
                rho: pick(&found[found.len() - 1]) * scale,
                underlyings: self
                    .jobs
                    .iter()
                    .zip(found[1..].chunks(4))
                    .map(one)
                    .collect(),
            })
        };
        SimulatedValue {
            npv: found[0].0 * self.scale,
            standard_error: found[0].1 * self.scale.abs(),
            paths,
            greeks: greeks(|x| x.0, self.scale),
            greek_errors: greeks(|x| x.1, self.scale.abs()),
        }
    }
}

impl MonteCarloEngine {
    /// Averages what paths pay.
    fn average(&self, plan: &Plan) -> Result<SimulatedValue> {
        let dimensions = plan.bridge.len() * plan.jobs.len();
        let count = plan.measures.len();
        if dimensions == 0 {
            // Nothing is left to chance.
            let paid = plan.pay(&[], 1)?;
            let found: Vec<_> = paid.into_iter().map(|x| (x, 0.0)).collect();
            return Ok(plan.value(&found, 0));
        }
        let draws = Draws::new(self, dimensions);
        let rounds = draws.points.len().max(1);
        // Paths of each round.
        let most = if self.random {
            self.paths.next_multiple_of(WIDTH)
        } else {
            (self.paths.next_power_of_two() / ROUNDS).max(FEWEST / ROUNDS)
        };
        let mut goal = match self.accuracy {
            None => most,
            Some(_) => most.min(8 * FEWEST / rounds),
        };
        let mut done = 0;
        let mut totals = vec![vec![Moments::default(); count]; rounds];
        loop {
            // Blocks in a fixed order, whichever thread computes them.
            let blocks: Vec<(usize, usize, usize)> = (0..rounds)
                .flat_map(|round| {
                    let starts = (done..goal).step_by(WIDTH);
                    starts.map(move |start| (round, start, WIDTH.min(goal - start)))
                })
                .collect();
            let found = run(blocks.len(), |i| {
                let (round, start, width) = blocks[i];
                let mut normals = vec![0.0; dimensions * width];
                draws.fill(round, start, width, &mut normals);
                let paid = plan.pay(&normals, width)?;
                Ok(paid.chunks(width).map(Moments::of).collect::<Vec<_>>())
            })?;
            for (&(round, ..), own) in blocks.iter().zip(found) {
                for (total, own) in totals[round].iter_mut().zip(own) {
                    *total = total.join(own);
                }
            }
            done = goal;
            let whole = |k: usize| {
                let all = if self.random {
                    totals[0][k]
                } else {
                    let means: Vec<f64> = totals.iter().map(|t| t[k].mean).collect();
                    Moments::of(&means)
                };
                (all.mean, all.error())
            };
            let found: Vec<_> = (0..count).map(whole).collect();
            let value = plan.value(&found, done * rounds);
            match self.accuracy {
                Some(wanted) if value.standard_error > wanted => {
                    if done >= most {
                        return Err(Error::NoConvergence(format!(
                            "{} paths give a standard error of {}, which is above {wanted}",
                            value.paths, value.standard_error
                        )));
                    }
                    goal = (2 * done).min(most);
                }
                _ => return Ok(value),
            }
        }
    }

    fn simulate(&self, option: &impl Simulated, market: &Market) -> Result<SimulatedValue> {
        let contracts = option.contracts(market)?;
        for contract in &contracts {
            market.underlying(&contract.underlying)?;
        }
        if contracts[0].expiry < market.as_of() {
            return Ok(SimulatedValue::default());
        }
        self.average(&Plan::new(option, &contracts, self, market)?)
    }
}

macro_rules! simulated {
    ($($option:ident)*) => {$(
        impl PricingEngine<$option> for MonteCarloEngine {
            type Output = SimulatedValue;

            fn price(&self, option: &$option, market: &Market) -> Result<SimulatedValue> {
                self.simulate(option, market)
            }
        }
    )*};
}

simulated!(EuropeanOption DigitalOption PayoffOption AsianOption LookbackOption BarrierOption
    TouchOption RainbowOption SpreadOption BasketOption PathOption);
