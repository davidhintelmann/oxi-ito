// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. Randomised Sobol points follow A. B. Owen, "Monte Carlo
// variance of scrambled net quadrature" (1997), and variances are joined as by T. F. Chan,
// G. H. Golub and R. J. LeVeque, "Algorithms for computing the sample variance" (1983).

use std::collections::BTreeSet;

use oxi_ito_math::{Philox, Sobol, exp, hypot, normal_quantiles, symmetric_eigen, unit_interval};
use oxi_ito_time::Date;

use crate::batch::run;
use crate::bridge::Bridge;
use crate::claim::{Control, Payoff, Seen, Simulated};
use crate::contract::Contract;
use crate::exercise::{Fit, Rule, Scales, Shape, Sums, fit_controls, gather};
use crate::finite_difference::{Gridded, Job, Part, Rights, Shift};
use crate::route::{Route, Stage, States, Timetable};
use crate::{
    AmericanOption, AsianOption, BarrierOption, BasketOption, BermudanOption, DigitalOption, Error,
    EuropeanOption, FiniteDifferenceEngine, LookbackOption, Market, PathOption, PayoffOption,
    PricingEngine, RainbowOption, Result, SpreadOption, TouchOption, UnderlyingRisk,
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
/// Under a [Heston model](crate::Heston) without jumps, prices and variances take steps by
/// Andersen's quadratic-exponential scheme, corrected so that the price grows as it should. The
/// variance has a random number of its own for each step and underlying. A correlation of two
/// underlyings is that of their prices.
///
/// If a [random variance is scaled](crate::Volatility::with_random_variance) to a surface, the
/// leverage comes from chances on a grid, and each step follows it along the way, which is
/// accurate to second order in the leverage. European options are typically within 0.01 of
/// what the surface says for a price of 100 with 50 steps a year if
/// the model nearly fits the surface. If it does not, they can be 0.05 off after a year and 0.08
/// after two, and errors are much larger if the
/// model hardly fits the surface and its variance is mostly close to zero. To check, simulate a
/// European option and compare it with its price.
///
/// Prefer [`with_cubic_strikes`](crate::Volatility::with_cubic_strikes) for local volatility and
/// random variances on a surface by strike. Straight lines bend at each quote, where the local
/// volatility falls to nearly zero at one price. Steps spread that over their own length, which
/// leaves simulated options about 0.02 too high near quotes for a price of 100, and 0.05 with
/// quotes as far apart as 20. Finite differences do not have this error.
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
/// keep the volatility of the strike or, with local volatility or a leverage, that at each price and
/// time.
/// There is no theta and no derivative by correlation: value the option in another market with
/// the same seed for those.
///
/// # Early exercise
///
/// An option should be exercised when that pays more than keeping it is worth. Longstaff and
/// Schwartz (2001) learn what keeping it is worth from paths: on each day, from the last to
/// the first, what paths pay later is fitted by functions of the prices on that day. Here these
/// are polynomials of the logarithms of the prices, and powers of what exercise pays. The
/// rule that follows then decides on new paths, so that it gains nothing from knowing the
/// paths it is used on. The value is that of the rule, which is slightly below the
/// best possible one. [`with_exercise_paths`](Self::with_exercise_paths) sets how many paths
/// the rule is learnt from.
///
/// [`with_upper_bound`](Self::with_upper_bound) shows how much a better rule could add at
/// most, by the method of Andersen and Broadie (2004). The option is worth
/// something between the value and the upper bound, apart from their standard errors.
///
/// An option that can be exercised at any time has only some days to do so:
/// [`with_steps_per_year`](Self::with_steps_per_year) a year, at least 8 in all, and those
/// around cash dividends. With 50 a year, an option on a share at 100 is typically worth 0.01
/// to 0.05 less than with every day. The upper bound is for these days too.
///
/// Greeks keep the day of exercise of each path for first derivatives, because a small change
/// of the best rule does not change the value. Gammas let it move with the prices. Under a
/// Heston model, all of them do. Where the variance is often close to zero and moves much, the
/// rule found is further from the best one, and deltas can be 0.02 off. Finite differences do
/// not have this error.
///
/// # Assumptions
///
/// - Barriers and extremes are watched daily or on given dates. For continuous watching, use
///   closed forms or finite differences.
/// - The standard error covers chance only. Local volatility and Heston models have a further error from the
///   length of the steps, which [`with_steps_per_year`](Self::with_steps_per_year) reduces.
///
/// # References
///
/// Glasserman (2003), "Monte Carlo Methods in Financial Engineering". Owen (1997), "Monte
/// Carlo variance of scrambled net quadrature". Kemna and Vorst (1990), "A pricing method for
/// options based on average asset values". Longstaff and Schwartz (2001), "Valuing American
/// options by simulation: a simple least-squares approach". Andersen and Broadie (2004),
/// "Primal-dual simulation algorithm for pricing multidimensional American options". Andersen
/// (2008), "Simple and efficient simulation of the Heston stochastic volatility model".
///
/// # QuantLib counterpart
///
/// `MCEuropeanEngine`, `MCDiscreteArithmeticAPEngine`, `MCDiscreteArithmeticASEngine`,
/// `MCBarrierEngine`, `MCEuropeanBasketEngine`, `MCAmericanEngine` and
/// `MCAmericanBasketEngine`, whose standard errors are only meant for pseudo-random numbers.
/// `MCEuropeanHestonEngine`, `MCDiscreteArithmeticAPHestonEngine` and
/// `MCDiscreteGeometricAPHestonEngine`.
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
    exercise_paths: usize,
    upper_bound: bool,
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
            exercise_paths: 1 << 15,
            upper_bound: false,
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
    /// option. It changes nothing for a Heston model, which already describes all of them.
    pub fn with_local_volatility(mut self) -> Self {
        self.local = true;
        self
    }

    /// Sets how many steps local volatility and Heston models take for a year, 50 by default.
    /// There are at least 8. Other volatilities need no steps.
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

    /// Sets the number of paths that show when to exercise an option early, 32,768 by default.
    /// It is rounded up like the number of [`paths`](Self::with_paths).
    pub fn with_exercise_paths(mut self, paths: usize) -> Result<Self> {
        if !(1..=1 << 24).contains(&paths) {
            return Err(Error::invalid(format!(
                "early exercise needs 1 to {} paths, got {paths}",
                1 << 24
            )));
        }
        self.exercise_paths = paths;
        Ok(self)
    }

    /// Also finds an upper bound for options with early exercise. That takes much longer,
    /// because it simulates more paths from many points of others.
    pub fn with_upper_bound(mut self) -> Self {
        self.upper_bound = true;
        self
    }

    /// Number of paths that show when to exercise.
    pub fn exercise_paths(&self) -> usize {
        self.exercise_paths
    }

    /// Whether it finds an upper bound.
    pub fn has_upper_bound(&self) -> bool {
        self.upper_bound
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
    /// Net present value. With early exercise, it is what the option is worth if exercised by
    /// the rule that was found, which is slightly less than by the best one.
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
    /// With early exercise, and after
    /// [`with_upper_bound`](MonteCarloEngine::with_upper_bound): the option is worth no more
    /// than this, however well it is exercised. For options sold, it is worth no less.
    pub upper_bound: Option<f64>,
    /// The standard error of the upper bound.
    pub upper_bound_error: Option<f64>,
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

/// Tells the paths that show when to exercise apart from those that find the value.
const TRAINING: u64 = 0x7061_7468_7300_0002;
/// The same for the paths of the upper bound, and for those that start from them.
const OUTER: u64 = 0x7061_7468_7300_0003;
const INNER: u64 = 0x7061_7468_7300_0004;

/// Paths for the upper bound, and paths from each point on them.
const OUTER_PATHS: usize = 1024;
const INNER_PATHS: usize = 256;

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

    /// Draws of their own for another purpose, in a single round.
    fn apart(engine: &MonteCarloEngine, dimensions: usize, purpose: u64, even: bool) -> Self {
        let points = even.then(|| Sobol::new(dimensions, engine.seed, purpose));
        Self {
            random: Philox::new([engine.seed, purpose]),
            points: points.into_iter().collect(),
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
pub(crate) struct Moments {
    pub(crate) count: f64,
    pub(crate) mean: f64,
    pub(crate) squares: f64,
}

impl Moments {
    pub(crate) fn of(values: &[f64]) -> Self {
        if values.is_empty() {
            return Self::default();
        }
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
    /// Whether paths are exercised on the same days as in the market itself. A small move
    /// changes the best rule only slightly, and that does not change the value.
    follows: bool,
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
    /// The curve for discounting and the days of payment for all days on which prices are
    /// seen, if the first underlying does not decide them.
    payment: Option<(String, Vec<Date>)>,
    /// When to exercise early.
    rule: Option<Rule>,
    routes: Vec<Vec<Route>>,
    /// Which underlyings have a random variance. Each of them adds a factor of its own after
    /// those of the prices.
    random: Vec<usize>,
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
/// How far apart paths start that show when to exercise under a random variance.
const SPREAD: f64 = 0.2;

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
        let rights = option.rights();
        if rights != Rights::AtExpiry {
            days = exercise_days(&rights, &jobs, engine.per_year);
        }
        if days.last() != Some(&end) {
            days.push(end);
        }
        let mut payment: Option<(String, Vec<Date>)> = None;
        for &day in &days {
            if let Some((curve, date)) = option.payment(market, market.as_of().add_days(day)?)? {
                payment.get_or_insert((curve, Vec::new())).1.push(date);
            }
        }
        let table = Timetable::new(&jobs, &days, engine.per_year)?;
        let n = jobs.len();
        // Main factors first, because they get the best Sobol points.
        let factors = symmetric_eigen(&option.correlations(market)?);
        let weights =
            (0..n * n).map(|k| factors[k % n].1[k / n] * factors[k % n].0.max(0.0).sqrt());
        let is_random = |i: &usize| jobs[*i].is_random();
        let mut plan = Self {
            random: (0..n).filter(is_random).collect(),
            payoff,
            days,
            table,
            payment,
            rule: None,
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
        plan.add((0..n).map(|_| (0, 1.0)).collect(), Shift::default(), false)?;
        if rights != Rights::AtExpiry {
            plan.train(engine)?;
        }
        if engine.greeks {
            plan.add_greeks()?;
        }
        Ok(plan)
    }

    /// Units times the discount factor up to the payment.
    fn discount(&self, units: f64, by: Shift) -> Result<f64> {
        let job = &self.jobs[0];
        if let Some((name, dates)) = &self.payment {
            let (curve, date) = (job.market.curve(name)?, &dates[dates.len() - 1]);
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

    fn add(&mut self, legs: Vec<(usize, f64)>, by: Shift, follows: bool) -> Result<usize> {
        let units = self.jobs[0].contract.units();
        let discount = if by.rates == 0.0 || units == 0.0 {
            1.0
        } else {
            self.discount(units, by)? / self.scale
        };
        let mut later = vec![1.0; self.days.len()];
        if let Some((name, dates)) = &self.payment {
            let curve = self.jobs[0].market.curve(name)?;
            let end = dates[dates.len() - 1];
            for (x, &date) in later.iter_mut().zip(dates) {
                if date != end {
                    let time = curve.time(end) - curve.time(date);
                    *x = curve.discount(date)? / curve.discount(end)? * exp(by.rates * time);
                }
            }
        } else {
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
            follows,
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
        let follows = self.rule.is_some() && !self.is_rough();
        self.add(legs, by, follows)
    }

    /// Whether paths can pay very different amounts after a small move.
    ///
    /// With early exercise they do if each finds its day again. It need not if the rule is
    /// almost the best one, but with a random variance the rule is further from that.
    fn is_rough(&self) -> bool {
        self.payoff.jumps() || (self.rule.is_some() && !self.random.is_empty())
    }

    /// Scenarios for all Greeks. For each underlying these are delta, gamma, vega and the
    /// derivative with respect to dividends, and rho comes last.
    fn add_greeks(&mut self) -> Result<()> {
        let jumps = self.is_rough();
        // Second derivatives need the days of exercise to move with the prices.
        let moves_days = self.rule.is_some();
        let follows = moves_days && !jumps;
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
            let spot = |plan: &mut Self, by: f64, follows: bool| -> Result<(usize, usize)> {
                let legs = |lift: f64| {
                    let mut legs = vec![(0, 1.0); n];
                    legs[i].1 = lift;
                    legs
                };
                let up = plan.add(legs(1.0 + by), Shift::default(), follows)?;
                Ok((up, plan.add(legs(1.0 - by), Shift::default(), follows)?))
            };
            let narrow = if jumps { size(JUMP) } else { SMALL };
            let (up, down) = spot(self, narrow, follows)?;
            let slope = 0.5 / (narrow * rest);
            self.measures.push(vec![(up, slope), (down, -slope)]);
            let wide = size(if jumps || moves_days { WIDE_JUMP } else { WIDE });
            let (up, down) = spot(self, wide, false)?;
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
        if self.is_rough() {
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

    /// Number of factors in each stage.
    fn factors(&self) -> usize {
        self.jobs.len() + self.random.len()
    }

    /// Number of draws for each path.
    fn dimensions(&self) -> usize {
        self.bridge.len() * self.factors()
    }

    /// Prices of one underlying on all days to look at, and then its variances if they are
    /// random. `mixed` holds the draws of all underlyings.
    fn follow(
        &self,
        i: usize,
        (route, lift): (usize, f64),
        mixed: &[f64],
        width: usize,
    ) -> Vec<f64> {
        let size = self.bridge.len() * width;
        let days = self.days.len() * width;
        let extra = self.random.iter().position(|&own| own == i);
        let mut all = vec![0.0; if extra.is_some() { 2 * days } else { days }];
        let (prices, variances) = all.split_at_mut(days);
        let route = &self.routes[i][route];
        if self.days[0] == 0 {
            if extra.is_some() {
                variances[..width].copy_from_slice(&route.begin(lift, width).variances);
            }
            let spot = self.jobs[i].underlying.spot();
            let more = self.routes[i][0].spot * (lift - 1.0);
            prices[..width].fill(spot + more);
        }
        let draws = |k: usize| &mixed[k * size..(k + 1) * size];
        let own = extra.map_or(&[][..], |k| draws(self.jobs.len() + k));
        route.walk(lift, draws(i), own, width, |stage, now, spread| {
            if let Some(day) = self.places[stage] {
                let part = day * width..(day + 1) * width;
                prices[part.clone()].copy_from_slice(now);
                if extra.is_some() {
                    variances[part].copy_from_slice(spread);
                }
            }
        });
        all
    }

    /// The draws of each underlying for one stage after another, and then those of random
    /// variances. `normals` holds those of all
    /// factors for one stage after another.
    fn mix(&self, normals: &[f64], width: usize) -> Vec<f64> {
        let (n, stages) = (self.factors(), self.bridge.len());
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
        self.correlate(factors, size)
    }

    /// Turns `size` draws of each factor into those of each underlying, and leaves those of
    /// random variances.
    fn correlate(&self, factors: Vec<f64>, size: usize) -> Vec<f64> {
        let n = self.jobs.len();
        if n == 1 {
            return factors;
        }
        let mut mixed = factors.clone();
        mixed[..n * size].fill(0.0);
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
    }

    /// Prices and variances of all underlyings in the market itself, from varying parts that
    /// are larger today by the factors `lifts`.
    fn prices(&self, lifts: &[f64], mixed: &[f64], width: usize) -> Vec<Vec<f64>> {
        (lifts.iter().enumerate())
            .map(|(i, &lift)| self.follow(i, (0, lift), mixed, width))
            .collect()
    }

    /// Where paths of one of some blocks start that show when to exercise, as factors.
    ///
    /// A random variance moves with the price. Paths from a single price would then have about
    /// one variance for each price in the first days, and say nothing about others. After a
    /// move of the price, which Greeks need, others matter.
    fn starts(&self, block: usize, blocks: usize) -> Vec<f64> {
        let one = |i: usize| {
            if self.random.is_empty() {
                return 1.0;
            }
            // Another order for each underlying. An odd step meets all blocks, whose number is
            // a power of two or any other.
            let place = if blocks.is_power_of_two() {
                (block * (2 * i + 1)) % blocks
            } else {
                (block + i) % blocks
            };
            let mut draw = [(place as f64 + 0.5) / blocks as f64];
            normal_quantiles(&mut draw);
            exp(SPREAD * self.routes[i][0].deviation() * draw[0])
        };
        (0..self.jobs.len()).map(one).collect()
    }

    /// The prices of all underlyings, and then the variances that are random.
    fn states<'b>(&self, all: &[&'b [f64]], width: usize) -> Vec<&'b [f64]> {
        let days = self.days.len() * width;
        let prices = all.iter().map(|own| &own[..days]);
        let variances = self.random.iter().map(|&i| &all[i][days..]);
        prices.chain(variances).collect()
    }

    /// The measures of `width` paths, one measure after another. `normals` holds the draws of
    /// all factors for one stage after another.
    fn pay(&self, normals: &[f64], width: usize) -> Result<Vec<f64>> {
        let size = self.bridge.len() * width;
        let n = self.jobs.len();
        let mixed = self.mix(normals, width);
        let base = self.prices(&vec![1.0; n], &mixed, width);
        // Days on which paths are exercised in the market itself.
        let mut days = Vec::new();
        let mut amounts = vec![0.0; self.measures.len() * width];
        let mut paid = vec![0.0; width];
        for (k, scenario) in self.scenarios.iter().enumerate() {
            let moved: Vec<Option<Vec<f64>>> = (scenario.legs.iter().enumerate())
                .map(|(i, &leg)| (leg != (0, 1.0)).then(|| self.follow(i, leg, &mixed, width)))
                .collect();
            let pairs = moved.iter().zip(&base);
            let all: Vec<&[f64]> = pairs
                .map(|(own, base)| &own.as_ref().unwrap_or(base)[..])
                .collect();
            let states = self.states(&all, width);
            let seen = Seen {
                width,
                prices: states[..n].to_vec(),
                later: &scenario.later,
            };
            paid.fill(0.0);
            if let Some(rule) = &self.rule {
                let own;
                let days = if scenario.follows {
                    &days
                } else {
                    own = self.stops(rule, &states, &seen, (k > 0).then(|| days[0] == 0))?;
                    if k == 0 {
                        days.clone_from(&own);
                    }
                    &own
                };
                self.pay_on(days, &seen, &mut paid)?;
                if !rule.slopes.is_empty() {
                    let controls = self.controls(&scenario.legs, days, &seen);
                    for (slope, own) in rule.slopes.iter().zip(controls) {
                        (paid.iter_mut().zip(own)).for_each(|(x, c)| *x -= slope * c);
                    }
                }
            } else {
                self.payoff.pay(&seen, &mut paid)?;
            }
            if let Some(control) = &scenario.control {
                control.apply(&mixed[..size], &mut paid);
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
            ..SimulatedValue::default()
        }
    }

    /// Prices, and variances if there are any, on one day.
    fn some<'b>(states: &[&'b [f64]], day: usize, width: usize) -> Vec<&'b [f64]> {
        let part = day * width..(day + 1) * width;
        states.iter().map(|own| &own[part.clone()]).collect()
    }

    /// Whether the average of every price is its forward.
    fn has_known_averages(&self) -> bool {
        (self.routes.iter()).all(|own| own[0].is_fair())
    }

    /// For each underlying, how far its price is above the forward on the day on which each
    /// path is exercised.
    fn controls(&self, legs: &[(usize, f64)], days: &[usize], seen: &Seen) -> Vec<Vec<f64>> {
        let stages: Vec<Option<usize>> = (0..self.days.len())
            .map(|day| self.places.iter().position(|&p| p == Some(day)))
            .collect();
        let one = |(i, &(route, lift)): (usize, &(usize, f64))| {
            let route = &self.routes[i][route];
            let own = |(path, &day): (usize, &usize)| {
                let price = seen.on(i, day)[path];
                stages[day].map_or(0.0, |stage| route.excess(stage, price, lift))
            };
            days.iter().enumerate().map(own).collect()
        };
        legs.iter().enumerate().map(one).collect()
    }

    /// The day on which each path is exercised, which is the last one if not earlier. After a
    /// move of the market, `at_once` says whether the option was exercised at once without it:
    /// what it is worth to keep it today is only known there.
    fn stops(
        &self,
        rule: &Rule,
        states: &[&[f64]],
        seen: &Seen,
        at_once: Option<bool>,
    ) -> Result<Vec<usize>> {
        let last = self.days.len() - 1;
        let is_base = at_once.is_none();
        if at_once == Some(true) && self.days[0] == 0 {
            return Ok(vec![0; seen.width]);
        }
        let mut days = vec![last; seen.width];
        let mut left: Vec<usize> = (0..seen.width).collect();
        for day in 0..last {
            if left.is_empty() {
                break;
            }
            let is_known = matches!(rule.fits[day], Fit::Now(_)) && !is_base;
            if is_known || matches!(rule.fits[day], Fit::Keep) {
                continue;
            }
            let (prices, _) = gather(
                &left,
                &Self::some(states, day, seen.width),
                &vec![0.0; seen.width],
            );
            let prices: Vec<&[f64]> = prices.iter().map(Vec::as_slice).collect();
            let amounts = self.payoff.amounts(&prices[..self.jobs.len()])?;
            // The rule compares with what keeping the option is worth in the market itself.
            let later = self.scenarios.first().map_or(seen.later, |own| &own.later);
            let stops = rule.exercises(day, &prices, &amounts, later[day]);
            for (&path, _) in left.iter().zip(&stops).filter(|x| *x.1) {
                days[path] = day;
            }
            let mut stops = stops.into_iter();
            left.retain(|_| !stops.next().unwrap_or(false));
        }
        Ok(days)
    }

    /// What paths pay if exercised on these days.
    fn pay_on(&self, days: &[usize], seen: &Seen, paid: &mut [f64]) -> Result<()> {
        let mut paths: Vec<Vec<usize>> = vec![Vec::new(); self.days.len()];
        for (path, &day) in days.iter().enumerate() {
            paths[day].push(path);
        }
        for (day, paths) in paths.iter().enumerate().filter(|x| !x.1.is_empty()) {
            let (prices, _) = gather(paths, &Self::some(&seen.prices, day, seen.width), paid);
            let prices: Vec<&[f64]> = prices.iter().map(Vec::as_slice).collect();
            for (&path, x) in paths.iter().zip(self.payoff.amounts(&prices)?) {
                paid[path] = x * seen.later[day];
            }
        }
        Ok(())
    }

    /// Learns when to exercise from paths of their own, from the last day to the first: on
    /// each, what paths pay from then on is fitted by functions of the prices.
    fn train(&mut self, engine: &MonteCarloEngine) -> Result<()> {
        let last = self.days.len() - 1;
        let dimensions = self.dimensions();
        let shape = Shape::new(self.jobs.len(), self.random.len(), self.payoff.sorts());
        if last == 0 {
            self.rule = Some(Rule {
                shape,
                fits: Vec::new(),
                signed: false,
                slopes: Vec::new(),
            });
            return Ok(());
        }
        let count = if engine.random {
            engine.exercise_paths.next_multiple_of(WIDTH)
        } else {
            engine.exercise_paths.next_power_of_two().max(WIDTH)
        };
        let draws = Draws::apart(engine, dimensions, TRAINING, !engine.random);
        let blocks = count / WIDTH;
        let prices = run(blocks, |block| {
            let mut normals = vec![0.0; dimensions * WIDTH];
            draws.fill(0, block * WIDTH, WIDTH, &mut normals);
            let lifts = self.starts(block, blocks);
            Ok(self.prices(&lifts, &self.mix(&normals, WIDTH), WIDTH))
        })?;
        let n = self.jobs.len();
        let states = |block: usize| -> Vec<&[f64]> {
            let all: Vec<&[f64]> = prices[block].iter().map(Vec::as_slice).collect();
            self.states(&all, WIDTH)
        };
        let on = |block: usize, day: usize| Self::some(&states(block), day, WIDTH);
        let later = &self.scenarios[0].later;
        // What each path pays from the current day on.
        let mut paid = run(blocks, |block| self.payoff.amounts(&on(block, last)[..n]))?;
        let mut rule = Rule {
            shape,
            fits: vec![Fit::Keep; last],
            signed: paid.iter().flatten().any(|&x| x < 0.0),
            slopes: Vec::new(),
        };
        // How far prices are above their forwards on the day of exercise.
        let known = self.has_known_averages();
        let above = |block: usize, day: usize| {
            let seen = Seen {
                width: WIDTH,
                prices: states(block)[..n].to_vec(),
                later,
            };
            let legs: Vec<_> = (self.starts(block, blocks).into_iter())
                .map(|lift| (0, lift))
                .collect();
            self.controls(&legs, &[day; WIDTH], &seen)
        };
        let mut ends = if known {
            run(blocks, |block| Ok(above(block, last)))?
        } else {
            Vec::new()
        };
        for day in (0..last).rev() {
            let amounts = run(blocks, |block| self.payoff.amounts(&on(block, day)[..n]))?;
            rule.signed |= amounts.iter().flatten().any(|&x| x < 0.0);
            rule.fits[day] = if self.days[day] == 0 {
                Fit::Now(paid.iter().flatten().sum::<f64>() / count as f64)
            } else {
                // Only paths on which exercise pays something.
                let chosen = |block: usize| {
                    let own: &[f64] = &amounts[block];
                    let which: Vec<usize> = (0..WIDTH).filter(|&i| rule.counts(own[i])).collect();
                    let (prices, amounts) = gather(&which, &on(block, day), own);
                    (which, prices, amounts)
                };
                let parts = run(blocks, |block| {
                    let (which, prices, amounts) = chosen(block);
                    let own: Vec<&[f64]> = prices.iter().map(Vec::as_slice).collect();
                    let moments = rule.shape.moments(&own, &amounts);
                    Ok(((which, prices, amounts), moments))
                })?;
                let (chosen, moments): (Vec<_>, Vec<_>) = parts.into_iter().unzip();
                let join = |a: Vec<Moments>, b| a.into_iter().zip(b).map(|(a, b)| a.join(b));
                let moments = (moments.into_iter()).reduce(|a, b| join(a, b).collect());
                let moments = moments.unwrap_or_default();
                if moments.first().is_none_or(|x| x.count == 0.0) {
                    continue;
                }
                let scales = Scales::of(&moments);
                let parts = run(blocks, |block| {
                    let (which, prices, amounts) = &chosen[block];
                    let targets: Vec<f64> = which.iter().map(|&i| paid[block][i]).collect();
                    let prices: Vec<&[f64]> = prices.iter().map(Vec::as_slice).collect();
                    let mut columns = rule.shape.columns(&scales, &prices, amounts);
                    if known {
                        // What prices do from here on averages zero.
                        for (end, now) in ends[block].iter().zip(above(block, day)) {
                            columns.extend(which.iter().map(|&i| end[i] - now[i]));
                        }
                    }
                    Ok(Sums::of(&columns, &targets))
                })?;
                let mut sums = Sums::of(&[], &[]);
                parts.into_iter().for_each(|part| sums.join(part));
                match sums.weights(&rule.shape) {
                    Some(weights) => Fit::Later(scales, weights),
                    None => continue,
                }
            };
            let stops = run(blocks, |block| {
                let stops = rule.exercises(day, &on(block, day), &amounts[block], later[day]);
                let is_needed = known && stops.contains(&true);
                let now = is_needed.then(|| above(block, day));
                Ok((stops, now.unwrap_or_default()))
            })?;
            for (block, (stops, now)) in stops.into_iter().enumerate() {
                for path in (0..WIDTH).filter(|&i| stops[i]) {
                    paid[block][path] = amounts[block][path] * later[day];
                }
                if !now.is_empty() {
                    for (end, now) in ends[block].iter_mut().zip(now) {
                        for path in (0..WIDTH).filter(|&i| stops[i]) {
                            end[path] = now[path];
                        }
                    }
                }
            }
        }
        if known {
            let mut controls = vec![Vec::new(); self.jobs.len()];
            for part in ends {
                (controls.iter_mut().zip(part)).for_each(|(x, own)| x.extend(own));
            }
            rule.slopes = fit_controls(&controls, &paid.concat())[1..].to_vec();
        }
        if self.days[0] == 0 && !self.random.is_empty() {
            // Those paths started elsewhere, so others tell what the option is worth today.
            rule.fits[0] = Fit::Keep;
            let sums = run(blocks, |block| {
                let mut normals = vec![0.0; dimensions * WIDTH];
                draws.fill(0, block * WIDTH, WIDTH, &mut normals);
                let prices = self.prices(&vec![1.0; n], &self.mix(&normals, WIDTH), WIDTH);
                let all: Vec<&[f64]> = prices.iter().map(Vec::as_slice).collect();
                let states = self.states(&all, WIDTH);
                let seen = Seen {
                    width: WIDTH,
                    prices: states[..n].to_vec(),
                    later,
                };
                let mut paid = vec![0.0; WIDTH];
                self.pay_on(&self.stops(&rule, &states, &seen, None)?, &seen, &mut paid)?;
                Ok(paid.iter().sum::<f64>())
            })?;
            rule.fits[0] = Fit::Now(sums.iter().sum::<f64>() / count as f64);
        }
        self.rule = Some(rule);
        Ok(())
    }

    /// How much more than by the rule the option could be worth at most, for one unit at
    /// expiry, with its standard error.
    ///
    /// Whoever knew the whole path would still gain no more on average than the option is
    /// worth, once the changes in value of any trading strategy are taken away. The closer
    /// that strategy is to the option itself, the smaller the bound. Here it follows the option
    /// with the rule found, whose value on each day comes from paths that start there.
    fn gap(&self, engine: &MonteCarloEngine, rule: &Rule) -> Result<(f64, f64)> {
        const TOGETHER: usize = 16;
        let last = self.days.len() - 1;
        let dimensions = self.dimensions();
        if dimensions == 0 {
            return Ok((0.0, 0.0));
        }
        let draws = Draws::apart(engine, dimensions, OUTER, false);
        let inner = Philox::new([engine.seed, INNER]);
        let later = &self.scenarios[0].later;
        let found = run(OUTER_PATHS / TOGETHER, |block| {
            let mut normals = vec![0.0; dimensions * TOGETHER];
            draws.fill(0, block * TOGETHER, TOGETHER, &mut normals);
            let lifts = vec![1.0; self.jobs.len()];
            let prices = self.prices(&lifts, &self.mix(&normals, TOGETHER), TOGETHER);
            let all: Vec<&[f64]> = prices.iter().map(Vec::as_slice).collect();
            let states = self.states(&all, TOGETHER);
            let mut result = vec![f64::NEG_INFINITY; TOGETHER];
            // Value given up on each path by not exercising in the best way so far.
            let mut lost = [0.0; TOGETHER];
            for (day, &later) in later.iter().enumerate() {
                let now = Self::some(&states, day, TOGETHER);
                if day == last {
                    (result.iter_mut().zip(&lost)).for_each(|(x, y)| *x = x.max(*y));
                    break;
                }
                let amounts = self.payoff.amounts(&now[..self.jobs.len()])?;
                let stops = rule.exercises(day, &now, &amounts, later);
                for path in (0..TOGETHER).filter(|&i| rule.counts(amounts[i])) {
                    // Elsewhere a later day always gives more.
                    let pays = amounts[path] * later;
                    let start: Vec<f64> = now.iter().map(|own| own[path]).collect();
                    let id = (block * TOGETHER + path) as u64;
                    let kept = self.kept(rule, day, &start, &inner, id)?;
                    let value = if stops[path] { pays } else { kept };
                    result[path] = result[path].max(pays - value + lost[path]);
                    if stops[path] {
                        lost[path] += kept - pays;
                    }
                }
            }
            Ok(Moments::of(&result))
        })?;
        let all = (found.into_iter()).fold(Moments::default(), Moments::join);
        Ok((all.mean, all.error()))
    }

    /// Value at expiry of keeping the option after a day on which prices and variances are
    /// `start`, and then following the rule.
    fn kept(
        &self,
        rule: &Rule,
        day: usize,
        start: &[f64],
        random: &Philox,
        path: u64,
    ) -> Result<f64> {
        let (n, last) = (self.jobs.len(), self.days.len() - 1);
        let later = &self.scenarios[0].later;
        let from = self.places.iter().position(|&p| p == Some(day));
        let mut variances = start[n..].iter();
        let mut states: Vec<States> = (self.routes.iter().zip(start))
            .map(|(routes, &price)| {
                let own = routes[0].is_random().then(|| variances.next().copied());
                match from {
                    Some(stage) => routes[0].resume(stage, price, own.flatten(), INNER_PATHS),
                    None => routes[0].begin(1.0, INNER_PATHS),
                }
            })
            .collect();
        let factors = self.factors();
        let mut prices = vec![vec![0.0; INNER_PATHS]; n];
        // What paths pay, and how far prices are above where they are expected then.
        let mut paid = Vec::with_capacity(INNER_PATHS);
        let mut controls = vec![Vec::with_capacity(INNER_PATHS); n];
        let begun: Vec<f64> = (self.routes.iter().zip(start))
            .map(|(own, &price)| from.map_or(1.0, |s| 1.0 + own[0].excess(s, price, 1.0)))
            .collect();
        let known = !rule.slopes.is_empty() && begun.iter().all(|&x| x > 0.0);
        for stage in from.map_or(0, |s| s + 1)..self.places.len() {
            let width = states[0].len();
            if width == 0 {
                break;
            }
            let mut normals = vec![0.0; (factors * width).next_multiple_of(4)];
            for (k, four) in normals.chunks_mut(4).enumerate() {
                let counter = [path, day as u64, stage as u64, k as u64];
                for (x, bits) in four.iter_mut().zip(random.draw(counter)) {
                    *x = unit_interval(bits);
                }
            }
            normals.truncate(factors * width);
            normal_quantiles(&mut normals);
            let moves = self.correlate(normals, width);
            for (i, (state, prices)) in states.iter_mut().zip(&mut prices).enumerate() {
                let draws = |k: usize| &moves[k * width..(k + 1) * width];
                let extra = self.random.iter().position(|&own| own == i);
                let own = extra.map_or(&[][..], |k| draws(n + k));
                self.routes[i][0].step(stage, draws(i), own, state, prices);
            }
            let Some(now) = self.places[stage] else {
                continue;
            };
            let own = states.iter().map(|own| &own.variances[..]);
            let seen: Vec<&[f64]> = (prices.iter().map(Vec::as_slice))
                .chain(own.filter(|own| !own.is_empty()))
                .collect();
            let amounts = self.payoff.amounts(&seen[..n])?;
            let stops = if now == last {
                vec![true; width]
            } else {
                rule.exercises(now, &seen, &amounts, later[now])
            };
            for path in (0..width).filter(|&i| stops[i]) {
                paid.push(amounts[path] * later[now]);
                if known {
                    for (i, own) in controls.iter_mut().enumerate() {
                        let above = self.routes[i][0].excess(stage, seen[i][path], 1.0);
                        own.push((1.0 + above) / begun[i] - 1.0);
                    }
                }
            }
            let keep: Vec<bool> = stops.iter().map(|&x| !x).collect();
            states.iter_mut().for_each(|own| own.retain(&keep));
            let width = states[0].len();
            prices.iter_mut().for_each(|own| own.truncate(width));
        }
        Ok(if known {
            fit_controls(&controls, &paid)[0]
        } else {
            paid.iter().sum::<f64>() / paid.len() as f64
        })
    }
}

/// Days on which an option can be exercised, in order. Every day is too many, so an option
/// that can be exercised at any time has about as many days as there are steps in a year.
fn exercise_days(rights: &Rights, jobs: &[Job], per_year: usize) -> Vec<i32> {
    let end = jobs[0].days;
    let mut days = BTreeSet::from([end]);
    match rights {
        Rights::AtExpiry => {}
        Rights::On(dates) => {
            let as_of = jobs[0].market.as_of().unix_days();
            days.extend(dates.iter().map(|date| date.unix_days() - as_of));
        }
        Rights::Always => {
            let count = (per_year as f64 * f64::from(end) / 365.0).ceil().max(8.0);
            days.extend((0..count as usize).map(|i| (f64::from(end) * i as f64 / count) as i32));
            // The last chance before a dividend, and the first one after it.
            let dividends = jobs.iter().flat_map(|job| &job.dividends);
            days.extend(dividends.flat_map(|&(day, _)| [day - 1, day]));
        }
    }
    days.retain(|day| (0..=end).contains(day));
    days.into_iter().collect()
}

impl MonteCarloEngine {
    /// Averages what paths pay.
    fn average(&self, plan: &Plan) -> Result<SimulatedValue> {
        let dimensions = plan.dimensions();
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
        let plan = Plan::new(option, &contracts, self, market)?;
        let mut value = self.average(&plan)?;
        if let (true, Some(rule)) = (self.upper_bound, &plan.rule) {
            let (gap, error) = plan.gap(self, rule)?;
            value.upper_bound = Some(value.npv + gap * plan.scale);
            value.upper_bound_error = Some(hypot(value.standard_error, error * plan.scale));
        }
        Ok(value)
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

simulated!(EuropeanOption AmericanOption BermudanOption DigitalOption PayoffOption AsianOption LookbackOption BarrierOption
    TouchOption RainbowOption SpreadOption BasketOption PathOption);
