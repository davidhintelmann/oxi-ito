// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Parameters of a Heston model that fit quoted volatilities.

#[cfg(feature = "parallel")]
use rayon::prelude::*;

use oxi_ito_math::{Dual, Real, exp, ln};
use oxi_ito_time::Date;

use crate::error::finite;
use crate::heston::{self, ALL, CALM, LABELS};
use crate::least_squares::{Errors, Solution, covariance, solve};
use crate::{Error, Heston, Market, Result, Volatility};

/// How much each quote counts in a calibration.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum FitWeights {
    /// All volatilities count the same.
    #[default]
    Equal,
    /// By vega at the quoted volatility, so that errors count about as they change prices.
    /// Strikes far from the forward then count little.
    Vega,
    /// A weight for each of the [quotes](HestonCalibration::quotes), in order. Those of zero
    /// are left out.
    Each(Vec<f64>),
}

impl FitWeights {
    /// The weights of `count` quotes, which are one on average among those that count.
    /// `by_vega` has those that belong to [`Vega`](Self::Vega).
    pub(crate) fn scaled(
        &self,
        count: usize,
        by_vega: impl FnOnce() -> Vec<f64>,
    ) -> Result<Vec<f64>> {
        let weights = match self {
            Self::Equal => vec![1.0; count],
            Self::Vega => by_vega(),
            Self::Each(weights) => weights.clone(),
        };
        scaled(weights, count)
    }
}

/// Checks weights, and scales them so that they are one on average among those that count.
pub(crate) fn scaled(mut weights: Vec<f64>, count: usize) -> Result<Vec<f64>> {
    if weights.len() != count {
        return Err(Error::invalid(format!(
            "expected {count} weights, one for each quote, got {}",
            weights.len()
        )));
    }
    if let Some(w) = weights.iter().find(|w| !(**w >= 0.0 && w.is_finite())) {
        return Err(Error::invalid(format!(
            "a weight must be zero or more, got {w}"
        )));
    }
    let used = weights.iter().filter(|w| **w > 0.0).count();
    let average = weights.iter().sum::<f64>() / used.max(1) as f64;
    if average > 0.0 {
        weights.iter_mut().for_each(|w| *w /= average);
    }
    Ok(weights)
}

/// One volatility that a model was fitted to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FittedQuote {
    /// The expiry.
    pub expiry: Date,
    /// The strike.
    pub strike: f64,
    /// The volatility in the market.
    pub quoted: f64,
    /// The volatility of the model.
    pub fitted: f64,
    /// How much the quote counted. Weights are one on average.
    pub weight: f64,
}

/// One volatility to fit.
struct Goal {
    expiry: Date,
    strike: f64,
    volatility: f64,
    years: f64,
    /// Logarithm of the strike over the forward.
    k: f64,
    root_weight: f64,
}

/// Limits of the parameters unless others are given.
const LIMITS: [(f64, f64); ALL] = [
    (0.0, 9.0),
    (0.01, 20.0),
    (0.0, 9.0),
    (0.0, 10.0),
    (-0.999, 0.999),
    (0.0, 20.0),
    (-2.0, 2.0),
    (0.0, 1.0),
];

/// How often each start may compute all volatilities.
const TRIES: usize = 400;

/// A model that is this close to all quotes, on average, is the one that made them.
const EXACT: f64 = 1e-10;

/// Finds the [`Heston`] model that fits the volatility of an underlying best.
///
/// # Model
///
/// The parameters $p$ make
///
/// $$ \sum_i w_i \left( \sigma_p(K_i, T_i) - \sigma_i \right)^2 $$
///
/// as small as possible, where $\sigma_i$ are quoted volatilities and $\sigma_p$ those that
/// belong to the prices of the model. Exact derivatives of all volatilities by all parameters
/// lead there.
///
/// # Assumptions
///
/// - Quotes are read from the volatility that the market holds: at each strike
///   [by strike](Volatility::by_strike), or at the strikes of each smile
///   [by delta](Volatility::by_delta), with butterflies as they were meant. Other volatilities
///   need [`with_strikes`](Self::with_strikes).
/// - The search starts from several guesses, and the best result counts. That makes it likely,
///   but not certain, that no other parameters fit better.
/// - Unless [`with_limits`](Self::with_limits) says otherwise, variances stay below 9, the
///   volatility of variance below 10, mean reversion between 0.01 and 20, and correlation
///   between -0.999 and 0.999. There are at most 20 jumps per year, with a mean between -2
///   and 2 and a deviation of at most 1.
/// - One set of parameters for all expiries rarely fits short ones well without jumps.
///
/// # Method
///
/// Levenberg-Marquardt, in which parameters stop at their limits. The result does not depend on
/// the number of threads.
///
/// # References
///
/// Levenberg (1944), "A method for the solution of certain non-linear problems in least
/// squares". Marquardt (1963), "An algorithm for least-squares estimation of nonlinear
/// parameters". Nielsen (1999), "Damping parameter in Marquardt's method".
///
/// # QuantLib counterpart
///
/// `HestonModel::calibrate` and `BatesModel::calibrate` with a `HestonModelHelper` for each
/// quote and `LevenbergMarquardt`, from one start that you choose and with derivatives by
/// small moves.
///
/// # Tolerance
///
/// Finds the parameters that made a surface within about 1e-9. For the quotes on the
/// DAX in QuantLib's tests, errors are as small as those that Sepp published.
///
/// # Example
///
/// ```
/// use oxi_ito::{Date, DayCount, DiscountCurve, Market, Underlying, Volatility};
/// use oxi_ito::HestonCalibration;
///
/// let today = Date::new(2026, 3, 16)?;
/// let smiles = [
///     (Date::new(2026, 6, 19)?, vec![(80.0, 0.34), (90.0, 0.29), (100.0, 0.25), (110.0, 0.23)]),
///     (Date::new(2026, 12, 18)?, vec![(80.0, 0.31), (100.0, 0.26), (120.0, 0.23)]),
///     (Date::new(2027, 6, 18)?, vec![(80.0, 0.30), (100.0, 0.26), (120.0, 0.24)]),
/// ];
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::by_strike(&smiles)?)?;
///
/// let fit = HestonCalibration::new().fit(&market, "ACME")?;
/// assert!(fit.error() < 0.005);
/// assert!(fit.model().correlation < 0.0);
/// // The same market, with the model in place of the quotes.
/// assert!(fit.market().volatility_surface("ACME")?.heston_model().is_some());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct HestonCalibration {
    jumps: bool,
    weights: FitWeights,
    limits: Vec<(usize, f64, f64)>,
    start: Option<Heston>,
    strikes: Option<Vec<(Date, Vec<f64>)>>,
}

/// The place of a parameter, given its name in any case, with spaces, dashes or underscores.
fn place(label: &str) -> Result<usize> {
    let plain = |s: &str| s.to_ascii_uppercase().replace(['_', '-'], " ");
    let found = LABELS.iter().position(|l| plain(l) == plain(label));
    found.ok_or_else(|| {
        Error::invalid(format!(
            "a Heston model has no parameter {label:?}, only {}",
            LABELS.join(", ")
        ))
    })
}

impl HestonCalibration {
    /// A calibration without jumps, in which all quotes count the same.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds [jumps](crate::Jumps) to the model.
    pub fn with_jumps(mut self) -> Self {
        self.jumps = true;
        self
    }

    /// Says how much each quote counts.
    pub fn with_weights(mut self, weights: FitWeights) -> Self {
        self.weights = weights;
        self
    }

    /// Keeps a parameter between two values.
    pub fn with_limits(mut self, label: &str, low: f64, high: f64) -> Result<Self> {
        let i = place(label)?;
        let (low, high) = (finite("lower limit", low)?, finite("upper limit", high)?);
        if low > high {
            return Err(Error::invalid(format!(
                "the lower limit {low} of the {} is above the upper one, {high}",
                LABELS[i].to_ascii_lowercase()
            )));
        }
        // Both must be possible parameters.
        let mut model = [0.04, 1.0, 0.04, 0.3, 0.0, 0.0, 0.0, 0.0];
        for x in [low, high] {
            model[i] = x;
            heston::check(&model)?;
        }
        self.limits.push((i, low, high));
        Ok(self)
    }

    /// Starts from a model, such as that of yesterday, instead of several guesses.
    pub fn with_start(mut self, model: Heston) -> Result<Self> {
        heston::check(&model.quotes())?;
        self.start = Some(model);
        Ok(self)
    }

    /// Fits the volatility at these strikes for each expiry, instead of those that were quoted.
    pub fn with_strikes(mut self, strikes: &[(Date, Vec<f64>)]) -> Self {
        self.strikes = Some(strikes.to_vec());
        self
    }

    fn goals(&self, market: &Market, name: &str) -> Result<Vec<Goal>> {
        let surface = market.volatility_surface(name)?;
        let rows = match &self.strikes {
            Some(rows) => rows.clone(),
            None => (surface.expiries())
                .map(|date| Ok((date, market.volatility_strikes(name, date)?)))
                .collect::<Result<_>>()?,
        };
        let mut goals = Vec::new();
        for (expiry, strikes) in rows {
            if expiry <= market.as_of() {
                return Err(Error::invalid(format!(
                    "a model can only be fitted to expiries after {}, got {expiry}",
                    market.as_of()
                )));
            }
            let forward = market.option_forward(name, expiry)?;
            let years = market.volatility_years(name, expiry);
            for strike in strikes {
                let volatility = market.volatility(name, expiry, Some(strike))?;
                if volatility <= 0.0 {
                    return Err(Error::invalid(format!(
                        "a model needs volatilities above zero, got {volatility} on {expiry} at \
                         {strike}"
                    )));
                }
                goals.push(Goal {
                    expiry,
                    strike,
                    volatility,
                    years,
                    k: ln(strike / forward),
                    root_weight: 1.0,
                });
            }
        }
        if goals.is_empty() {
            return Err(Error::invalid(format!(
                "the volatility of {name:?} has no strikes to fit a model to; give some"
            )));
        }
        Ok(goals)
    }

    fn weigh(&self, goals: &mut [Goal]) -> Result<()> {
        let by_vega = || {
            let one = |g: &Goal| {
                let s = g.volatility * g.years.sqrt();
                let d1 = -g.k / s + 0.5 * s;
                let vega = exp(-0.5 * d1 * d1) * g.years.sqrt();
                vega * vega
            };
            goals.iter().map(one).collect()
        };
        let weights = self.weights.scaled(goals.len(), by_vega)?;
        for (goal, w) in goals.iter_mut().zip(weights) {
            goal.root_weight = w.sqrt();
        }
        Ok(())
    }

    /// Limits of all parameters in use.
    fn bounds(&self) -> Vec<(f64, f64)> {
        let mut all = LIMITS;
        for &(i, low, high) in &self.limits {
            all[i] = (low, high);
        }
        all[..if self.jumps { ALL } else { CALM }].to_vec()
    }

    /// Guesses from the volatilities near the forward and the slope of the smiles.
    fn guesses(&self, goals: &[&Goal]) -> Vec<Vec<f64>> {
        let near = |years: f64| {
            let own = goals.iter().filter(|g| g.years == years);
            let best = own.min_by(|a, b| a.k.abs().total_cmp(&b.k.abs()));
            best.map_or(0.04, |g| g.volatility * g.volatility)
        };
        let times = goals.iter().map(|g| g.years);
        let (first, last) = times.fold((f64::MAX, 0.0f64), |(a, b), t| (a.min(t), b.max(t)));
        let (now, later) = (near(first), near(last));
        let count = goals.len() as f64;
        let mean = |f: &dyn Fn(&Goal) -> f64| goals.iter().map(|g| f(g)).sum::<f64>() / count;
        let (k, v) = (mean(&|g| g.k), mean(&|g| g.volatility));
        let tilt = mean(&|g| (g.k - k) * (g.volatility - v));
        let rho = if tilt > 0.0 { 0.5 } else { -0.5 };
        let all = [
            (1.0, 0.5, rho),
            (4.0, 1.5, rho),
            (0.3, 0.3, rho),
            (1.5, 0.8, 0.0),
        ];
        let calm = all.map(|(speed, wild, rho)| vec![now, speed, later, wild, rho]);
        if !self.jumps {
            return calm.to_vec();
        }
        // Few large jumps, or many small ones.
        let own = [[0.3, 0.3 * rho, 0.1], [2.0, 0.1 * rho, 0.08]];
        let pairs = calm.iter().flat_map(|c| own.iter().map(move |j| (c, j)));
        pairs.map(|(c, j)| [c.as_slice(), j].concat()).collect()
    }

    /// The volatilities that [`fit`](Self::fit) would fit a model to, by expiry and strike.
    pub fn quotes(&self, market: &Market, underlying: &str) -> Result<Vec<(Date, f64, f64)>> {
        let goals = self.goals(market, underlying)?;
        Ok(goals
            .iter()
            .map(|g| (g.expiry, g.strike, g.volatility))
            .collect())
    }

    /// Finds the parameters for the volatility that a market holds for an underlying.
    ///
    /// Uses all available threads with the `parallel` feature.
    pub fn fit(&self, market: &Market, underlying: &str) -> Result<HestonFit> {
        let mut goals = self.goals(market, underlying)?;
        self.weigh(&mut goals)?;
        let bounds = self.bounds();
        let used: Vec<&Goal> = goals.iter().filter(|g| g.root_weight > 0.0).collect();
        let free = bounds.iter().filter(|(low, high)| low < high).count();
        if used.len() < free {
            return Err(Error::invalid(format!(
                "{} quotes cannot determine {free} parameters; add quotes, or fix some parameters \
                 by limits that are equal",
                used.len()
            )));
        }
        let starts = match self.start {
            Some(model) => {
                let mut start = model.quotes();
                // Jumps that the start does not have begin like those of the first guess.
                let guess = self.guesses(&used).swap_remove(0);
                start.extend(guess.iter().skip(start.len()));
                start.truncate(bounds.len());
                vec![start]
            }
            None => self.guesses(&used),
        };
        let mut best: Option<Solution> = None;
        let mut evaluations = 0;
        let mut failure = None;
        for start in starts {
            let found = match solve(&start, &bounds, TRIES, &|p| errors(&used, p)) {
                Ok(found) => found,
                Err(error) => {
                    failure = Some(error);
                    continue;
                }
            };
            evaluations += found.evaluations;
            if best.as_ref().is_none_or(|b| found.cost() < b.cost()) {
                best = Some(found);
            }
            let cost = best.as_ref().map_or(f64::INFINITY, Solution::cost);
            if 2.0 * cost <= EXACT * EXACT * used.len() as f64 {
                break;
            }
        }
        let Some(best) = best else {
            return Err(failure.unwrap_or_else(|| Error::invalid("nothing to fit")));
        };
        let quotes = goals
            .iter()
            .map(|g| {
                Ok(FittedQuote {
                    expiry: g.expiry,
                    strike: g.strike,
                    quoted: g.volatility,
                    fitted: heston::volatility(&best.at, g.years, g.k)?,
                    weight: g.root_weight * g.root_weight,
                })
            })
            .collect::<Result<_>>()?;
        let model = Heston::from_quotes(&best.at);
        let days = market.volatility_surface(underlying)?.day_count();
        let volatility = Volatility::heston(model)?.with_day_count(days)?;
        Ok(HestonFit {
            model,
            market: market.with_volatility(underlying, volatility)?,
            quotes,
            error: (2.0 * best.cost() / used.len() as f64).sqrt(),
            evaluations,
            converged: best.converged,
            at_limits: (best.at.iter().zip(&bounds))
                .map(|(x, (low, high))| low < high && (x <= low || x >= high))
                .collect(),
            spread: covariance(&best),
        })
    }
}

/// The result of a [`HestonCalibration`].
///
/// Look at more than the parameters: [`error`](Self::error) and [`quotes`](Self::quotes) say how
/// well they fit, and [`uncertainty`](Self::uncertainty) and
/// [`correlations`](Self::correlations) how well the quotes determine them.
#[derive(Debug, Clone)]
pub struct HestonFit {
    model: Heston,
    market: Market,
    quotes: Vec<FittedQuote>,
    error: f64,
    evaluations: usize,
    converged: bool,
    at_limits: Vec<bool>,
    /// Covariance of the parameters for errors of size one.
    spread: Vec<Vec<f64>>,
}

impl HestonFit {
    /// The model that fits best.
    pub fn model(&self) -> Heston {
        self.model
    }

    /// The market with that model as the volatility of the underlying.
    pub fn market(&self) -> &Market {
        &self.market
    }

    /// Every volatility, as it was quoted and as the model has it.
    pub fn quotes(&self) -> &[FittedQuote] {
        &self.quotes
    }

    /// The root of the average squared error of volatilities, with their weights.
    pub fn error(&self) -> f64 {
        self.error
    }

    /// The largest error of a volatility that counted.
    pub fn largest_error(&self) -> f64 {
        let used = self.quotes.iter().filter(|q| q.weight > 0.0);
        used.map(|q| (q.fitted - q.quoted).abs())
            .fold(0.0, f64::max)
    }

    /// How often all volatilities were computed, from all starts together.
    pub fn evaluations(&self) -> usize {
        self.evaluations
    }

    /// Whether no better parameters were found nearby. Otherwise the search gave up, and a
    /// [start](HestonCalibration::with_start) at the result can continue it.
    pub fn has_converged(&self) -> bool {
        self.converged
    }

    /// Names of the parameters, in the order of all other lists.
    pub fn labels(&self) -> &'static [&'static str] {
        &LABELS[..self.spread.len()]
    }

    /// Whether each parameter ended at one of its limits, without being fixed. Others might
    /// then fit better beyond it.
    pub fn at_limits(&self) -> &[bool] {
        &self.at_limits
    }

    /// Standard deviation of each parameter if quotes had independent errors with a standard
    /// deviation of `noise`, such as 0.001 for 0.1 percentage points. Quotes with a weight of
    /// four count as twice as precise.
    ///
    /// Large values mean that quite different parameters fit the quotes about as well. They
    /// are infinite for parameters without any effect, and zero for those that are fixed or
    /// that a limit holds. They hold for small errors, around the result.
    pub fn uncertainty(&self, noise: f64) -> Vec<f64> {
        let one = |i: usize| self.spread[i][i].sqrt() * noise.abs();
        (0..self.spread.len()).map(one).collect()
    }

    /// Correlations of the parameters under such errors. Close to 1 or -1, two of them can
    /// hardly be told apart: the quotes only determine a combination. They are zero for
    /// parameters that are fixed, held by a limit or without effect.
    pub fn correlations(&self) -> Vec<Vec<f64>> {
        let size = |i: usize| self.spread[i][i].sqrt();
        let one = |i: usize, j: usize| {
            if i == j {
                return 1.0;
            }
            let found = self.spread[i][j] / (size(i) * size(j));
            if found.is_finite() {
                found.clamp(-1.0, 1.0)
            } else {
                0.0
            }
        };
        let width = self.spread.len();
        (0..width)
            .map(|i| (0..width).map(|j| one(i, j)).collect())
            .collect()
    }
}

/// Errors of all volatilities, with their derivatives.
fn errors(goals: &[&Goal], p: &[f64]) -> Result<Errors> {
    let quotes: Vec<Dual<ALL>> = (p.iter().enumerate())
        .map(|(i, &x)| Dual::variable(x, i))
        .collect();
    let one = |g: &&Goal| -> Result<(f64, Vec<f64>)> {
        let found = heston::volatility(&quotes, g.years, Dual::from(g.k))?;
        let value = found.value() - g.volatility;
        let slopes = (0..p.len()).map(|i| found.derivative(i) * g.root_weight);
        Ok((value * g.root_weight, slopes.collect()))
    };
    #[cfg(feature = "parallel")]
    let rows: Result<Vec<_>> = goals.par_iter().map(one).collect();
    #[cfg(not(feature = "parallel"))]
    let rows: Result<Vec<_>> = goals.iter().map(one).collect();
    let (values, slopes) = rows?.into_iter().unzip();
    Ok(Errors { values, slopes })
}
