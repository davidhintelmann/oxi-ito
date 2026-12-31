// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use oxi_ito::{Date, FitWeights, HestonCalibration};
use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDict};

use crate::volatility::{Heston, pairs};
use crate::{Market, invalid, raise, write_date};

/// Reads limits by name: one number fixes a parameter, and two are the ends of a range.
fn read_limits(
    mut calibration: HestonCalibration,
    limits: &Bound<'_, PyDict>,
) -> PyResult<HestonCalibration> {
    for (name, range) in limits {
        let name: String = name.extract()?;
        let (low, high) = match range.extract::<f64>() {
            Ok(fixed) => (fixed, fixed),
            Err(_) => range.extract().map_err(|_| {
                PyTypeError::new_err(format!(
                    "the limits of {name:?} must be a number or a pair of numbers"
                ))
            })?,
        };
        calibration = calibration.with_limits(&name, low, high).map_err(raise)?;
    }
    Ok(calibration)
}

/// Fits a model. See `Market.fit_heston`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn fit(
    market: &Market,
    py: Python<'_>,
    underlying: &str,
    jumps: bool,
    weights: Option<&Bound<'_, PyAny>>,
    limits: Option<&Bound<'_, PyDict>>,
    start: Option<&Heston>,
    strikes: Option<&Bound<'_, PyDict>>,
) -> PyResult<HestonFit> {
    let mut calibration = HestonCalibration::new();
    if jumps {
        calibration = calibration.with_jumps();
    }
    if let Some(limits) = limits {
        calibration = read_limits(calibration, limits)?;
    }
    if let Some(start) = start {
        calibration = calibration.with_start(start.0).map_err(raise)?;
    }
    if let Some(strikes) = strikes {
        calibration = calibration.with_strikes(&pairs::<Vec<f64>>(strikes)?);
    }
    if let Some(weights) = weights {
        let name: Option<String> = weights.extract().ok();
        let weights = match name.as_deref() {
            Some("equal") => FitWeights::Equal,
            Some("vega") => FitWeights::Vega,
            None if weights.is_callable() => {
                let quotes = py.detach(|| calibration.quotes(&market.0, underlying));
                let one = |(expiry, strike, _): (Date, f64, f64)| {
                    weights.call1((write_date(py, expiry)?, strike))?.extract()
                };
                let all: PyResult<Vec<f64>> = quotes.map_err(raise)?.into_iter().map(one).collect();
                FitWeights::Each(all?)
            }
            _ => {
                return Err(invalid(
                    "weights must be \"equal\", \"vega\" or a function of expiry and strike"
                        .to_owned(),
                ));
            }
        };
        calibration = calibration.with_weights(weights);
    }
    let found = py.detach(|| calibration.fit(&market.0, underlying));
    found.map(HestonFit).map_err(raise)
}

/// One volatility that a `Heston` model was fitted to.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct FittedQuote(oxi_ito::FittedQuote);

#[pymethods]
impl FittedQuote {
    /// The expiry date.
    #[getter]
    fn expiry<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.expiry)
    }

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
            "FittedQuote({}, strike={}, quoted={:.6}, fitted={:.6}, weight={:.3})",
            q.expiry, q.strike, q.quoted, q.fitted, q.weight
        )
    }
}

/// The `Heston` model that fits quoted volatilities best, and how well.
///
/// Look at more than the parameters: `error` and `quotes` say how well they fit, and
/// `uncertainty` and `correlations` how well the quotes determine them.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct HestonFit(oxi_ito::HestonFit);

impl HestonFit {
    fn by_name<'py>(&self, py: Python<'py>, values: &[f64]) -> PyResult<Bound<'py, PyDict>> {
        let dict = PyDict::new(py);
        for (label, value) in self.0.labels().iter().zip(values) {
            dict.set_item(label, value)?;
        }
        Ok(dict)
    }
}

#[pymethods]
impl HestonFit {
    /// The model that fits best.
    #[getter]
    fn model(&self) -> Heston {
        Heston(self.0.model())
    }

    /// The market with that model as the volatility of the underlying.
    #[getter]
    fn market(&self) -> Market {
        Market(self.0.market().clone())
    }

    /// Every volatility, as it was quoted and as the model has it.
    #[getter]
    fn quotes(&self) -> Vec<FittedQuote> {
        self.0.quotes().iter().copied().map(FittedQuote).collect()
    }

    /// The root of the average squared error of volatilities, with their weights: 0.001 is
    /// 0.1 percentage points.
    #[getter]
    fn error(&self) -> f64 {
        self.0.error()
    }

    /// The largest error of a volatility that counted.
    #[getter]
    fn largest_error(&self) -> f64 {
        self.0.largest_error()
    }

    /// How often all volatilities were computed, from all starts together.
    #[getter]
    fn evaluations(&self) -> usize {
        self.0.evaluations()
    }

    /// Whether no better parameters were found nearby. Otherwise the search gave up, and
    /// `start=fit.model` can continue it.
    #[getter]
    fn converged(&self) -> bool {
        self.0.has_converged()
    }

    /// Names of parameters that ended at one of their limits, without being fixed. Others
    /// might then fit better beyond it.
    #[getter]
    fn at_limits(&self) -> Vec<String> {
        let each = self.0.labels().iter().zip(self.0.at_limits());
        each.filter(|x| *x.1).map(|x| x.0.to_string()).collect()
    }

    /// Standard deviation of each parameter if quotes had independent errors with a standard
    /// deviation of `noise`, which is `error` unless given.
    ///
    /// Large values mean that quite different parameters fit the quotes about as well. They
    /// are infinite for parameters without any effect, and zero for those that are fixed or
    /// that a limit holds. They hold for small errors, around the result.
    #[pyo3(signature = (noise=None))]
    fn uncertainty<'py>(
        &self,
        py: Python<'py>,
        noise: Option<f64>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let noise = noise.unwrap_or(self.0.error());
        self.by_name(py, &self.0.uncertainty(noise))
    }

    /// Correlations of the parameters under such errors, by pairs of names. Close to 1 or
    /// -1, two of them can hardly be told apart: the quotes only determine a combination.
    #[getter]
    fn correlations<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let (all, labels) = (self.0.correlations(), self.0.labels());
        let dict = PyDict::new(py);
        for (i, row) in all.iter().enumerate() {
            for (j, value) in row.iter().enumerate().skip(i + 1) {
                dict.set_item((labels[i], labels[j]), value)?;
            }
        }
        Ok(dict)
    }

    fn __repr__(&self) -> String {
        format!(
            "HestonFit(model={}, error={:.6}, converged={})",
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
