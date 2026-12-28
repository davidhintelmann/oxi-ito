// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Options.

use numpy::{IntoPyArray, PyArrayDyn, PyArrayMethods, PyReadonlyArrayDyn};
use oxi_ito::{Error, OptionKind};
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDict, PyFloat, PyTuple};

use crate::volatility::read_convention;
use crate::{Market, label_slopes, labelled, raise, read_date, write_date};

pub(crate) fn read_kind(kind: &str) -> PyResult<OptionKind> {
    kind.parse().map_err(raise)
}

/// An option that can be exercised only on its expiry date.
///
/// It holds no market data. The market needs an underlying of this name with a
/// volatility: see `Market.with_underlying` and `Market.with_fx`. On a currency
/// pair, the strike and value are in the quote currency and the quantity in the base
/// currency, and the option settles on the spot date of its expiry.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct EuropeanOption(pub(crate) oxi_ito::EuropeanOption);

#[pymethods]
impl EuropeanOption {
    /// Create an option.
    ///
    /// `kind` is "call" or "put". `quantity` counts units of the underlying, and is
    /// negative for options sold. The option is discounted on the curve on which
    /// the underlying grows unless `discount_curve` names another, such as that of
    /// the collateral.
    #[new]
    #[pyo3(signature = (underlying, kind, *, strike, expiry, quantity=1.0, discount_curve=None))]
    fn new(
        underlying: &str,
        kind: &str,
        strike: f64,
        expiry: &Bound<'_, PyDate>,
        quantity: f64,
        discount_curve: Option<String>,
    ) -> PyResult<Self> {
        let kind = read_kind(kind)?;
        let option = oxi_ito::EuropeanOption::new(underlying, kind, strike, read_date(expiry)?)
            .and_then(|o| o.with_quantity(quantity))
            .map_err(raise)?;
        Ok(Self(match discount_curve {
            Some(name) => option.with_discount_curve(name),
            None => option,
        }))
    }

    /// Name of the underlying.
    #[getter]
    fn underlying(&self) -> &str {
        self.0.underlying()
    }

    /// "call" or "put".
    #[getter]
    fn kind(&self) -> String {
        self.0.kind().to_string()
    }

    /// The strike.
    #[getter]
    fn strike(&self) -> f64 {
        self.0.strike()
    }

    /// The expiry date.
    #[getter]
    fn expiry<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.expiry())
    }

    /// Number of units of the underlying.
    #[getter]
    fn quantity(&self) -> f64 {
        self.0.quantity()
    }

    /// Value the option in a market, by the Black-Scholes formula.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<OptionValue> {
        let value = py.detach(|| self.0.price(&market.0));
        value.map(OptionValue).map_err(raise)
    }

    /// The volatility at which one option, bought, is worth `price`.
    ///
    /// Time to expiry is measured as the market's volatility for the underlying
    /// measures it, or in ACT/365F if it has none.
    fn implied_volatility(&self, py: Python<'_>, market: &Market, price: f64) -> PyResult<f64> {
        py.detach(|| self.0.implied_volatility(&market.0, price))
            .map_err(raise)
    }

    /// Exact derivative of the NPV with respect to each quote of a curve.
    ///
    /// Values are per unit of quote; multiply by 1e-4 for one basis point of rate.
    /// `curve` can be the one on which the underlying grows, its dividend curve or
    /// the discount curve.
    fn quote_sensitivities<'py>(
        &self,
        py: Python<'py>,
        market: &Market,
        curve: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let slopes = py.detach(|| self.0.quote_sensitivities(&market.0, curve));
        label_slopes(py, market, curve, slopes.map_err(raise)?)
    }

    /// Exact derivative of the NPV with respect to each volatility quote.
    ///
    /// Values are per unit of quote; multiply by 0.01 for one percentage point.
    /// Labels are those of `Market.volatility_quotes`.
    fn volatility_sensitivities<'py>(
        &self,
        py: Python<'py>,
        market: &Market,
    ) -> PyResult<Bound<'py, PyDict>> {
        let slopes = py.detach(|| self.0.volatility_sensitivities(&market.0));
        let slopes = slopes.map_err(raise)?;
        let surface = market.0.volatility_surface(self.0.underlying());
        let labels = surface.map_err(raise)?.quotes().into_iter().map(|q| q.0);
        labelled(py, labels.zip(slopes).collect())
    }

    /// The delta of one option bought, measured as volatility quotes measure it.
    ///
    /// `convention` is "spot", "forward", "spot_premium_adjusted" or
    /// "forward_premium_adjusted". Without it, a currency pair uses its own.
    #[pyo3(signature = (market, convention=None))]
    fn quoted_delta(
        &self,
        py: Python<'_>,
        market: &Market,
        convention: Option<&str>,
    ) -> PyResult<f64> {
        let (name, expiry) = (self.0.underlying(), self.0.expiry());
        let convention = read_convention(market, name, expiry, convention)?;
        py.detach(|| self.0.quoted_delta(&market.0, convention))
            .map_err(raise)
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        format!(
            "EuropeanOption({} {}, strike={}, expiry={}, quantity={})",
            o.underlying(),
            o.kind(),
            o.strike(),
            o.expiry(),
            o.quantity(),
        )
    }
}

/// The value of an option and its Greeks, for the whole quantity.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct OptionValue(oxi_ito::OptionValue);

#[pymethods]
impl OptionValue {
    /// Net present value.
    #[getter]
    fn npv(&self) -> f64 {
        self.0.npv
    }

    /// Change in value per unit of spot price.
    #[getter]
    fn delta(&self) -> f64 {
        self.0.delta
    }

    /// Change in delta per unit of spot price.
    #[getter]
    fn gamma(&self) -> f64 {
        self.0.gamma
    }

    /// Change in value per unit of volatility. Multiply by 0.01 for one percentage
    /// point.
    #[getter]
    fn vega(&self) -> f64 {
        self.0.vega
    }

    /// Change in value per year that passes, if nothing else changes. Divide by 365
    /// for one day.
    #[getter]
    fn theta(&self) -> f64 {
        self.0.theta
    }

    /// Change in value per unit of interest rate, moving the curve on which the
    /// underlying grows and the discount curve together.
    #[getter]
    fn rho(&self) -> f64 {
        self.0.rho
    }

    /// Change in value per unit of dividend yield, or of the dividend curve's rate.
    #[getter]
    fn dividend_rho(&self) -> f64 {
        self.0.dividend_rho
    }

    fn __repr__(&self) -> String {
        let v = &self.0;
        format!(
            "OptionValue(npv={}, delta={}, gamma={}, vega={}, theta={})",
            v.npv, v.delta, v.gamma, v.vega, v.theta
        )
    }
}

/// Applies `f` to each element of five arrays of numbers and one of kinds, after
/// matching their shapes.
fn each<'py>(
    py: Python<'py>,
    kind: &Bound<'py, PyAny>,
    numbers: [&Bound<'py, PyAny>; 5],
    f: impl Fn(OptionKind, [f64; 5]) -> oxi_ito::Result<f64> + Sync,
) -> PyResult<Bound<'py, PyAny>> {
    let numpy = py.import("numpy")?;
    // A single kind needs no array.
    let single = kind.extract::<String>().ok();
    let single = single.map(|k| read_kind(&k)).transpose()?;
    let first = match single {
        Some(_) => PyFloat::new(py, 0.0).into_any(),
        None => numpy.call_method1("asarray", (kind, "str"))?,
    };
    let mut inputs = vec![first];
    for x in numbers {
        inputs.push(numpy.call_method1("asarray", (x, "float64"))?);
    }
    let inputs = numpy.call_method1("broadcast_arrays", PyTuple::new(py, inputs)?)?;
    let kinds = match single {
        Some(_) => Vec::new(),
        None => {
            let texts: Vec<String> = inputs
                .get_item(0)?
                .call_method0("ravel")?
                .call_method0("tolist")?
                .extract()?;
            texts
                .iter()
                .map(|k| read_kind(k))
                .collect::<PyResult<Vec<_>>>()?
        }
    };
    let mut arrays: Vec<PyReadonlyArrayDyn<'py, f64>> = Vec::with_capacity(5);
    for i in 1..6 {
        arrays.push(inputs.get_item(i)?.extract()?);
    }
    let views: Vec<_> = arrays.iter().map(|a| a.as_array()).collect();
    let shape = views[0].raw_dim();
    let kinds = single.map_or(kinds, |kind| vec![kind; views[0].len()]);
    let values = py.detach(|| {
        let mut columns: Vec<_> = views.iter().map(|v| v.iter()).collect();
        let mut values = Vec::with_capacity(kinds.len());
        for &kind in &kinds {
            let mut x = [0.0; 5];
            for (x, column) in x.iter_mut().zip(&mut columns) {
                *x = column.next().copied().unwrap_or(f64::NAN);
            }
            values.push(f(kind, x)?);
        }
        Ok(values)
    });
    let values = values.map_err(raise)?.into_pyarray(py);
    let shaped: Bound<'py, PyArrayDyn<f64>> = values.reshape(shape)?;
    // As NumPy's own functions do, return a number for numbers.
    shaped.get_item(PyTuple::empty(py))
}

/// Price European options on a forward, by Black's formula.
///
/// Every argument can be one value or an array; shapes are matched as NumPy does.
/// `kind` is "call" or "put", `volatility` is per square root of a year, `years`
/// the time to expiry and `discount` the discount factor to payment. Returns a
/// number if every argument is one, and an array otherwise.
#[pyfunction]
#[pyo3(signature = (kind, forward, strike, volatility, years, discount=None))]
pub(crate) fn black_price<'py>(
    py: Python<'py>,
    kind: &Bound<'py, PyAny>,
    forward: &Bound<'py, PyAny>,
    strike: &Bound<'py, PyAny>,
    volatility: &Bound<'py, PyAny>,
    years: &Bound<'py, PyAny>,
    discount: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let one = PyFloat::new(py, 1.0).into_any();
    let numbers = [forward, strike, volatility, years, discount.unwrap_or(&one)];
    each(py, kind, numbers, |kind, [f, k, v, t, d]| {
        oxi_ito::black_price(kind, f, k, v, t, d)
    })
}

/// Find the volatilities at which `black_price` gives these prices.
///
/// Arguments work as in `black_price`. The result is NaN where the price is, and
/// where no volatility gives the price because it is below the intrinsic value or
/// above what the option can be worth. It is zero where the price equals the
/// intrinsic value.
#[pyfunction]
#[pyo3(signature = (kind, price, forward, strike, years, discount=None))]
pub(crate) fn black_volatility<'py>(
    py: Python<'py>,
    kind: &Bound<'py, PyAny>,
    price: &Bound<'py, PyAny>,
    forward: &Bound<'py, PyAny>,
    strike: &Bound<'py, PyAny>,
    years: &Bound<'py, PyAny>,
    discount: Option<&Bound<'py, PyAny>>,
) -> PyResult<Bound<'py, PyAny>> {
    let one = PyFloat::new(py, 1.0).into_any();
    let numbers = [price, forward, strike, years, discount.unwrap_or(&one)];
    each(py, kind, numbers, |kind, [p, f, k, t, d]| {
        if p.is_nan() {
            return Ok(p);
        }
        match oxi_ito::black_volatility(kind, p, f, k, t, d) {
            Err(Error::ImpossiblePrice(_)) => Ok(f64::NAN),
            other => other,
        }
    })
}
