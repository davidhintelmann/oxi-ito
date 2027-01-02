// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! SABR models and their calibration.

use oxi_ito::{FitWeights, SabrCalibration, SabrMethod, VolatilityKind};
use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyMapping};

use crate::rate_options::read_kind;
use crate::{Market, invalid, raise, read};

fn method(grid: bool) -> SabrMethod {
    if grid {
        SabrMethod::Grid
    } else {
        SabrMethod::Formula
    }
}

/// What volatilities measure. The shift of lognormal ones is that of the model.
pub(crate) fn kind_of(kind: &str, shift: f64) -> PyResult<VolatilityKind> {
    read_kind(kind, if kind == "normal" { 0.0 } else { shift })
}

/// The SABR model: a rate whose volatility is random too.
///
/// A rate F moves by sigma (F + shift)^beta per unit of its random driver. Volatility sigma starts
/// at `alpha`, and moves by `nu` sigma per unit of a driver of its own, whose correlation with the
/// first is `rho`. `beta`, from 0 to 1, is usually chosen and not fitted.
///
/// Rates cannot fall below `-shift`. With a `beta` of 0 and normal volatilities they have no lower
/// limit, and the shift has no effect.
///
/// Volatilities come from the formulas of Hagan and others. They can imply negative probabilities
/// at low strikes, and lose accuracy over long times. If `grid` is true, they come from the
/// distribution of the rate on a grid instead, which has no negative probabilities and takes about
/// a millisecond for each rate.
#[pyclass(frozen, eq, module = "oxi_ito", from_py_object)]
#[derive(Clone, PartialEq)]
pub(crate) struct Sabr(pub(crate) oxi_ito::Sabr);

#[pymethods]
impl Sabr {
    #[new]
    #[pyo3(signature = (*, alpha, beta, nu, rho, shift=0.0, grid=false))]
    fn new(alpha: f64, beta: f64, nu: f64, rho: f64, shift: f64, grid: bool) -> PyResult<Self> {
        let model = oxi_ito::Sabr::new(alpha, beta, nu, rho).and_then(|m| m.with_shift(shift));
        Ok(Self(model.map_err(raise)?.with_method(method(grid))))
    }

    /// The model with the `alpha` at which an option at the money has this volatility.
    ///
    /// `years` is the time to expiry. `kind` is "normal" or "lognormal".
    #[staticmethod]
    #[pyo3(signature = (volatility, *, forward, years, beta, nu, rho, shift=0.0, kind="normal",
        grid=false))]
    #[allow(clippy::too_many_arguments)]
    fn from_at_the_money(
        volatility: f64,
        forward: f64,
        years: f64,
        beta: f64,
        nu: f64,
        rho: f64,
        shift: f64,
        kind: &str,
        grid: bool,
    ) -> PyResult<Self> {
        let model = Self::new(1.0, beta, nu, rho, shift, grid)?.0;
        let kind = kind_of(kind, shift)?;
        let model = model.with_at_the_money(kind, forward, years, volatility);
        model.map(Self).map_err(raise)
    }

    /// Level of volatility. Its size depends on `beta`.
    #[getter]
    fn alpha(&self) -> f64 {
        self.0.alpha
    }

    /// Power of the rate, from 0 to 1.
    #[getter]
    fn beta(&self) -> f64 {
        self.0.beta
    }

    /// Volatility of volatility, which bends the smile.
    #[getter]
    fn nu(&self) -> f64 {
        self.0.nu
    }

    /// Correlation of the rate and its volatility, which tilts the smile.
    #[getter]
    fn rho(&self) -> f64 {
        self.0.rho
    }

    /// Rates cannot fall below minus this number.
    #[getter]
    fn shift(&self) -> f64 {
        self.0.shift
    }

    /// Whether volatilities are computed on a grid.
    #[getter]
    fn grid(&self) -> bool {
        self.0.method == SabrMethod::Grid
    }

    /// The volatility for a strike, `years` before expiry.
    ///
    /// `kind` is "normal" or "lognormal". Lognormal volatilities have the shift of the model.
    /// At or below the lowest possible rate the volatility is zero.
    #[pyo3(signature = (forward, strike, years, *, kind="normal"))]
    fn volatility(
        &self,
        py: Python<'_>,
        forward: f64,
        strike: f64,
        years: f64,
        kind: &str,
    ) -> PyResult<f64> {
        let kind = kind_of(kind, self.0.shift)?;
        py.detach(|| self.0.volatility(kind, forward, strike, years))
            .map_err(raise)
    }

    /// Volatilities for several strikes. On a grid this takes hardly longer than one.
    #[pyo3(signature = (forward, strikes, years, *, kind="normal"))]
    fn smile(
        &self,
        py: Python<'_>,
        forward: f64,
        strikes: Vec<f64>,
        years: f64,
        kind: &str,
    ) -> PyResult<Vec<f64>> {
        let kind = kind_of(kind, self.0.shift)?;
        py.detach(|| self.0.smile(kind, forward, &strikes, years))
            .map_err(raise)
    }

    /// Ranges of strikes in which the volatilities imply that the rate ends with a probability
    /// below zero, which allows arbitrage: lowest strike, highest strike and that probability.
    ///
    /// The formulas have such ranges at low strikes, when rates are low or expiries long. A
    /// narrow one just above the lowest possible rate is usual, and matters only for strikes near it.
    /// The grid has none.
    #[pyo3(signature = (forward, years, *, kind="normal"))]
    fn negative_probabilities(
        &self,
        forward: f64,
        years: f64,
        kind: &str,
    ) -> PyResult<Vec<(f64, f64, f64)>> {
        let kind = kind_of(kind, self.0.shift)?;
        let found = self.0.negative_probabilities(kind, forward, years);
        let found = found.map_err(raise)?.into_iter();
        Ok(found.map(|n| (n.from, n.to, n.probability)).collect())
    }

    fn __repr__(&self) -> String {
        let m = &self.0;
        format!(
            "Sabr(alpha={}, beta={}, nu={}, rho={}, shift={}, grid={})",
            m.alpha,
            m.beta,
            m.nu,
            m.rho,
            m.shift,
            if self.grid() { "True" } else { "False" }
        )
    }
}

pub(crate) fn read_weights(weights: Option<&Bound<'_, PyAny>>) -> PyResult<FitWeights> {
    let Some(weights) = weights else {
        return Ok(FitWeights::Equal);
    };
    match weights.extract::<String>().ok().as_deref() {
        Some("equal") => Ok(FitWeights::Equal),
        Some("vega") => Ok(FitWeights::Vega),
        None => Ok(FitWeights::Each(weights.extract().map_err(|_| {
            PyTypeError::new_err("weights must be \"equal\", \"vega\" or a list of numbers")
        })?)),
        Some(other) => Err(invalid(format!(
            "weights must be \"equal\", \"vega\" or a list of numbers, got {other:?}"
        ))),
    }
}

/// Fit a `Sabr` model to one smile.
///
/// `volatilities` is a dictionary by strike, for a rate with this `forward`, `years` before expiry.
/// `kind` is "normal" or "lognormal". `beta`, `shift` and `grid` work as in `Sabr`, and the other
/// parameters are fitted, which needs at least three quotes. If `free_beta` is true, `beta` is
/// fitted too, although different values often fit about as well.
///
/// If `exact_at_the_money` is true, the model returns the quote at the forward rate exactly.
/// `weights` says how much each quote counts: "equal", "vega" for errors that count about as they
/// change prices, or a list of numbers, where zero leaves a quote out.
///
/// ```python
/// smile = {0.01: 0.0079, 0.02: 0.0074, 0.03: 0.0075, 0.04: 0.0081}
/// fit = oi.fit_sabr(smile, forward=0.025, years=5, beta=0.5, shift=0.03)
/// fit.model, fit.largest_error
/// ```
#[pyfunction]
#[pyo3(signature = (volatilities, *, forward, years, beta=0.5, shift=0.0, kind="normal",
    free_beta=false, exact_at_the_money=false, weights=None, grid=false))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn fit_sabr(
    py: Python<'_>,
    volatilities: &Bound<'_, PyMapping>,
    forward: f64,
    years: f64,
    beta: f64,
    shift: f64,
    kind: &str,
    free_beta: bool,
    exact_at_the_money: bool,
    weights: Option<&Bound<'_, PyAny>>,
    grid: bool,
) -> PyResult<SabrFit> {
    let quotes: Vec<(f64, f64)> = volatilities.items()?.extract()?;
    let kind = kind_of(kind, shift)?;
    let mut calibration = calibration(beta, shift, exact_at_the_money, weights, grid)?;
    if free_beta {
        calibration = calibration.with_free_beta();
    }
    let found = py.detach(|| calibration.fit(kind, forward, years, &quotes));
    found.map(SabrFit).map_err(raise)
}

fn calibration(
    beta: f64,
    shift: f64,
    exact: bool,
    weights: Option<&Bound<'_, PyAny>>,
    grid: bool,
) -> PyResult<SabrCalibration> {
    let calibration = SabrCalibration::new(beta)
        .with_shift(shift)
        .with_method(method(grid))
        .with_weights(read_weights(weights)?);
    Ok(if exact {
        calibration.with_exact_at_the_money()
    } else {
        calibration
    })
}

/// What fits for caps and for swaptions have in common.
pub(crate) struct Terms<'a, 'py> {
    pub(crate) beta: f64,
    pub(crate) shift: Option<f64>,
    pub(crate) exact: bool,
    pub(crate) weights: Option<&'a Bound<'py, PyAny>>,
    pub(crate) grid: bool,
}

impl Terms<'_, '_> {
    fn calibration(&self, kind: VolatilityKind) -> PyResult<SabrCalibration> {
        let own = match kind {
            VolatilityKind::Lognormal { shift } => shift,
            _ => 0.0,
        };
        let shift = self.shift.unwrap_or(own);
        calibration(self.beta, shift, self.exact, self.weights, self.grid)
    }
}

pub(crate) fn fit_caps(
    market: &Market,
    py: Python<'_>,
    index: &str,
    terms: &Terms<'_, '_>,
    period: Option<&str>,
) -> PyResult<SabrMarketFit> {
    let index: oxi_ito::RateIndex = index.parse().map_err(raise)?;
    let surface = py.detach(|| market.0.caplet_volatility_surface(index));
    let calibration = terms.calibration(surface.map_err(raise)?.kind())?;
    let period = period.map(read).transpose()?;
    let found = py.detach(|| calibration.fit_caplets(&market.0, index, period));
    found.map(SabrMarketFit).map_err(raise)
}

pub(crate) fn fit_swaptions(
    market: &Market,
    py: Python<'_>,
    index: &str,
    terms: &Terms<'_, '_>,
    discount_curve: Option<&str>,
) -> PyResult<SabrMarketFit> {
    let index: oxi_ito::RateIndex = index.parse().map_err(raise)?;
    let surface = market.0.swaption_volatility_surface(index);
    let calibration = terms.calibration(surface.map_err(raise)?.kind())?;
    let found = py.detach(|| calibration.fit_swaptions(&market.0, index, discount_curve));
    found.map(SabrMarketFit).map_err(raise)
}

/// One volatility that a `Sabr` model was fitted to.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct FittedStrike(oxi_ito::FittedStrike);

#[pymethods]
impl FittedStrike {
    /// The strike.
    #[getter]
    fn strike(&self) -> f64 {
        self.0.strike
    }

    /// The volatility in the market.
    #[getter]
    fn quoted(&self) -> f64 {
        self.0.quoted
    }

    /// The volatility of the model.
    #[getter]
    fn fitted(&self) -> f64 {
        self.0.fitted
    }

    /// How much the quote counted. Weights are one on average.
    #[getter]
    fn weight(&self) -> f64 {
        self.0.weight
    }

    fn __repr__(&self) -> String {
        let q = &self.0;
        format!(
            "FittedStrike(strike={}, quoted={:.6}, fitted={:.6}, weight={:.3})",
            q.strike, q.quoted, q.fitted, q.weight
        )
    }
}

/// The `Sabr` model that fits one smile best, and how well.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct SabrFit(oxi_ito::SabrFit);

#[pymethods]
impl SabrFit {
    /// The model that fits best.
    #[getter]
    fn model(&self) -> Sabr {
        Sabr(self.0.model())
    }

    /// The forward rate.
    #[getter]
    fn forward(&self) -> f64 {
        self.0.forward()
    }

    /// Time to expiry in years.
    #[getter]
    fn years(&self) -> f64 {
        self.0.years()
    }

    /// Every volatility, as it was quoted and as the model has it.
    #[getter]
    fn quotes(&self) -> Vec<FittedStrike> {
        self.0.quotes().iter().copied().map(FittedStrike).collect()
    }

    /// The root of the average squared error of volatilities, with their weights: 0.0001 is one
    /// basis point of a normal volatility.
    #[getter]
    fn error(&self) -> f64 {
        self.0.error()
    }

    /// The largest error of a volatility that counted.
    #[getter]
    fn largest_error(&self) -> f64 {
        self.0.largest_error()
    }

    /// Strikes at which the model implies negative probabilities, as in
    /// `Sabr.negative_probabilities`.
    #[getter]
    fn negative_probabilities(&self) -> Vec<(f64, f64, f64)> {
        let found = self.0.negative_probabilities().iter();
        found.map(|n| (n.from, n.to, n.probability)).collect()
    }

    /// Whether no better parameters were found nearby.
    #[getter]
    fn converged(&self) -> bool {
        self.0.has_converged()
    }

    /// Names of parameters that ended at one of their limits.
    #[getter]
    fn at_limits(&self) -> Vec<String> {
        let each = self.0.labels().iter().zip(self.0.at_limits());
        each.filter(|x| *x.1).map(|x| x.0.to_string()).collect()
    }

    /// Standard deviation of each parameter if quotes had independent errors with a standard
    /// deviation of `noise`, which is `error` unless given.
    ///
    /// Large values mean that quite different parameters fit the quotes about as well. They are
    /// infinite for parameters without any effect, and zero for those that are fixed or that a
    /// limit holds, and for alpha if it follows from the quote at the money.
    #[pyo3(signature = (noise=None))]
    fn uncertainty<'py>(
        &self,
        py: Python<'py>,
        noise: Option<f64>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let spread = self.0.uncertainty(noise.unwrap_or(self.0.error()));
        let dict = PyDict::new(py);
        for (label, value) in self.0.labels().iter().zip(spread) {
            dict.set_item(label, value)?;
        }
        Ok(dict)
    }

    fn __repr__(&self) -> String {
        format!(
            "SabrFit(model={}, error={:.6}, converged={})",
            self.model().__repr__(),
            self.0.error(),
            if self.0.has_converged() {
                "True"
            } else {
                "False"
            }
        )
    }
}

/// `Sabr` models that fit all smiles of an index, and how well.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct SabrMarketFit(oxi_ito::SabrMarketFit);

#[pymethods]
impl SabrMarketFit {
    /// The market with the models in place of the volatilities they were fitted to.
    #[getter]
    fn market(&self) -> Market {
        Market(self.0.market().clone())
    }

    /// The fit of each smile, by date for caps, and by expiry and length such as "5Y 10Y" for
    /// swaptions.
    #[getter]
    fn smiles<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let dict = PyDict::new(py);
        for (label, fit) in self.0.smiles() {
            dict.set_item(label, Bound::new(py, SabrFit(fit.clone()))?)?;
        }
        Ok(dict)
    }

    /// The largest error of any volatility that counted.
    #[getter]
    fn largest_error(&self) -> f64 {
        self.0.largest_error()
    }

    fn __repr__(&self) -> String {
        format!(
            "SabrMarketFit({} smiles, largest_error={:.6})",
            self.0.smiles().len(),
            self.0.largest_error()
        )
    }
}
