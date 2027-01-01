// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Parameters of SABR models that fit quoted smiles.

use oxi_ito_math::{ln, normal_density};
use oxi_ito_time::{Convention, Date, Tenor, TimeUnit};

use crate::error::finite;
use crate::least_squares::{Errors, Solution, covariance, solve};
use crate::sabr::{ALPHA, BETA, LABELS, NU, RHO};
use crate::swaption::forward_rate;
use crate::{
    CapFloor, CapletVolatility, Error, FitWeights, Market, NegativeProbability, RateIndex,
    RateLimits, Result, Sabr, SabrMethod, SwaptionVolatility, VolatilityKind,
};

/// One volatility that a [`Sabr`] model was fitted to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FittedStrike {
    /// The strike.
    pub strike: f64,
    /// The volatility in the market.
    pub quoted: f64,
    /// The volatility of the model.
    pub fitted: f64,
    /// How much the quote counted. Weights are one on average.
    pub weight: f64,
}

/// How often each start may compute a smile.
const TRIES: usize = 300;

/// Limits of nu, which also keep rho between -1 and 1.
const CALMEST: f64 = 1e-6;
const WILDEST: f64 = 50.0;

/// A model this close to all quotes, on average, is the one that made them.
const EXACT: f64 = 1e-11;

/// Finds the [`Sabr`] models that fit quoted smiles best.
///
/// # Model
///
/// For each smile, the parameters make the sum of squared errors of volatilities, with their
/// weights, as small as possible. Beta is chosen and not fitted, unless
/// [`with_free_beta`](Self::with_free_beta) says otherwise, because rho has nearly the same effect.
///
/// # Assumptions
///
/// - Each smile has at least as many quotes as free parameters, which are three: alpha, nu and rho.
/// - The search starts from several guesses, and the best result counts.
/// - Nu stays below 50.
///
/// # Method
///
/// Levenberg-Marquardt with exact derivatives. The result names the strikes at which the fitted
/// formula implies negative probabilities.
///
/// # References
///
/// See [`Sabr`], and [`HestonCalibration`](crate::HestonCalibration) for the search.
///
/// # QuantLib counterpart
///
/// `SABRInterpolation`, and for whole markets `SabrSwaptionVolatilityCube`.
///
/// # Tolerance
///
/// Finds the parameters that made a smile within about 1e-7.
///
/// # Example
///
/// ```
/// use oxi_ito::{SabrCalibration, VolatilityKind::Normal};
///
/// let quotes = [(0.01, 0.0079), (0.02, 0.0074), (0.03, 0.0075), (0.04, 0.0081), (0.05, 0.0089)];
/// let fit = SabrCalibration::new(0.5).with_shift(0.03).fit(Normal, 0.025, 5.0, &quotes)?;
/// assert!(fit.largest_error() < 1e-4);
/// // Only strikes near the lowest possible rate, -3%, have negative probabilities.
/// assert!(fit.negative_probabilities().iter().all(|n| n.to < -0.027));
/// # Ok::<(), oxi_ito::Error>(())
/// ```
#[derive(Debug, Clone)]
pub struct SabrCalibration {
    beta: f64,
    free_beta: bool,
    shift: f64,
    method: SabrMethod,
    weights: FitWeights,
    exact: bool,
}

/// One smile to fit.
struct Smile {
    forward: f64,
    years: f64,
    quotes: Vec<(f64, f64)>,
}

impl SabrCalibration {
    /// A calibration of models with this beta and no shift, in which all quotes count the same.
    pub fn new(beta: f64) -> Self {
        Self {
            beta,
            free_beta: false,
            shift: 0.0,
            method: SabrMethod::default(),
            weights: FitWeights::default(),
            exact: false,
        }
    }

    /// Fits beta too, starting from the one given. Different values then often fit about as well;
    /// see [`SabrFit::uncertainty`].
    pub fn with_free_beta(mut self) -> Self {
        self.free_beta = true;
        self
    }

    /// Allows rates down to minus this number. Lognormal volatilities must have the same shift.
    pub fn with_shift(mut self, shift: f64) -> Self {
        self.shift = shift;
        self
    }

    /// Chooses how the volatilities of the models are computed.
    pub fn with_method(mut self, method: SabrMethod) -> Self {
        self.method = method;
        self
    }

    /// Says how much each quote counts. For several smiles, `Each` has the weights of all of them,
    /// one smile after another.
    pub fn with_weights(mut self, weights: FitWeights) -> Self {
        self.weights = weights;
        self
    }

    /// Makes each model return the quote at the money exactly, which every smile then needs.
    pub fn with_exact_at_the_money(mut self) -> Self {
        self.exact = true;
        self
    }

    /// Fits one smile: volatilities by strike, for a rate with a forward, `years` before expiry.
    pub fn fit(
        &self,
        kind: VolatilityKind,
        forward: f64,
        years: f64,
        quotes: &[(f64, f64)],
    ) -> Result<SabrFit> {
        let smile = Smile {
            forward,
            years,
            quotes: quotes.to_vec(),
        };
        let weights = match &self.weights {
            FitWeights::Each(weights) => Some(weights.as_slice()),
            _ => None,
        };
        self.fit_one(kind, &smile, weights)
    }

    fn base(&self) -> Result<Sabr> {
        let model = Sabr::new(1.0, self.beta, 0.0, 0.0)?.with_shift(self.shift)?;
        Ok(model.with_method(self.method))
    }

    /// Roots of the weights, which are one on average.
    fn weigh(
        &self,
        kind: VolatilityKind,
        smile: &Smile,
        given: Option<&[f64]>,
    ) -> Result<Vec<f64>> {
        let count = smile.quotes.len();
        let weights: Vec<f64> = match (&self.weights, given) {
            (FitWeights::Vega, _) => {
                let one = |&(strike, volatility): &(f64, f64)| {
                    let s = volatility * smile.years.sqrt();
                    let d = match kind {
                        VolatilityKind::Normal => (smile.forward - strike) / s,
                        VolatilityKind::Lognormal { shift } => {
                            ln((smile.forward + shift) / (strike + shift)) / s + 0.5 * s
                        }
                    };
                    let vega = normal_density(d);
                    vega * vega
                };
                smile.quotes.iter().map(one).collect()
            }
            (_, Some(given)) => given.to_vec(),
            _ => vec![1.0; count],
        };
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
        let scale = if average > 0.0 { average } else { 1.0 };
        Ok(weights.iter().map(|w| (w / scale).sqrt()).collect())
    }

    fn fit_one(
        &self,
        kind: VolatilityKind,
        smile: &Smile,
        given: Option<&[f64]>,
    ) -> Result<SabrFit> {
        let base = self.base()?;
        let Smile {
            forward,
            years,
            ref quotes,
        } = *smile;
        if finite("time to expiry", years)? <= 0.0 {
            return Err(Error::invalid(format!(
                "a smile needs a time to expiry above zero, got {years}"
            )));
        }
        base.section(kind, forward, 0.0)?; // checks the forward rate
        let lowest = match kind {
            VolatilityKind::Normal if self.beta == 0.0 && !self.free_beta => f64::NEG_INFINITY,
            _ => -self.shift,
        };
        for &(strike, volatility) in quotes {
            if finite("strike", strike)? <= lowest {
                return Err(Error::invalid(format!(
                    "a SABR model with a shift of {} cannot fit a strike of {strike}: use a \
                     larger shift",
                    self.shift
                )));
            }
            if finite("volatility", volatility)? <= 0.0 {
                return Err(Error::invalid(format!(
                    "a model needs volatilities above zero, got {volatility} at {strike}"
                )));
            }
        }
        if quotes.windows(2).any(|w| w[0].0 >= w[1].0) {
            return Err(Error::invalid("strikes must increase"));
        }
        let roots = self.weigh(kind, smile, given)?;
        let nearest = (quotes.iter())
            .min_by(|a, b| (a.0 - forward).abs().total_cmp(&(b.0 - forward).abs()))
            .copied()
            .ok_or_else(|| Error::invalid("a smile needs quotes"))?;
        if self.exact && (nearest.0 - forward).abs() > 1e-10 {
            return Err(Error::invalid(format!(
                "there is no quote at the money, at {forward}, for the model to return"
            )));
        }
        // With an exact quote, alpha follows from the others.
        let free = 2 + usize::from(!self.exact) + usize::from(self.free_beta);
        let used = roots.iter().filter(|w| **w > 0.0).count();
        if used < free + usize::from(self.exact) {
            return Err(Error::invalid(format!(
                "{used} quotes cannot determine a SABR model, which needs at least {}",
                free + usize::from(self.exact)
            )));
        }

        let model = |p: &[f64]| -> Result<Sabr> {
            let model = Sabr {
                alpha: p[0],
                beta: p[1],
                nu: p[2],
                rho: p[3],
                ..base
            };
            if self.exact {
                return model.with_at_the_money(kind, forward, years, nearest.1);
            }
            Ok(model)
        };
        let errors = |p: &[f64]| -> Result<Errors> {
            let section = model(p)?.section(kind, forward, years)?;
            let level = if self.exact {
                Some(section.look(forward)?.by)
            } else {
                None
            };
            let mut values = Vec::with_capacity(used);
            let mut slopes = Vec::with_capacity(used);
            for (&(strike, quoted), root) in quotes.iter().zip(&roots).filter(|x| *x.1 > 0.0) {
                let found = section.look(strike)?;
                let places = [ALPHA, BETA, NU, RHO];
                let row = places.map(|i| match level {
                    // Alpha moves so that the volatility at the money stays.
                    Some(_) if i == ALPHA => 0.0,
                    Some(by) => found.by[i] - found.by[ALPHA] * by[i] / by[ALPHA],
                    None => found.by[i],
                });
                values.push((found.level - quoted) * root);
                slopes.push(row.map(|x| x * root).to_vec());
            }
            Ok(Errors { values, slopes })
        };
        // Smiles depend on nu rho and nu^2 rather than on each alone, so the search moves the first
        // and the rest of nu, at a right angle to it. Both determine nu and rho.
        let plain = |p: &[f64]| -> [f64; 4] {
            let nu = (p[2] * p[2] + p[3] * p[3]).sqrt();
            [p[0], p[1], nu, p[2] / nu]
        };
        let turned = |p: &[f64]| -> Result<Errors> {
            let p = plain(p);
            let (nu, rho) = (p[2], p[3]);
            let side = (1.0 - rho * rho).max(0.0).sqrt();
            let mut errors = errors(&p)?;
            for row in &mut errors.slopes {
                let (by_nu, by_rho) = (row[2], row[3] / nu);
                row[2] = by_nu * rho + by_rho * side * side;
                row[3] = by_nu * side - by_rho * rho * side;
            }
            Ok(errors)
        };
        let bounds = [
            if self.exact {
                (1.0, 1.0)
            } else {
                (1e-12, 1e12)
            },
            if self.free_beta {
                (0.001, 1.0)
            } else {
                (self.beta, self.beta)
            },
            (-WILDEST, WILDEST),
            (CALMEST, WILDEST),
        ];
        let mut best: Option<Solution> = None;
        let (mut evaluations, mut failure) = (0, None);
        // Smiles of short expiries bend more.
        let usual = (1.0 / years.sqrt()).clamp(0.3, 3.0);
        for (nu, rho) in [(usual, -0.3), (usual, 0.4), (0.3 * usual, 0.0)] {
            let start = Sabr {
                beta: self.beta.max(bounds[1].0),
                nu,
                rho,
                ..base
            };
            let found = (start.with_at_the_money(kind, forward, years, nearest.1)).and_then(|s| {
                let start = [s.alpha, s.beta, nu * rho, nu * (1.0 - rho * rho).sqrt()];
                solve(&start, &bounds, TRIES, &turned)
            });
            let found = match found {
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
            if 2.0 * cost <= EXACT * EXACT * used as f64 {
                break;
            }
        }
        let Some(best) = best else {
            return Err(failure.unwrap_or_else(|| Error::invalid("nothing to fit")));
        };
        let at = plain(&best.at);
        let model = model(&at)?;
        // Nu or rho can have reached the end of what is possible.
        let calm = best.held[3] && at[2] <= 2.0 * CALMEST;
        let (wild, tilted) = (at[2] >= WILDEST, best.held[3] && !calm);
        let natural = Solution {
            held: vec![best.held[0], best.held[1], calm || wild, calm || tilted],
            errors: errors(&at)?,
            ..best
        };
        let section = model.section(kind, forward, years)?;
        let each = quotes.iter().zip(&roots).map(|(&(strike, quoted), root)| {
            Ok(FittedStrike {
                strike,
                quoted,
                fitted: section.look(strike)?.level,
                weight: root * root,
            })
        });
        Ok(SabrFit {
            model,
            forward,
            years,
            quotes: each.collect::<Result<_>>()?,
            error: (2.0 * natural.cost() / used as f64).sqrt(),
            evaluations,
            converged: natural.converged,
            at_limits: vec![
                false,
                self.free_beta && (at[1] <= bounds[1].0 || at[1] >= bounds[1].1),
                calm || wild,
                tilted,
            ],
            spread: covariance(&natural),
            negative: model.negative_probabilities(kind, forward, years)?,
        })
    }

    /// Fits each of several smiles, and says which one fails.
    fn fit_all(&self, kind: VolatilityKind, smiles: &[(String, Smile)]) -> Result<Vec<SabrFit>> {
        if self.free_beta && smiles.len() > 1 {
            return Err(Error::Unsupported(
                "beta can only be fitted to one smile, because it must be the same for all \
                 smiles of an index"
                    .to_owned(),
            ));
        }
        let count: usize = smiles.iter().map(|s| s.1.quotes.len()).sum();
        let mut given = match &self.weights {
            FitWeights::Each(weights) if weights.len() != count => {
                return Err(Error::invalid(format!(
                    "expected {count} weights, one for each quote, got {}",
                    weights.len()
                )));
            }
            FitWeights::Each(weights) => Some(weights.as_slice()),
            _ => None,
        };
        let one = |(label, smile): &(String, Smile)| {
            let own = given.map(|all| {
                let (own, rest) = all.split_at(smile.quotes.len());
                given = Some(rest);
                own
            });
            self.fit_one(kind, smile, own)
                .map_err(|e| e.within(&format!("the smile for {label}")))
        };
        smiles.iter().map(one).collect()
    }

    /// Fits a model for each date to the volatilities by strike that a market holds for single
    /// periods of an index.
    ///
    /// They can be given, or solved from quotes for whole caps. In that case the models replace the
    /// quotes, and no longer follow them. For overnight rates, forward rates are those of periods
    /// with this length, which is three months unless given.
    pub fn fit_caplets(
        &self,
        market: &Market,
        index: impl Into<RateIndex>,
        period: Option<Tenor>,
    ) -> Result<SabrMarketFit> {
        let index = index.into();
        let surface = market.caplet_volatility_surface(index)?;
        let smiles = surface.smiles().ok_or_else(|| {
            Error::invalid(format!(
                "the volatilities of {index} do not depend on strike, so there is no smile to fit"
            ))
        })?;
        let mut dates = Vec::with_capacity(smiles.len());
        let mut rows = Vec::with_capacity(smiles.len());
        for (date, quotes) in smiles {
            let forward = period_rate(market, index, date, period, surface.has_whole_periods())?;
            let years = surface.day_count().year_fraction(market.as_of(), date);
            dates.push(date);
            rows.push((
                date.to_string(),
                Smile {
                    forward,
                    years,
                    quotes,
                },
            ));
        }
        let fits = self.fit_all(surface.kind(), &rows)?;
        let models: Vec<_> = (dates.into_iter().zip(&fits))
            .map(|(d, f)| (d, f.model))
            .collect();
        let fitted = CapletVolatility::by_sabr(&models)?.like(surface)?;
        Ok(SabrMarketFit {
            market: market.with_caplet_volatility(index, fitted)?,
            smiles: rows.into_iter().map(|r| r.0).zip(fits).collect(),
        })
    }

    /// Fits a model for each swap with quotes by strike to the swaption volatilities that a market
    /// holds for an index.
    ///
    /// If [smiles](SwaptionVolatility::with_smiles) were added to volatilities at the money, models
    /// are fitted to those swaps that have a smile, and return their quote at the money exactly.
    /// For all other swaps with a quote at the money, nu and rho follow straight lines between
    /// those models, and alpha comes from the quote.
    ///
    /// Forward swap rates discount on the index's own curve, unless another is given.
    pub fn fit_swaptions(
        &self,
        market: &Market,
        index: impl Into<RateIndex>,
        discount_curve: Option<&str>,
    ) -> Result<SabrMarketFit> {
        let index = index.into();
        let placed = market.placed_swaptions(index)?;
        let surface = &placed.surface;
        let kind = surface.kind();
        let nodes = placed.smiles().ok_or_else(|| {
            Error::invalid(format!(
                "the volatilities of swaps on {index} do not depend on strike, so there is no \
                 smile to fit"
            ))
        })?;
        let smile = |expiry: Date, length: Tenor, strikes: &[(bool, f64)]| -> Result<Smile> {
            let forward = forward_rate(market, index, expiry, length, discount_curve)?;
            let one = |&(from_forward, strike): &(bool, f64)| {
                let strike = if from_forward {
                    forward + strike
                } else {
                    strike
                };
                let found = market.swaption_volatility(index, expiry, length, strike, forward)?;
                Ok((strike, found))
            };
            Ok(Smile {
                forward,
                years: placed.years(expiry),
                quotes: strikes.iter().map(one).collect::<Result<_>>()?,
            })
        };
        let mut rows = Vec::with_capacity(nodes.len());
        for node in &nodes {
            let label = format!("{} {}", node.expiry, node.length);
            rows.push((label, smile(node.date, node.length, &node.strikes)?));
        }
        let own = Self {
            exact: self.exact || surface.has_smiles(),
            ..self.clone()
        };
        let fits = own.fit_all(kind, &rows)?;
        let models = nodes.iter().zip(&fits);
        let models = SwaptionVolatility::by_sabr(&grouped(
            models.map(|(n, f)| ((n.expiry, n.length), f.model)),
        ))?;
        let mut fitted = models.like(surface)?;
        if surface.has_smiles() {
            // Models for every swap with a quote at the money.
            let between = market.with_swaption_volatility(index, fitted.with_extrapolation())?;
            let between = between.placed_swaptions(index)?;
            let mut all = Vec::new();
            for (expiry, date, length) in placed.places() {
                let level = smile(date, length, &[(true, 0.0)])?;
                let at = |e: Error| e.within(&format!("{expiry} {length}"));
                let model = (between.model(date, length)?)
                    .with_at_the_money(kind, level.forward, level.years, level.quotes[0].1)
                    .map_err(at)?;
                all.push(((expiry, length), model));
            }
            fitted = SwaptionVolatility::by_sabr(&grouped(all.into_iter()))?.like(surface)?;
        }
        Ok(SabrMarketFit {
            market: market.with_swaption_volatility(index, fitted)?,
            smiles: rows.into_iter().map(|r| r.0).zip(fits).collect(),
        })
    }
}

/// Rows by expiry of values that come one expiry after another.
fn grouped<E: PartialEq, L, M>(each: impl Iterator<Item = ((E, L), M)>) -> Vec<(E, Vec<(L, M)>)> {
    let mut rows: Vec<(E, Vec<(L, M)>)> = Vec::new();
    for ((expiry, length), model) in each {
        match rows.last_mut() {
            Some(row) if row.0 == expiry => row.1.push((length, model)),
            _ => rows.push((expiry, vec![(length, model)])),
        }
    }
    rows
}

/// Forward rate of the period to which a date of [`CapletVolatility`] belongs.
fn period_rate(
    market: &Market,
    index: RateIndex,
    date: Date,
    period: Option<Tenor>,
    whole_periods: bool,
) -> Result<f64> {
    let calendar = index.calendar();
    let (start, length) = match index {
        RateIndex::Term(own) => (
            calendar.add_business_days(date, index.fixing_days())?,
            own.tenor(),
        ),
        RateIndex::Overnight(_) => {
            let length = period.unwrap_or(Tenor::new(3, TimeUnit::Months));
            let start = if whole_periods {
                // The date is that of the last rate, one day before the end.
                let end = calendar.add_business_days(date, 1)?;
                let back = Tenor::new(-length.count(), length.unit());
                calendar.advance(end, back, Convention::ModifiedFollowing, false)?
            } else {
                date
            };
            (start, length)
        }
    };
    let limits = RateLimits::Cap(0.0);
    let cap = CapFloor::starting(index, start, length, limits)?;
    let cap = match index {
        RateIndex::Overnight(_) => cap.with_step(length)?,
        RateIndex::Term(_) => cap,
    };
    cap.first_rate(market)
}

/// The result of a [`SabrCalibration`] for one smile.
#[derive(Debug, Clone)]
pub struct SabrFit {
    model: Sabr,
    forward: f64,
    years: f64,
    quotes: Vec<FittedStrike>,
    error: f64,
    evaluations: usize,
    converged: bool,
    at_limits: Vec<bool>,
    /// Covariance of the parameters for errors of size one.
    spread: Vec<Vec<f64>>,
    negative: Vec<NegativeProbability>,
}

impl SabrFit {
    /// The model that fits best.
    pub fn model(&self) -> Sabr {
        self.model
    }

    /// The forward rate.
    pub fn forward(&self) -> f64 {
        self.forward
    }

    /// Time to expiry.
    pub fn years(&self) -> f64 {
        self.years
    }

    /// Every volatility, as it was quoted and as the model has it.
    pub fn quotes(&self) -> &[FittedStrike] {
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

    /// Strikes at which the model implies negative probabilities, as in
    /// [`Sabr::negative_probabilities`].
    pub fn negative_probabilities(&self) -> &[NegativeProbability] {
        &self.negative
    }

    /// How often the smile was computed, from all starts together.
    pub fn evaluations(&self) -> usize {
        self.evaluations
    }

    /// Whether no better parameters were found nearby.
    pub fn has_converged(&self) -> bool {
        self.converged
    }

    /// Names of the parameters, in the order of the lists below.
    pub fn labels(&self) -> &'static [&'static str] {
        &LABELS
    }

    /// Whether each parameter ended at one of its limits, without being fixed.
    pub fn at_limits(&self) -> &[bool] {
        &self.at_limits
    }

    /// Standard deviation of each parameter if quotes had independent errors with a standard
    /// deviation of `noise`, such as 0.0001 for a basis point.
    ///
    /// Large values mean that quite different parameters fit the quotes about as well. They are
    /// infinite for parameters without any effect, and zero for those that are fixed or that a
    /// limit holds, and for alpha if it follows from the quote at the money.
    pub fn uncertainty(&self, noise: f64) -> Vec<f64> {
        let one = |i: usize| self.spread[i][i].sqrt() * noise.abs();
        (0..self.spread.len()).map(one).collect()
    }
}

/// The result of a [`SabrCalibration`] for all smiles of an index.
#[derive(Debug, Clone)]
pub struct SabrMarketFit {
    market: Market,
    smiles: Vec<(String, SabrFit)>,
}

impl SabrMarketFit {
    /// The market with the models in place of the volatilities they were fitted to.
    pub fn market(&self) -> &Market {
        &self.market
    }

    /// The fit of each smile, with its date, or its expiry and length such as `5Y 10Y`.
    pub fn smiles(&self) -> &[(String, SabrFit)] {
        &self.smiles
    }

    /// The largest error of any volatility that counted.
    pub fn largest_error(&self) -> f64 {
        let each = self.smiles.iter().map(|s| s.1.largest_error());
        each.fold(0.0, f64::max)
    }
}
