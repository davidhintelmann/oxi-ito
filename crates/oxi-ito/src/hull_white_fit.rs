// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Hull-White models that fit quoted volatilities of swaptions and caps.

use oxi_ito_math::Dual;
use oxi_ito_time::Date;

use crate::calibration::FitWeights;
use crate::curve::View;
use crate::error::finite;
use crate::hull_white::{HullWhiteOption, Prepared};
use crate::least_squares::{Errors, Solution, covariance, solve};
use crate::{CapFloor, Error, HullWhite, Market, RateLimits, Result, Swaption, VolatilityKind};

/// An option whose quoted volatility a model is fitted to.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum RateOption {
    /// A swaption.
    Swaption(Swaption),
    /// A cap or a floor.
    CapFloor(CapFloor),
}

impl From<Swaption> for RateOption {
    fn from(option: Swaption) -> Self {
        Self::Swaption(option)
    }
}

impl From<CapFloor> for RateOption {
    fn from(option: CapFloor) -> Self {
        Self::CapFloor(option)
    }
}

impl RateOption {
    /// Last day on which the option depends on volatility.
    fn expiry(&self, market: &Market) -> Result<Date> {
        match self {
            Self::Swaption(option) => Ok(option.expiry()),
            Self::CapFloor(cap) => {
                let plan = cap.plan(market)?;
                let last = plan.caplets.iter().map(|c| c.fixings.1).max();
                Ok(last.unwrap_or(market.as_of()))
            }
        }
    }

    /// Value, vega and volatility in the market.
    fn quoted(&self, market: &Market) -> Result<(f64, f64, f64)> {
        match self {
            Self::Swaption(option) => {
                let value = option.price(market)?;
                Ok((value.npv, value.vega, value.volatility))
            }
            Self::CapFloor(cap) => {
                let collar = |limits: &RateLimits| matches!(limits, RateLimits::Collar { .. });
                if cap.limits().iter().any(collar) {
                    return Err(Error::Unsupported(
                        "a model is fitted to caps or floors, not to collars".to_owned(),
                    ));
                }
                let value = cap.price(market)?;
                let volatility = self.volatility(market, value.npv)?;
                Ok((value.npv, value.vega, volatility))
            }
        }
    }

    /// The volatility that belongs to a value, of the kind that the market has.
    fn volatility(&self, market: &Market, npv: f64) -> Result<f64> {
        match self {
            Self::Swaption(option) => {
                let surface = market.swaption_volatility_surface(option.swap().index())?;
                option.implied_volatility(market, npv, surface.kind())
            }
            Self::CapFloor(cap) => {
                let kind: VolatilityKind = market.caplet_volatility_surface(cap.index())?.kind();
                cap.implied_volatility(market, npv, kind)
            }
        }
    }

    fn goal<'a>(&self, market: &'a Market) -> Result<Goal<'a>> {
        fn parts<'a, I: HullWhiteOption>(option: &I, market: &'a Market) -> Result<Parts<'a>> {
            let Some(plan) = option.prepare(market)? else {
                return Ok(None);
            };
            Ok(Some((plan, option.constants(market)?)))
        }
        let found = match self {
            Self::Swaption(option) => parts(option, market)?,
            Self::CapFloor(cap) => parts(cap, market)?,
        };
        let (npv, vega, volatility) = self.quoted(market)?;
        match found {
            Some((plan, views)) if vega.abs() > 0.0 => Ok(Goal {
                plan,
                views,
                npv,
                vega,
                volatility,
                root_weight: 1.0,
            }),
            _ => Err(Error::invalid(
                "the value of this option does not depend on volatility, so a model cannot be \
                 fitted to it",
            )),
        }
    }
}

type Parts<'a> = Option<(Prepared, [View<'a, Dual<2>>; 2])>;

/// One volatility to fit.
struct Goal<'a> {
    plan: Prepared,
    views: [View<'a, Dual<2>>; 2],
    npv: f64,
    vega: f64,
    volatility: f64,
    root_weight: f64,
}

/// When the volatility of the model may change.
#[derive(Debug, Clone, PartialEq, Default)]
enum Steps {
    #[default]
    Never,
    Expiries,
    Dates(Vec<Date>),
}

/// Limits of the reversion unless others are given.
const REVERSIONS: (f64, f64) = (-0.1, 1.0);
/// Limits of volatilities.
const VOLATILITIES: (f64, f64) = (1e-7, 1.0);
/// How often each start may value all options.
const TRIES: usize = 400;

/// Finds the [`HullWhite`] model that fits quoted volatilities of swaptions, caps and floors best.
///
/// # Model
///
/// The reversion $a$ and the volatilities $\sigma_j$ make
///
/// $$ \sum_i w_i \left( \frac{V_i(a, \sigma) - V_i}{\nu_i} \right)^2 $$
///
/// as small as possible, where $V_i$ are the values of the options at their volatilities in the
/// market and $\nu_i$ their vegas. Each term is the error of a volatility, as long as it is small.
///
/// There are three usual ways:
///
/// - One volatility and a reversion, the default, for many options.
/// - One volatility for each expiry, at a [reversion that you
///   choose](Self::with_reversion), for options with different expiries. It fits all quotes exactly if
///   they don't fall too fast over time. This is usual for a Bermudan swaption, with the European ones
///   on its dates.
/// - Both, for more options than expiries.
///
/// # Assumptions
///
/// - Options are valued with the volatilities that the market holds for their strikes: a
///   [`SwaptionVolatility`](crate::SwaptionVolatility), a [`CapletVolatility`](crate::CapletVolatility)
///   or [`CapQuotes`](crate::CapQuotes).
/// - The model has no smile, so it fits one strike for each expiry and length well, but not
///   several.
/// - Reversion stays between -0.1 and 1 unless [`with_limits`](Self::with_limits) says otherwise.
///   Swaptions of one length say little about it.
///
/// # Method
///
/// Levenberg-Marquardt with exact derivatives, in which parameters stop at their limits.
///
/// # References
///
/// Levenberg (1944), "A method for the solution of certain non-linear problems in least
/// squares". Marquardt (1963), "An algorithm for least-squares estimation of nonlinear
/// parameters".
///
/// # QuantLib counterpart
///
/// `HullWhite::calibrate` with a `SwaptionHelper` or `CapHelper` for each quote, and for
/// volatilities by expiry `Gsr::calibrateVolatilitiesIterative`.
///
/// # Tolerance
///
/// Finds the parameters that made the quotes within about 1e-8. Agrees with the models in
/// QuantLib's tests within 1.3e-5 for volatilities, and 0.00013 for reversions.
///
/// # Example
///
/// ```
/// use oxi_ito::{Date, HullWhiteCalibration, Market, OvernightIndex::Estr, Swaption};
/// use oxi_ito::SwaptionVolatility;
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_ois_curve(Estr, &[("1Y", 0.0201), ("20Y", 0.0262)])?
///     .with_swaption_volatility(Estr, SwaptionVolatility::flat(0.0078)?)?;
///
/// // Swaptions that end with the same ten-year swap.
/// let mut options = Vec::new();
/// for (expiry, length) in [("1Y", "9Y"), ("3Y", "7Y"), ("5Y", "5Y"), ("8Y", "2Y")] {
///     let option = Swaption::from_tenors(Estr, today, expiry.parse()?, length.parse()?)?;
///     options.push(option.at_the_money(&market)?);
/// }
/// let fit = HullWhiteCalibration::new(options)
///     .with_reversion(0.03)?
///     .with_volatility_by_expiry()
///     .fit(&market)?;
/// assert!(fit.largest_error() < 1e-9);
/// assert_eq!(fit.model().volatilities().len(), 4);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct HullWhiteCalibration {
    options: Vec<RateOption>,
    limits: (f64, f64),
    steps: Steps,
    weights: FitWeights,
}

impl HullWhiteCalibration {
    /// A calibration to these options, with one volatility and a reversion that is fitted too.
    pub fn new<O: Into<RateOption>>(options: impl IntoIterator<Item = O>) -> Self {
        Self {
            options: options.into_iter().map(Into::into).collect(),
            limits: REVERSIONS,
            steps: Steps::Never,
            weights: FitWeights::Equal,
        }
    }

    /// Keeps the reversion at a number.
    pub fn with_reversion(self, reversion: f64) -> Result<Self> {
        self.with_limits(reversion, reversion)
    }

    /// Keeps the reversion between two numbers.
    pub fn with_limits(mut self, low: f64, high: f64) -> Result<Self> {
        let limits = (finite("lower limit", low)?, finite("upper limit", high)?);
        if low > high {
            return Err(Error::invalid(format!(
                "the lower limit {low} of the reversion is above the upper one, {high}"
            )));
        }
        self.limits = limits;
        Ok(self)
    }

    /// Lets volatility change on the expiry of every option. For a cap, that is its last fixing.
    pub fn with_volatility_by_expiry(mut self) -> Self {
        self.steps = Steps::Expiries;
        self
    }

    /// Lets volatility change on these dates, so that one date makes two volatilities. Dates from the
    /// last expiry on have no effect.
    pub fn with_volatility_by_date(mut self, dates: &[Date]) -> Self {
        self.steps = Steps::Dates(dates.to_vec());
        self
    }

    /// Says how much each option counts.
    pub fn with_weights(mut self, weights: FitWeights) -> Self {
        self.weights = weights;
        self
    }

    /// The options.
    pub fn options(&self) -> &[RateOption] {
        &self.options
    }

    /// Dates until which each volatility applies. One that never changes ends with the last expiry.
    fn dates(&self, market: &Market, expiries: &[Date]) -> Result<Vec<Date>> {
        let last = expiries.iter().copied().max().unwrap_or(market.as_of());
        let mut dates = match &self.steps {
            Steps::Never => Vec::new(),
            Steps::Expiries => expiries.to_vec(),
            Steps::Dates(dates) => dates.clone(),
        };
        dates.sort_unstable();
        dates.dedup();
        if let Some(early) = dates.iter().find(|d| **d <= market.as_of()) {
            return Err(Error::invalid(format!(
                "volatility can only change after {}, not on {early}",
                market.as_of()
            )));
        }
        // Volatilities that no option depends on cannot be found.
        dates.retain(|d| *d < last);
        dates.push(last);
        Ok(dates)
    }

    /// Finds the model for the volatilities that a market holds.
    pub fn fit(&self, market: &Market) -> Result<HullWhiteFit> {
        if self.options.is_empty() {
            return Err(Error::invalid("a model needs options to be fitted to"));
        }
        let mut goals = Vec::with_capacity(self.options.len());
        let mut expiries = Vec::with_capacity(self.options.len());
        for (i, option) in self.options.iter().enumerate() {
            let named = |e: Error| e.within(&format!("option {i}"));
            goals.push(option.goal(market).map_err(named)?);
            expiries.push(option.expiry(market)?);
        }
        let vegas: Vec<f64> = goals.iter().map(|g| g.vega * g.vega).collect();
        let weights = self.weights.scaled(goals.len(), || vegas)?;
        for (goal, weight) in goals.iter_mut().zip(&weights) {
            goal.root_weight = weight.sqrt();
        }
        let used: Vec<&Goal<'_>> = goals.iter().filter(|g| g.root_weight > 0.0).collect();

        let dates = self.dates(market, &expiries)?;
        let (low, high) = self.limits;
        let free = dates.len() + usize::from(low < high);
        if used.len() < free {
            return Err(Error::invalid(format!(
                "{} options cannot determine {free} parameters; add options, choose the \
                 reversion, or let volatility change less often",
                used.len()
            )));
        }
        let model = |p: &[f64]| {
            let changes = dates[..dates.len() - 1].to_vec();
            HullWhite::checked(p[0], changes, p[1..].to_vec())
        };
        let errors = |p: &[f64]| -> Result<Errors> {
            let model = model(p)?;
            let (mut values, mut slopes) = (Vec::new(), Vec::new());
            for goal in &used {
                let (npv, row) = model.slopes(&goal.plan, &goal.views)?;
                let scale = goal.root_weight / goal.vega;
                values.push((npv - goal.npv) * scale);
                slopes.push(row.into_iter().map(|s| s * scale).collect());
            }
            Ok(Errors { values, slopes })
        };
        let mut limits = vec![VOLATILITIES; dates.len() + 1];
        limits[0] = self.limits;
        let starts: &[f64] = if low < high {
            &[0.03, 0.2, -0.02]
        } else {
            &[low]
        };
        let mut best: Option<Solution> = None;
        let mut failure = None;
        for &reversion in starts {
            let mut start = vec![0.01; dates.len() + 1];
            start[0] = reversion;
            match solve(&start, &limits, TRIES, &errors) {
                Ok(found) => {
                    if best.as_ref().is_none_or(|b| found.cost() < b.cost()) {
                        best = Some(found);
                    }
                }
                Err(error) => failure = Some(error),
            }
        }
        let Some(best) = best else {
            return Err(failure.unwrap_or_else(|| Error::invalid("nothing to fit")));
        };
        let model = model(&best.at)?;
        let quotes = (goals.iter().zip(&self.options))
            .zip(expiries.iter().zip(&weights))
            .map(|((goal, option), (&expiry, &weight))| {
                let (npv, _) = model.slopes(&goal.plan, &goal.views)?;
                Ok(FittedOption {
                    expiry,
                    quoted: goal.volatility,
                    fitted: option.volatility(market, npv)?,
                    weight,
                })
            })
            .collect::<Result<_>>()?;
        let mut labels = vec!["Reversion".to_owned()];
        labels.extend(match self.steps {
            Steps::Never => vec!["Volatility".to_owned()],
            _ => dates.iter().map(Date::to_string).collect(),
        });
        Ok(HullWhiteFit {
            model,
            quotes,
            labels,
            error: (2.0 * best.cost() / used.len() as f64).sqrt(),
            converged: best.converged,
            at_limits: (best.at.iter().zip(&limits))
                .map(|(x, (low, high))| low < high && (x <= low || x >= high))
                .collect(),
            spread: covariance(&best),
        })
    }
}

/// One option that a [`HullWhite`] model was fitted to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FittedOption {
    /// The expiry, or for a cap the last day on which a rate is fixed.
    pub expiry: Date,
    /// The volatility in the market. For a cap, it is the single one for all periods.
    pub quoted: f64,
    /// The volatility at which the option has the value that the model gives.
    pub fitted: f64,
    /// How much the option counted. Weights are one on average.
    pub weight: f64,
}

/// The result of a [`HullWhiteCalibration`].
#[derive(Debug, Clone)]
pub struct HullWhiteFit {
    model: HullWhite,
    quotes: Vec<FittedOption>,
    labels: Vec<String>,
    error: f64,
    converged: bool,
    at_limits: Vec<bool>,
    /// Covariance of the parameters for errors of size one.
    spread: Vec<Vec<f64>>,
}

impl HullWhiteFit {
    /// The model that fits best.
    pub fn model(&self) -> &HullWhite {
        &self.model
    }

    /// The volatility of every option, in the market and in the model.
    pub fn quotes(&self) -> &[FittedOption] {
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

    /// Whether no better parameters were found nearby.
    pub fn has_converged(&self) -> bool {
        self.converged
    }

    /// Names of the parameters, in the order of the lists below: the reversion, and then the
    /// volatility or the date until which each one applies.
    pub fn labels(&self) -> &[String] {
        &self.labels
    }

    /// Whether each parameter ended at one of its limits, without being fixed. A volatility at
    /// its limit of almost zero means that quotes fall too fast for the model.
    pub fn at_limits(&self) -> &[bool] {
        &self.at_limits
    }

    /// Standard deviation of each parameter if quotes had independent errors with a standard
    /// deviation of `noise`, such as 0.0001 for a basis point.
    ///
    /// Large values mean that quite different parameters fit the quotes about as well, which is
    /// usual for the reversion. They are zero for parameters that are fixed or that a limit holds.
    pub fn uncertainty(&self, noise: f64) -> Vec<f64> {
        let one = |i: usize| self.spread[i][i].sqrt() * noise.abs();
        (0..self.spread.len()).map(one).collect()
    }
}
