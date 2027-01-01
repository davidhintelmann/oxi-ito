// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/termstructures/volatility/sabr.cpp
// Copyright (C) 2006 Ferdinando Ametrano
// Copyright (C) 2006 Mario Pucci
// Copyright (C) 2006 StatPro Italia srl
// Copyright (C) 2015 Peter Caspers
// Copyright (C) 2019 Klaus Spanderen

use std::f64::consts::PI;

use oxi_ito_math::{Curved, Dual, Real, exp, ln};

use crate::error::finite;
use crate::sabr_grid::{Density, growth, widest};
use crate::{
    Error, OptionKind, Result, VolatilityKind, bachelier_volatility, black_volatility,
    swaption_volatility::Located,
};

/// How volatilities follow from the parameters of a [`Sabr`] model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum SabrMethod {
    /// The formulas of Hagan and others. They are fast and what markets quote by, but can imply
    /// negative probabilities at low strikes, and lose accuracy over long times.
    #[default]
    Formula,
    /// The distribution of the rate, computed on a grid. Probabilities are never negative apart
    /// from rounding. It takes about a millisecond for each rate.
    Grid,
}

/// The SABR model: a rate whose volatility is random too.
///
/// # Model
///
/// $$ dF = \sigma\\,(F + s)^\beta\\,dW_1, \quad d\sigma = \nu\\,\sigma\\,dW_2, \quad
///    \sigma_0 = \alpha, \quad dW_1\\,dW_2 = \rho\\,dt $$
///
/// - $\alpha$ sets the level of volatility. Its size depends on $\beta$.
/// - $\beta$, from 0 to 1, says how volatility changes with the level of rates. It is usually
///   chosen and not fitted, because $\rho$ has nearly the same effect on a smile.
/// - $\nu$ is the volatility of volatility, and bends the smile.
/// - $\rho$ tilts the smile.
/// - $s$ is the shift: rates cannot fall below $-s$.
///
/// With $\beta = 0$ and [normal](VolatilityKind::Normal) volatilities, rates have no lower limit
/// and the shift has no effect.
///
/// # Method
///
/// Hagan's formulas, or his equation for the distribution of the rate after
/// [`with_method`](Self::with_method). Both are approximations that assume that $\nu^2 T$ is small.
/// [`negative_probabilities`](Self::negative_probabilities) says where a formula contradicts
/// itself.
///
/// For normal volatilities and $\beta = 0$, the formula uses the exact distance from the forward
/// rate, so that negative rates are possible.
///
/// ```
/// use oxi_ito::{Sabr, VolatilityKind::Normal};
///
/// let model = Sabr::new(0.035, 0.5, 0.4, -0.2)?.with_shift(0.02)?;
/// let volatility = model.volatility(Normal, 0.025, 0.035, 5.0)?;
/// assert!((volatility - 0.00815).abs() < 1e-5);
/// # Ok::<(), oxi_ito::Error>(())
/// ```
///
/// # References
///
/// P. Hagan, D. Kumar, A. Lesniewski and D. Woodward, "Managing smile risk" (2002). P. Hagan and
/// D. Kumar, "Arbitrage free SABR" (2013).
///
/// # QuantLib counterpart
///
/// `shiftedSabrVolatility`, for the formulas.
///
/// # Tolerance
///
/// Formulas match QuantLib 1.44.1 within 1e-12. For $\nu = 0$ the grid is within 0.03 basis points
/// of exact volatilities up to 2.5 standard deviations from the forward, and 0.2 up to 4.
///
/// Both approximate the model. In an example with normal volatilities near 80 basis points,
/// $\beta = 0.5$ and $\nu$ between 0.3 and 0.5, they were too high by this many basis points, for
/// strikes from a third to 1.7 times the forward:
///
/// | Years | Formula | Grid |
/// |---|---|---|
/// | 1 | 0 to 2 | 0 to 1 |
/// | 5 | 1 to 5 | 0 to 1 |
/// | 10 | 3 to 13 | 3 to 4 |
/// | 30 | 19 to 33 | 11 to 18 |
///
/// Parameters fitted with the same method make up for most of this at the quoted strikes, but do
/// not use them in another model. Derivatives on the grid are exact for its cells. When the number
/// of cells changes, prices jump by about 1e-9 of the notional.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Sabr {
    /// Level of volatility.
    pub alpha: f64,
    /// Power of the rate, from 0 to 1.
    pub beta: f64,
    /// Volatility of volatility.
    pub nu: f64,
    /// Correlation of the rate and its volatility.
    pub rho: f64,
    /// Added to rates, which cannot fall below its negative.
    pub shift: f64,
    /// How volatilities are computed.
    pub method: SabrMethod,
}

/// A range of strikes to which a model gives a negative probability.
/// See [`Sabr::negative_probabilities`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NegativeProbability {
    /// Lowest strike.
    pub from: f64,
    /// Highest strike.
    pub to: f64,
    /// Probability that the rate ends between them, which is below zero.
    pub probability: f64,
}

/// Directions of derivatives.
pub(crate) const FORWARD: usize = 0;
pub(crate) const STRIKE: usize = 1;
pub(crate) const ALPHA: usize = 2;
pub(crate) const BETA: usize = 3;
pub(crate) const NU: usize = 4;
pub(crate) const RHO: usize = 5;

/// A volatility with its derivatives in the directions above.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Found {
    pub(crate) level: f64,
    pub(crate) by: [f64; 6],
}

/// The parameters as numbers of any type.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Parameters<T> {
    pub(crate) forward: T,
    pub(crate) alpha: T,
    pub(crate) beta: T,
    pub(crate) nu: T,
    pub(crate) rho: T,
}

/// `ln((sqrt(1 - 2 rho z + z^2) + z - rho) / (1 - rho)) / z`, without loss of digits near zero.
pub(crate) fn stretch<T: Real>(z: T, rho: T) -> T {
    let one = T::from(1.0);
    if z.value().abs() < 0.05 {
        // The derivative of the logarithm generates Legendre's polynomials of rho.
        let (mut before, mut now) = (one, rho);
        let (mut power, mut sum) = (z, one);
        for n in 1..13 {
            sum += power * now / f64::from(n + 1);
            power *= z;
            let next =
                (rho * now * f64::from(2 * n + 1) - before * f64::from(n)) / f64::from(n + 1);
            (before, now) = (now, next);
        }
        return sum;
    }
    let root = (z * z - rho * z * 2.0 + 1.0).sqrt();
    let inside = if (z - rho).value() >= 0.0 {
        (root + z - rho) / (one - rho)
    } else {
        (one + rho) / (root - z + rho)
    };
    inside.ln() / z
}

/// Hagan's volatility. Forward and strike include the shift.
fn formula<T: Real>(normal: bool, p: &Parameters<T>, strike: T, years: f64) -> T {
    let Parameters {
        forward,
        alpha,
        beta,
        nu,
        rho,
    } = *p;
    let bend = (rho * rho * -3.0 + 2.0) * nu * nu / 24.0;
    if normal && beta.value() == 0.0 {
        let z = nu / alpha * (forward - strike);
        return alpha / stretch(z, rho) * (bend * years + 1.0);
    }
    let rest = -beta + 1.0;
    let log = (forward / strike).ln();
    let middle = (forward * strike).ln() * 0.5;
    // Powers of the geometric mean of forward and strike.
    let root = (middle * rest).exp();
    let z = nu / alpha * root * log;
    let c = rest * rest * log * log;
    let wide = c / 24.0 + c * c / 1920.0 + 1.0;
    let level = alpha / root;
    let skew = rho * beta * nu * level / 4.0;
    let drop = if normal {
        beta * (beta - 2.0) * level * level / 24.0
    } else {
        rest * rest * level * level / 24.0
    };
    let own = if normal {
        let d = log * log;
        alpha * (middle * beta).exp() * (d / 24.0 + d * d / 1920.0 + 1.0)
    } else {
        level
    };
    own / wide / stretch(z, rho) * ((drop + skew + bend) * years + 1.0)
}

/// A model for one rate and expiry, ready for any strike.
pub(crate) struct Section {
    model: Sabr,
    kind: VolatilityKind,
    forward: f64,
    years: f64,
    density: Option<Density<Dual<5>>>,
}

/// Names of the parameters in the order of fits.
pub(crate) const LABELS: [&str; 4] = ["ALPHA", "BETA", "NU", "RHO"];

fn outside(rate: f64, shift: f64) -> Error {
    Error::OutOfRange(format!(
        "a SABR model with a shift of {shift} does not allow a forward rate of {rate}: use a \
         larger shift, or a beta of zero with normal volatilities"
    ))
}

impl Sabr {
    /// A model without shift. `alpha` must be above zero, `beta` between 0 and 1, `nu` zero or
    /// more, and `rho` between -1 and 1.
    pub fn new(alpha: f64, beta: f64, nu: f64, rho: f64) -> Result<Self> {
        Self {
            alpha,
            beta,
            nu,
            rho,
            shift: 0.0,
            method: SabrMethod::Formula,
        }
        .check()
    }

    /// Allows rates down to minus this number.
    pub fn with_shift(mut self, shift: f64) -> Result<Self> {
        self.shift = shift;
        self.check()
    }

    /// Chooses how volatilities are computed.
    pub fn with_method(mut self, method: SabrMethod) -> Self {
        self.method = method;
        self
    }

    /// The model with the `alpha` at which an option at the money has a volatility. Traders often
    /// keep the other parameters while that volatility moves.
    ///
    /// ```
    /// use oxi_ito::{Sabr, VolatilityKind::Normal};
    ///
    /// let model = Sabr::new(1.0, 0.5, 0.4, -0.2)?.with_shift(0.02)?;
    /// let model = model.with_at_the_money(Normal, 0.025, 5.0, 0.0080)?;
    /// assert!((model.volatility(Normal, 0.025, 0.025, 5.0)? - 0.0080).abs() < 1e-15);
    /// # Ok::<(), oxi_ito::Error>(())
    /// ```
    pub fn with_at_the_money(
        mut self,
        kind: VolatilityKind,
        forward: f64,
        years: f64,
        volatility: f64,
    ) -> Result<Self> {
        if finite("volatility", volatility)? <= 0.0 {
            return Err(Error::invalid(format!(
                "a SABR model needs a volatility above zero, got {volatility}"
            )));
        }
        self.alpha = 1.0;
        self.section(kind, forward, 0.0)?; // checks everything else
        let moved = match self.floor(kind) {
            Some(floor) => forward - floor,
            None => 1.0,
        };
        let power = match kind {
            VolatilityKind::Normal => self.beta,
            VolatilityKind::Lognormal { .. } => self.beta - 1.0,
        };
        self.alpha = volatility * exp(-power * ln(moved));
        for _ in 0..50 {
            let found = self.section(kind, forward, years)?.look(forward)?;
            let step = (volatility - found.level) / found.by[ALPHA];
            if !step.is_finite() || found.by[ALPHA] <= 0.0 {
                break;
            }
            let next = (self.alpha + step).clamp(0.5 * self.alpha, 2.0 * self.alpha);
            let done = (next - self.alpha).abs() <= 4.0 * f64::EPSILON * next
                || (found.level - volatility).abs() <= 2.0 * f64::EPSILON * volatility;
            self.alpha = next;
            if done {
                return Ok(self);
            }
        }
        Err(Error::NoConvergence(format!(
            "no alpha gives a volatility of {volatility} at the money after {years} years"
        )))
    }

    pub(crate) fn check(self) -> Result<Self> {
        let all = [self.alpha, self.beta, self.nu, self.rho, self.shift];
        let fine = all.iter().all(|x| x.is_finite())
            && self.alpha > 0.0
            && (0.0..=1.0).contains(&self.beta)
            && self.nu >= 0.0
            && self.rho.abs() < 1.0
            && self.shift >= 0.0;
        if fine {
            return Ok(self);
        }
        Err(Error::invalid(format!(
            "a SABR model needs alpha above 0, beta from 0 to 1, nu of 0 or more, rho between -1 \
             and 1 and a shift of 0 or more; got alpha {}, beta {}, nu {}, rho {} and shift {}",
            self.alpha, self.beta, self.nu, self.rho, self.shift
        )))
    }

    /// The shift of lognormal volatilities must be that of the model.
    pub(crate) fn check_kind(&self, kind: VolatilityKind) -> Result<()> {
        match kind.check()? {
            VolatilityKind::Lognormal { shift } if shift != self.shift => {
                Err(Error::invalid(format!(
                    "the SABR model has a shift of {}, but its lognormal volatilities one of \
                     {shift}",
                    self.shift
                )))
            }
            _ => Ok(()),
        }
    }

    /// The lowest rate, if there is one.
    fn floor(&self, kind: VolatilityKind) -> Option<f64> {
        let free = self.beta == 0.0 && kind == VolatilityKind::Normal;
        (!free).then_some(-self.shift)
    }

    /// The volatility for a strike, `years` before expiry.
    ///
    /// It is zero for strikes at or below the lowest possible rate, where the option is certain to
    /// be exercised, or not to be. Where the formula breaks down and gives no volatility above
    /// zero, this is an error.
    pub fn volatility(
        &self,
        kind: VolatilityKind,
        forward: f64,
        strike: f64,
        years: f64,
    ) -> Result<f64> {
        finite("strike", strike)?;
        Ok(self.section(kind, forward, years)?.look(strike)?.level)
    }

    /// Volatilities for several strikes. On a grid this takes hardly longer than one.
    pub fn smile(
        &self,
        kind: VolatilityKind,
        forward: f64,
        strikes: &[f64],
        years: f64,
    ) -> Result<Vec<f64>> {
        let section = self.section(kind, forward, years)?;
        let one = |&strike: &f64| Ok(section.look(finite("strike", strike)?)?.level);
        strikes.iter().map(one).collect()
    }

    /// Strikes between which the volatilities imply that the rate ends there with a probability
    /// below zero, which allows arbitrage. Empty if there are none.
    ///
    /// Strikes within six standard deviations of the forward rate are searched, and ranges with a
    /// probability closer to zero than -1e-8 left out. The formulas have such ranges at low
    /// strikes, when rates are low or expiries long. [`SabrMethod::Grid`] avoids them.
    /// A narrow one just above the lowest possible rate is usual, and matters only for strikes near it.
    ///
    /// ```
    /// use oxi_ito::{Sabr, SabrMethod::Grid, VolatilityKind::Normal};
    ///
    /// let model = Sabr::new(0.35, 0.25, 1.0, -0.1)?; // an example of Hagan and Kumar
    /// let found = model.negative_probabilities(Normal, 1.0, 1.0)?;
    /// assert!(found[0].to < 0.2 && found[0].probability < -0.01);
    /// assert!(model.with_method(Grid).negative_probabilities(Normal, 1.0, 1.0)?.is_empty());
    /// # Ok::<(), oxi_ito::Error>(())
    /// ```
    pub fn negative_probabilities(
        &self,
        kind: VolatilityKind,
        forward: f64,
        years: f64,
    ) -> Result<Vec<NegativeProbability>> {
        const POINTS: usize = 600;
        // Checks the parameters.
        drop(
            self.with_method(SabrMethod::Formula)
                .section(kind, forward, years)?,
        );
        if self.method == SabrMethod::Grid || years <= 0.0 {
            return Ok(Vec::new());
        }
        let (base, p) = self.parameters(kind, forward);
        let normal = kind == VolatilityKind::Normal;
        let floored = self.floor(kind).is_some();
        let edges = widest(|sides| Density::<f64>::edges(&p, floored, years, (sides, POINTS)))?.0;
        // The density, and the probability to end below.
        let at = |k: f64| -> (f64, f64) {
            let k = Curved::<1>::variable(k, 0);
            let q = Parameters {
                forward: Curved::from(p.forward),
                alpha: p.alpha.into(),
                beta: p.beta.into(),
                nu: p.nu.into(),
                rho: p.rho.into(),
            };
            let deviation = formula(normal, &q, k, years) * years.sqrt();
            if deviation.value() <= 0.0 {
                return (-1.0, 0.0);
            }
            let call = if normal {
                let away = q.forward - k;
                let d = away / deviation;
                let density = (d * d * -0.5).exp() / (2.0 * PI).sqrt();
                away * d.normal_cdf() + deviation * density
            } else {
                let d = (q.forward / k).ln() / deviation + deviation * 0.5;
                q.forward * d.normal_cdf() - k * (d - deviation).normal_cdf()
            };
            (call.second(), 1.0 + call.slopes()[0])
        };
        // The end of a range, between a strike inside and one outside.
        let end = |mut inside: f64, mut outside: f64| {
            for _ in 0..40 {
                let middle = 0.5 * (inside + outside);
                if at(middle).0 < 0.0 {
                    inside = middle;
                } else {
                    outside = middle;
                }
            }
            inside
        };
        let mut found = Vec::new();
        let mut open: Option<f64> = None;
        let mut last = None;
        let tiny = 1e-9 * p.forward.abs();
        let strikes = edges.iter().map(|&k| if floored { k.max(tiny) } else { k });
        for k in strikes {
            let bad = at(k).0 < 0.0;
            let from = match (open, last) {
                (None, Some(before)) if bad => Some(end(k, before)),
                (None, None) if bad => Some(k),
                (Some(from), Some(before)) if !bad => {
                    found.push((from, end(before, k)));
                    None
                }
                (from, _) => from,
            };
            (open, last) = (from, Some(k));
        }
        if let (Some(from), Some(to)) = (open, last) {
            found.push((from, to));
        }
        Ok(found
            .into_iter()
            .map(|(from, to)| NegativeProbability {
                from: from + base,
                to: to + base,
                probability: at(to).1 - at(from).1,
            })
            .filter(|n| n.probability < -1e-8)
            .collect())
    }

    /// What to add to shifted rates to have rates, and the parameters with a shifted forward.
    fn parameters(&self, kind: VolatilityKind, forward: f64) -> (f64, Parameters<f64>) {
        let base = self.floor(kind).unwrap_or(0.0);
        let p = Parameters {
            forward: forward - base,
            alpha: self.alpha,
            beta: self.beta,
            nu: self.nu,
            rho: self.rho,
        };
        (base, p)
    }

    pub(crate) fn section(
        &self,
        kind: VolatilityKind,
        forward: f64,
        years: f64,
    ) -> Result<Section> {
        self.check()?;
        self.check_kind(kind)?;
        if finite("time to expiry", years)? < 0.0 {
            return Err(Error::invalid(format!(
                "time to expiry must be zero or more, got {years}"
            )));
        }
        if !forward.is_finite() {
            return Err(Error::invalid(
                "the volatility of a SABR model needs the forward rate",
            ));
        }
        let p = self.parameters(kind, forward).1;
        if self.floor(kind).is_some() && p.forward <= 0.0 {
            return Err(outside(forward, self.shift));
        }
        let density = if self.method == SabrMethod::Grid && years > 0.0 {
            let p = Parameters {
                forward: Dual::variable(p.forward, 0),
                alpha: Dual::variable(p.alpha, 1),
                beta: Dual::variable(p.beta, 2),
                nu: Dual::variable(p.nu, 3),
                rho: Dual::variable(p.rho, 4),
            };
            Some(Density::new(&p, self.floor(kind).is_some(), years)?)
        } else {
            None
        };
        Ok(Section {
            model: *self,
            kind,
            forward,
            years,
            density,
        })
    }
}

impl Section {
    pub(crate) fn look(&self, strike: f64) -> Result<Found> {
        let (base, p) = self.model.parameters(self.kind, self.forward);
        let moved = strike - base;
        if self.model.floor(self.kind).is_some() && moved <= 0.0 {
            return Ok(Found {
                level: 0.0,
                by: [0.0; 6],
            });
        }
        if let Some(density) = &self.density {
            return self.imply(density, p.forward, moved);
        }
        let q = Parameters {
            forward: Dual::<6>::variable(p.forward, FORWARD),
            alpha: Dual::variable(p.alpha, ALPHA),
            beta: Dual::variable(p.beta, BETA),
            nu: Dual::variable(p.nu, NU),
            rho: Dual::variable(p.rho, RHO),
        };
        let normal = self.kind == VolatilityKind::Normal;
        let found = formula(normal, &q, Dual::variable(moved, STRIKE), self.years);
        if !(found.value() > 0.0 && found.value().is_finite()) {
            return Err(Error::OutOfRange(format!(
                "the SABR formula breaks down at a strike of {strike} after {} years, where it \
                 gives a volatility of {}; use the grid instead",
                self.years,
                found.value()
            )));
        }
        Ok(Found {
            level: found.value(),
            by: found.slopes(),
        })
    }

    /// The volatility that belongs to the value of an option on the grid.
    fn imply(&self, density: &Density<Dual<5>>, forward: f64, strike: f64) -> Result<Found> {
        // Options that are worth less say nothing about volatility. It stays the same from there.
        let least = 1e-9 * density.width();
        let far = density.option(strike).0.value() < least;
        let strike = if far {
            let (mut near, mut out) = (forward, strike);
            for _ in 0..60 {
                let middle = 0.5 * (near + out);
                if density.option(middle).0.value() < least {
                    out = middle;
                } else {
                    near = middle;
                }
            }
            near
        } else {
            strike
        };
        let (value, by_strike) = density.option(strike);
        let option = if strike >= forward {
            OptionKind::Call
        } else {
            OptionKind::Put
        };
        let (price, years) = (value.value(), self.years);
        // Rates are shifted already.
        let (level, kind) = match self.kind {
            VolatilityKind::Normal => (
                bachelier_volatility(option, price, forward, strike, years, 1.0)?,
                VolatilityKind::Normal,
            ),
            VolatilityKind::Lognormal { .. } => (
                black_volatility(option, price, forward, strike, years, 1.0)?,
                VolatilityKind::Lognormal { shift: 0.0 },
            ),
        };
        let root = years.sqrt();
        let s = kind.slopes(option, forward, strike, level * root)?;
        let vega = s.deviation * root;
        // Both formulas are homogeneous, or depend on the distance alone.
        let own_strike = match kind {
            VolatilityKind::Normal => -s.forward,
            VolatilityKind::Lognormal { .. } => (price - forward * s.forward) / strike,
        };
        let [by_forward, alpha, beta, nu, rho] = value.slopes();
        let by_strike = if far { 0.0 } else { by_strike - own_strike };
        let by = [by_forward - s.forward, by_strike, alpha, beta, nu, rho];
        Ok(Found {
            level,
            by: by.map(|x| x / vega),
        })
    }
}

/// How the parameters of several models lie in a list of quotes: three for each, and a last one
/// that is added to every volatility.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Family {
    model: Sabr,
}

impl Family {
    /// What models have in common, and their quotes.
    pub(crate) fn new(models: impl Iterator<Item = Sabr>) -> Result<(Self, Vec<f64>)> {
        let mut quotes = Vec::new();
        let mut common: Option<Sabr> = None;
        for model in models {
            model.check()?;
            let first = *common.get_or_insert(model);
            let same = |m: Sabr| (m.beta, m.shift, m.method);
            if same(first) != same(model) {
                return Err(Error::invalid(
                    "SABR models of one index must have the same beta, shift and method",
                ));
            }
            quotes.extend([model.alpha, model.nu, model.rho]);
        }
        quotes.push(0.0);
        let model = common.ok_or_else(|| Error::invalid("give at least one SABR model"))?;
        Ok((Self { model }, quotes))
    }

    pub(crate) fn check_kind(&self, kind: VolatilityKind) -> Result<()> {
        self.model.check_kind(kind)
    }

    /// Names of the quotes of the models at some places, which have names of their own.
    pub(crate) fn labels(places: impl Iterator<Item = String>) -> Vec<String> {
        let each = places.flat_map(|p| ["ALPHA", "NU", "RHO"].map(|name| format!("{p} {name}")));
        each.chain(["SHIFT".to_owned()]).collect()
    }

    fn model(&self, [alpha, nu, rho]: [f64; 3]) -> Sabr {
        Sabr {
            alpha,
            nu,
            rho,
            ..self.model
        }
    }

    pub(crate) fn models<'a>(&'a self, quotes: &'a [f64]) -> impl Iterator<Item = Sabr> + 'a {
        let (each, _) = quotes.as_chunks::<3>();
        each.iter().map(|&q| self.model(q))
    }

    pub(crate) fn check(&self, quotes: &[f64]) -> Result<()> {
        for model in self.models(quotes) {
            model.check()?;
        }
        finite("volatility shift", quotes[quotes.len() - 1]).map(|_| ())
    }

    /// The model with parameters between those of others.
    pub(crate) fn blend(&self, quotes: &[f64], shares: &[(usize, f64)]) -> Sabr {
        let mut blend = [0.0; 3];
        for &(place, share) in shares {
            for (i, x) in blend.iter_mut().enumerate() {
                *x += share * quotes[3 * place + i];
            }
        }
        self.model(blend)
    }

    /// The volatility of a blend of models.
    pub(crate) fn locate(
        &self,
        quotes: &[f64],
        kind: VolatilityKind,
        shares: &[(usize, f64)],
        (forward, strike, years): (f64, f64, f64),
    ) -> Result<Located> {
        let found = (self.blend(quotes, shares).section(kind, forward, years)?).look(strike)?;
        if found.level == 0.0 {
            return Ok(Located::default());
        }
        let last = quotes.len() - 1;
        let level = found.level + quotes[last];
        if level < 0.0 {
            return Err(Error::invalid(format!(
                "the shift of {} makes a volatility negative: {level}",
                quotes[last]
            )));
        }
        let mut all = vec![(last, 1.0)];
        for &(place, share) in shares {
            for (i, by) in [ALPHA, NU, RHO].into_iter().enumerate() {
                all.push((3 * place + i, share * found.by[by]));
            }
        }
        Ok(Located {
            level,
            shares: all,
            by_strike: found.by[STRIKE],
            by_forward: found.by[FORWARD],
        })
    }
}

/// The integral of a power of the rate from one rate to another, whose exponent is `rest - 1`, over
/// the first rate to the power of `rest`.
pub(crate) fn power_distance<T: Real>(from: T, to: T, rest: T) -> T {
    let log = (to / from).ln();
    log * growth(rest * log)
}
