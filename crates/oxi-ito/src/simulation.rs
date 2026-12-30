// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. Randomised Sobol points follow A. B. Owen, "Monte Carlo
// variance of scrambled net quadrature" (1997), and variances are joined as by T. F. Chan,
// G. H. Golub and R. J. LeVeque, "Algorithms for computing the sample variance" (1983).

use oxi_ito_math::{Philox, Sobol, normal_quantiles, unit_interval};

use crate::batch::run;
use crate::bridge::Bridge;
use crate::contract::Contract;
use crate::finite_difference::{Gridded, Job, Rights};
use crate::{
    DigitalOption, Error, EuropeanOption, FiniteDifferenceEngine, Market, PayoffOption,
    PricingEngine, Result,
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
/// Every path has its own random numbers, and sums are always added in the same order.
/// Results are thus the same to the last bit for any number of threads and on every platform.
///
/// # Assumptions
///
/// - The standard error covers chance only. Local volatility has a further error from the
///   length of the steps, which [`with_steps_per_year`](Self::with_steps_per_year) reduces.
///
/// # References
///
/// Glasserman (2003), "Monte Carlo Methods in Financial Engineering". Owen (1997), "Monte
/// Carlo variance of scrambled net quadrature".
///
/// # QuantLib counterpart
///
/// `MCEuropeanEngine`, whose standard error is only meant for pseudo-random numbers.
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
#[derive(Debug, Clone, Copy, PartialEq, Default)]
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

impl MonteCarloEngine {
    /// Averages what paths pay. `pay` turns normal draws of some paths, for one dimension after
    /// another, into one amount for each path. The accuracy counts after scaling.
    fn average(
        &self,
        dimensions: usize,
        scale: f64,
        pay: impl Fn(&[f64], &mut [f64]) -> Result<()> + Sync + Send,
    ) -> Result<SimulatedValue> {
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
        let mut totals = vec![Moments::default(); rounds];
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
                let mut paid = vec![0.0; width];
                pay(&normals, &mut paid)?;
                Ok(Moments::of(&paid))
            })?;
            for (&(round, ..), own) in blocks.iter().zip(found) {
                totals[round] = totals[round].join(own);
            }
            done = goal;
            let whole = if self.random {
                totals[0]
            } else {
                let means: Vec<f64> = totals.iter().map(|t| t.mean).collect();
                Moments::of(&means)
            };
            let error = whole.error() * scale.abs();
            let value = SimulatedValue {
                npv: whole.mean * scale,
                standard_error: error,
                paths: done * rounds,
            };
            match self.accuracy {
                Some(wanted) if error > wanted => {
                    if done >= most {
                        return Err(Error::NoConvergence(format!(
                            "{} paths give a standard error of {error}, which is above {wanted}",
                            value.paths
                        )));
                    }
                    goal = (2 * done).min(most);
                }
                _ => return Ok(value),
            }
        }
    }

    /// Values an option that pays at expiry, by the price then.
    fn european(
        &self,
        option: &impl Gridded,
        contract: &Contract,
        market: &Market,
    ) -> Result<SimulatedValue> {
        if contract.expiry < market.as_of() {
            return Ok(SimulatedValue::default());
        }
        let mut grid = FiniteDifferenceEngine::default();
        if self.local {
            grid = grid.with_local_volatility();
        }
        let job = Job::new(option, contract, grid, market)?;
        if job.rights != Rights::AtExpiry {
            return Err(Error::Unsupported(
                "options with early exercise cannot be simulated yet; use the \
                 FiniteDifferenceEngine"
                    .to_owned(),
            ));
        }
        if job.days == 0 {
            return Ok(SimulatedValue {
                npv: job.last()?.npv,
                ..SimulatedValue::default()
            });
        }
        let route = job.route(&[], self.per_year)?;
        let bridge = Bridge::new(&route.times);
        let scale = contract.units() * job.initial(&job.plain())? * route.discount;
        let count = route.stages.len();
        self.average(count, scale, |normals, paid| {
            let width = paid.len();
            let mut moves = vec![0.0; normals.len()];
            bridge.build(normals, &mut moves, width);
            route.walk(&moves, width, |stage, prices| {
                if stage + 1 == count {
                    for part in &job.parts {
                        for (total, x) in paid.iter_mut().zip(part.payoff.amounts(prices)?) {
                            *total += part.sign * x;
                        }
                    }
                }
                Ok(())
            })
        })
    }
}

macro_rules! simulated {
    ($($option:ident)*) => {$(
        impl PricingEngine<$option> for MonteCarloEngine {
            type Output = SimulatedValue;

            fn price(&self, option: &$option, market: &Market) -> Result<SimulatedValue> {
                self.european(option, option.contract(), market)
            }
        }
    )*};
}

simulated!(EuropeanOption DigitalOption PayoffOption);
