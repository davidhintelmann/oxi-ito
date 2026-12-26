// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Python bindings. Every class is frozen, and anything that may solve a curve
//! or price an instrument releases the GIL.

use numpy::datetime::{Datetime, units::Days};
use numpy::{IntoPyArray, PyArray1, PyArrayLike2, PyArrayMethods};
use oxi_ito::{
    CurveInput, Date, DayCount, DiscountCurve, Error, OisCurve, OvernightIndex, Side, Tenor,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDate, PyDict, PyType};

/// Raises the matching class from `oxi_ito._exceptions`.
fn raise(error: Error) -> PyErr {
    let name = match error {
        Error::InvalidInput(_) => "InvalidInputError",
        Error::MissingCurve(_) | Error::MissingQuote { .. } | Error::MissingFixing { .. } => {
            "MissingDataError"
        }
        Error::OutOfRange(_) => "OutOfRangeError",
        Error::NoConvergence(_) => "ConvergenceError",
        Error::Unsupported(_) => "UnsupportedError",
        _ => "OxiItoError",
    };
    let message = error.to_string();
    Python::attach(|py| {
        static MODULE: PyOnceLock<Py<PyModule>> = PyOnceLock::new();
        let class = MODULE
            .get_or_try_init(py, || py.import("oxi_ito._exceptions").map(Bound::unbind))
            .and_then(|m| m.bind(py).getattr(name))
            .and_then(|c| Ok(c.cast_into::<PyType>()?));
        match class {
            Ok(class) => PyErr::from_type(class, message),
            Err(e) => e,
        }
    })
}

fn invalid(text: String) -> PyErr {
    raise(Error::InvalidInput(text))
}

fn read_date(date: &Bound<'_, PyDate>) -> PyResult<Date> {
    // Attributes work under the stable ABI, where the C date macros do not.
    let part = |name| date.getattr(name);
    Date::new(
        part("year")?.extract()?,
        part("month")?.extract()?,
        part("day")?.extract()?,
    )
    .map_err(|e| raise(e.into()))
}

fn write_date(py: Python<'_>, date: Date) -> PyResult<Bound<'_, PyDate>> {
    let (year, month, day) = date.ymd();
    PyDate::new(py, year, month as u8, day as u8)
}

fn read_index(name: &str) -> PyResult<OvernightIndex> {
    name.parse().map_err(raise)
}

fn read_day_count(name: &str) -> PyResult<DayCount> {
    match name.to_ascii_uppercase().as_str() {
        "ACT/360" => Ok(DayCount::Actual360),
        "ACT/365F" => Ok(DayCount::Actual365Fixed),
        _ => Err(invalid(format!(
            "unknown day count {name:?}; use \"ACT/360\" or \"ACT/365F\""
        ))),
    }
}

/// Python bindings for oxi-ito.
#[pymodule]
mod _native {
    #[pymodule_export]
    use super::{Market, OvernightSwap, SwapValue, price_many, scenarios};

    #[pymodule_export]
    #[allow(non_upper_case_globals)]
    const __version__: &str = env!("CARGO_PKG_VERSION");
}

/// An immutable snapshot of the evaluation date, curves and fixings.
///
/// Methods starting with `with_` return a new market and leave this one as it
/// was. Curves are solved the first time they are needed, and curves whose
/// inputs did not change are shared between markets.
#[pyclass(frozen, module = "oxi_ito")]
struct Market(oxi_ito::Market);

#[pymethods]
impl Market {
    /// Create an empty market for an evaluation date.
    #[new]
    fn new(as_of: &Bound<'_, PyDate>) -> PyResult<Self> {
        Ok(Self(oxi_ito::Market::new(read_date(as_of)?)))
    }

    /// The evaluation date.
    #[getter]
    fn as_of<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.as_of())
    }

    /// Names of the curves, in alphabetical order.
    #[getter]
    fn curve_names(&self) -> Vec<String> {
        self.0.curve_names().map(str::to_owned).collect()
    }

    /// Add a curve with one continuously compounded rate.
    ///
    /// The curve starts on `reference`, or on the evaluation date if omitted.
    /// `day_count` is "ACT/360" or "ACT/365F".
    #[pyo3(signature = (name, rate, *, reference=None, day_count="ACT/365F"))]
    fn with_flat_curve(
        &self,
        name: &str,
        rate: f64,
        reference: Option<&Bound<'_, PyDate>>,
        day_count: &str,
    ) -> PyResult<Self> {
        let start = reference.map_or(Ok(self.0.as_of()), read_date)?;
        let curve = DiscountCurve::flat(start, rate, read_day_count(day_count)?);
        Ok(Self(self.0.with_curve(name, curve.map_err(raise)?)))
    }

    /// Add an overnight index's curve, solved from quoted rates.
    ///
    /// Labels are "ON", "TN" or a swap tenor such as "10Y". The curve is named
    /// after the index. `payment_lag` is that of the quoted swaps, in business
    /// days.
    #[pyo3(signature = (index, quotes, *, payment_lag=0))]
    fn with_ois_curve(
        &self,
        index: &str,
        quotes: &Bound<'_, PyDict>,
        payment_lag: i32,
    ) -> PyResult<Self> {
        let index = read_index(index)?;
        let mut inputs = Vec::with_capacity(quotes.len());
        let mut rates = Vec::with_capacity(quotes.len());
        for (label, rate) in quotes {
            let label: String = label.extract()?;
            inputs.push(label.parse::<CurveInput>().map_err(raise)?);
            rates.push(rate.extract()?);
        }
        OisCurve::new(index, inputs)
            .and_then(|spec| spec.with_payment_lag(payment_lag))
            .and_then(|spec| self.0.with_quoted_curve(index.name(), spec, rates))
            .map(Self)
            .map_err(raise)
    }

    /// Change one quote.
    fn with_quote(&self, curve: &str, label: &str, rate: f64) -> PyResult<Self> {
        self.0
            .with_quote(curve, label, rate)
            .map(Self)
            .map_err(raise)
    }

    /// Change every quote of a curve. Rates follow the order of `quotes(curve)`.
    fn with_quotes(&self, curve: &str, rates: Vec<f64>) -> PyResult<Self> {
        self.0.with_quotes(curve, rates).map(Self).map_err(raise)
    }

    /// Add published rates of an index, by date.
    fn with_fixings(&self, index: &str, rates: &Bound<'_, PyDict>) -> PyResult<Self> {
        let rates = rates
            .iter()
            .map(|(date, rate)| Ok((read_date(date.cast::<PyDate>()?)?, rate.extract()?)))
            .collect::<PyResult<Vec<_>>>()?;
        let index = read_index(index)?;
        self.0.with_fixings(index, &rates).map(Self).map_err(raise)
    }

    /// Quotes of a curve, by label, in the order they were given.
    fn quotes<'py>(&self, py: Python<'py>, curve: &str) -> PyResult<Bound<'py, PyDict>> {
        labelled(py, self.0.quotes(curve).map_err(raise)?)
    }

    /// Discount factor of a curve on one date.
    fn discount(&self, py: Python<'_>, curve: &str, date: &Bound<'_, PyDate>) -> PyResult<f64> {
        let date = read_date(date)?;
        py.detach(|| self.0.curve(curve)?.discount(date))
            .map_err(raise)
    }

    /// Discount factors on many dates.
    ///
    /// Accepts anything NumPy can turn into a datetime64 array, including a
    /// pandas DatetimeIndex. Times of day are dropped.
    fn discounts<'py>(
        &self,
        py: Python<'py>,
        curve: &str,
        dates: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyArray1<f64>>> {
        let array = py
            .import("numpy")?
            .call_method1("asarray", (dates, "datetime64[D]"))?
            .cast_into::<PyArray1<Datetime<Days>>>()?;
        let days: Vec<i64> = array
            .readonly()
            .as_array()
            .iter()
            .map(|&d| d.into())
            .collect();
        let values = py.detach(|| {
            let curve = self.0.curve(curve)?;
            let one = |&d: &i64| curve.discount(Date::from_unix_days(d)?);
            days.iter().map(one).collect::<oxi_ito::Result<Vec<f64>>>()
        });
        Ok(values.map_err(raise)?.into_pyarray(py))
    }

    fn __repr__(&self) -> String {
        let names: Vec<&str> = self.0.curve_names().collect();
        format!("Market(as_of={}, curves={names:?})", self.0.as_of())
    }
}

fn labelled(py: Python<'_>, items: Vec<(String, f64)>) -> PyResult<Bound<'_, PyDict>> {
    let dict = PyDict::new(py);
    for (label, value) in items {
        dict.set_item(label, value)?;
    }
    Ok(dict)
}

/// An overnight indexed swap: a fixed rate against a compounded overnight rate.
///
/// Both legs pay yearly. The swap holds no market data, so one swap can be
/// priced against any number of markets.
#[pyclass(frozen, module = "oxi_ito")]
struct OvernightSwap(oxi_ito::OvernightSwap);

#[pymethods]
impl OvernightSwap {
    /// Create a swap from its length.
    ///
    /// Give either `trade_date`, for the index's usual start two business days
    /// later, or an explicit `start`. The holder pays the fixed rate unless
    /// `receive_fixed` is true. `spread` is added to the overnight rate, and
    /// `payment_lag` is in business days. Cash flows are discounted on the
    /// index's own curve unless `discount_curve` names another.
    #[staticmethod]
    #[pyo3(signature = (tenor, *, index="ESTR", trade_date=None, start=None, fixed_rate=0.0,
        notional=1.0, receive_fixed=false, spread=0.0, payment_lag=0, discount_curve=None))]
    #[allow(clippy::too_many_arguments)]
    fn from_tenor(
        tenor: &str,
        index: &str,
        trade_date: Option<&Bound<'_, PyDate>>,
        start: Option<&Bound<'_, PyDate>>,
        fixed_rate: f64,
        notional: f64,
        receive_fixed: bool,
        spread: f64,
        payment_lag: i32,
        discount_curve: Option<String>,
    ) -> PyResult<Self> {
        let index = read_index(index)?;
        let tenor: Tenor = tenor.parse().map_err(|e| raise(Error::from(e)))?;
        let swap = match (trade_date, start) {
            (Some(date), None) => oxi_ito::OvernightSwap::new(index, read_date(date)?, tenor),
            (None, Some(date)) => oxi_ito::OvernightSwap::starting(index, read_date(date)?, tenor),
            _ => return Err(invalid("give either trade_date or start".to_owned())),
        };
        let side = if receive_fixed {
            Side::ReceiveFixed
        } else {
            Side::PayFixed
        };
        let swap = swap
            .and_then(|s| s.with_side(side).with_notional(notional))
            .and_then(|s| s.with_fixed_rate(fixed_rate))
            .and_then(|s| s.with_spread(spread))
            .and_then(|s| s.with_payment_lag(payment_lag))
            .map_err(raise)?;
        Ok(Self(match discount_curve {
            Some(name) => swap.with_discount_curve(name),
            None => swap,
        }))
    }

    /// The fixed rate.
    #[getter]
    fn fixed_rate(&self) -> f64 {
        self.0.fixed_rate()
    }

    /// The notional.
    #[getter]
    fn notional(&self) -> f64 {
        self.0.notional()
    }

    /// Accrual dates, first to last.
    #[getter]
    fn dates<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDate>>> {
        let dates = self.0.schedule().dates();
        dates.iter().map(|&d| write_date(py, d)).collect()
    }

    /// Value the swap in a market.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<SwapValue> {
        let value = py.detach(|| self.0.price(&market.0)).map_err(raise)?;
        Ok(SwapValue(value))
    }

    /// Exact derivative of the NPV with respect to each quote of a curve.
    ///
    /// Values are per unit of rate; multiply by 1e-4 for one basis point.
    fn quote_sensitivities<'py>(
        &self,
        py: Python<'py>,
        market: &Market,
        curve: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let slopes = py
            .detach(|| self.0.quote_sensitivities(&market.0, curve))
            .map_err(raise)?;
        let labels = market.0.quotes(curve).map_err(raise)?;
        let items = labels.into_iter().zip(slopes);
        labelled(
            py,
            items.map(|((label, _), slope)| (label, slope)).collect(),
        )
    }

    fn __repr__(&self) -> String {
        let s = &self.0;
        let dates = s.schedule().dates();
        let ends = (dates.first(), dates.last());
        let (Some(start), Some(end)) = ends else {
            return "OvernightSwap()".to_owned();
        };
        format!(
            "OvernightSwap({} {start} to {end}, {}, fixed_rate={}, notional={})",
            s.index(),
            match s.side() {
                Side::PayFixed => "pay fixed",
                Side::ReceiveFixed => "receive fixed",
            },
            s.fixed_rate(),
            s.notional(),
        )
    }
}

/// The value of a swap and its legs.
///
/// Leg values carry the holder's sign: a paid leg is negative for positive
/// rates.
#[pyclass(frozen, module = "oxi_ito")]
struct SwapValue(oxi_ito::SwapValue);

#[pymethods]
impl SwapValue {
    /// Net present value.
    #[getter]
    fn npv(&self) -> f64 {
        self.0.npv
    }

    /// Fixed rate that makes the swap worth zero, or None if it has ended.
    #[getter]
    fn fair_rate(&self) -> Option<f64> {
        self.0.fair_rate
    }

    /// Overnight spread that makes the swap worth zero, or None if it has ended.
    #[getter]
    fn fair_spread(&self) -> Option<f64> {
        self.0.fair_spread
    }

    /// Value of the fixed leg.
    #[getter]
    fn fixed_leg_npv(&self) -> f64 {
        self.0.fixed_leg_npv
    }

    /// Value of the overnight leg, including the spread.
    #[getter]
    fn overnight_leg_npv(&self) -> f64 {
        self.0.overnight_leg_npv
    }

    /// Change in the fixed leg for one more basis point of fixed rate.
    #[getter]
    fn fixed_leg_bps(&self) -> f64 {
        self.0.fixed_leg_bps
    }

    /// Change in the overnight leg for one more basis point of spread.
    #[getter]
    fn overnight_leg_bps(&self) -> f64 {
        self.0.overnight_leg_bps
    }

    fn __repr__(&self) -> String {
        let rate = self
            .0
            .fair_rate
            .map_or_else(|| "None".to_owned(), |r| r.to_string());
        format!("SwapValue(npv={}, fair_rate={rate})", self.0.npv)
    }
}

/// Value many swaps in one market, on all available threads.
///
/// Returns one NPV per swap, in order.
#[pyfunction]
fn price_many<'py>(
    py: Python<'py>,
    swaps: Vec<Bound<'py, OvernightSwap>>,
    market: &Market,
) -> PyResult<Bound<'py, PyArray1<f64>>> {
    let swaps: Vec<_> = swaps.iter().map(|s| s.get().0.clone()).collect();
    let values = py.detach(|| oxi_ito::price_many(&swaps, &market.0));
    Ok(values.map_err(raise)?.into_pyarray(py))
}

/// Value one swap under many sets of quotes, on all available threads.
///
/// Each row of `quotes` is one scenario, with columns in the order of
/// `market.quotes(curve)`. Returns one NPV per row.
#[pyfunction]
fn scenarios<'py>(
    py: Python<'py>,
    swap: &OvernightSwap,
    market: &Market,
    curve: &str,
    quotes: PyArrayLike2<'py, f64>,
) -> PyResult<Bound<'py, PyArray1<f64>>> {
    let view = quotes.as_array();
    let width = market.0.quotes(curve).map_err(raise)?.len();
    if view.ncols() != width {
        return Err(invalid(format!(
            "quotes needs {width} columns, one per quote of {curve:?}, got {}",
            view.ncols()
        )));
    }
    let rows: Vec<f64> = view.iter().copied().collect();
    let values = py.detach(|| oxi_ito::scenarios(&swap.0, &market.0, curve, &rows));
    Ok(values.map_err(raise)?.into_pyarray(py))
}
