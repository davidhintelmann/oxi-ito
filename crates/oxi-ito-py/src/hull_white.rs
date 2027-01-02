// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! The Hull-White model and its calibration.

use oxi_ito::{HullWhiteCalibration, HullWhiteOption, RateOption};
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDict};

use crate::early_rates::{BermudanSwaption, CallableBond, CallableBondValue};
use crate::instruments::RateFuture;
use crate::options::read_kind;
use crate::rate_options::CapFloor;
use crate::sabr::read_weights;
use crate::swaptions::Swaption;
use crate::{Market, invalid, label_slopes, labelled, raise, read_date, write_date, write_dates};

/// An option on interest rates that a model can be fitted to.
#[derive(FromPyObject)]
pub(crate) enum Quoted<'py> {
    Swaption(Bound<'py, Swaption>),
    CapFloor(Bound<'py, CapFloor>),
}

/// What the model can value.
#[derive(FromPyObject)]
pub(crate) enum AnyOption<'py> {
    Swaption(Bound<'py, Swaption>),
    CapFloor(Bound<'py, CapFloor>),
    Bermudan(Bound<'py, BermudanSwaption>),
    Callable(Bound<'py, CallableBond>),
}

/// A model for scenarios: a `HullWhite`, or a function that finds one for each market.
#[derive(FromPyObject)]
pub(crate) enum ModelInput<'py> {
    Fixed(Bound<'py, HullWhite>),
    #[pyo3(transparent)]
    Found(Bound<'py, PyAny>),
}

/// How a function returns a model.
#[derive(FromPyObject)]
enum Found<'py> {
    Model(Bound<'py, HullWhite>),
    Fit(Bound<'py, HullWhiteFit>),
}

/// A model that can be used from any thread.
pub(crate) enum ScenarioModel {
    Fixed(oxi_ito::HullWhite),
    Found(Py<PyAny>),
}

impl ModelInput<'_> {
    pub(crate) fn read(&self) -> PyResult<ScenarioModel> {
        match self {
            Self::Fixed(model) => Ok(ScenarioModel::Fixed(model.get().0.clone())),
            Self::Found(f) if f.is_callable() => Ok(ScenarioModel::Found(f.clone().unbind())),
            Self::Found(other) => Err(invalid(format!(
                "model must be a HullWhite or a function of a market that returns one, got {other}"
            ))),
        }
    }
}

impl ScenarioModel {
    /// Whether it stays the same when volatilities of the market move.
    pub(crate) fn is_fixed(&self) -> bool {
        matches!(self, Self::Fixed(_))
    }

    pub(crate) fn find(&self, market: &oxi_ito::Market) -> oxi_ito::Result<oxi_ito::HullWhite> {
        let function = match self {
            Self::Fixed(model) => return Ok(model.clone()),
            Self::Found(function) => function,
        };
        Python::attach(|py| {
            let call = || -> PyResult<oxi_ito::HullWhite> {
                let found = function.bind(py).call1((Market(market.clone()),))?;
                Ok(match found.extract()? {
                    Found::Model(model) => model.get().0.clone(),
                    Found::Fit(fit) => fit.get().0.model().clone(),
                })
            };
            call().map_err(|e| {
                oxi_ito::Error::InvalidInput(format!("the function for the model failed with {e}"))
            })
        })
    }
}

/// What a ladder of rates can show of a value.
pub(crate) struct Shown {
    pub(crate) npv: f64,
    pub(crate) delta: f64,
    pub(crate) gamma: f64,
    pub(crate) vega: f64,
}

pub(crate) type ShowFn<'a> =
    Box<dyn Fn(&oxi_ito::Market) -> oxi_ito::Result<Shown> + Send + Sync + 'a>;

macro_rules! shown {
    ($value:expr) => {{
        let v = $value;
        Ok(Shown {
            npv: v.npv,
            delta: v.delta,
            gamma: v.gamma,
            vega: v.vega,
        })
    }};
}
pub(crate) use shown;

impl AnyOption<'_> {
    /// How to value it under a model.
    pub(crate) fn under(&self, model: ScenarioModel) -> ShowFn<'_> {
        macro_rules! each {
            ($($kind:ident)*) => {
                match self {
                    $(Self::$kind(o) => {
                        let o = &o.get().0;
                        Box::new(move |m| shown!(model.find(m)?.price(o, m)?))
                    })*
                }
            };
        }
        each!(Swaption CapFloor Bermudan Callable)
    }

    /// The index whose volatilities matter, if there is one.
    pub(crate) fn index(&self) -> Option<oxi_ito::RateIndex> {
        match self {
            Self::Swaption(o) => Some(o.get().0.swap().index()),
            Self::CapFloor(o) => Some(o.get().0.index()),
            Self::Bermudan(o) => Some(o.get().0.swap().index()),
            Self::Callable(_) => None,
        }
    }
}

/// Calls a function of an option, whichever kind it is, without the interpreter.
macro_rules! with_option {
    ($py:expr, $option:expr, $call:expr) => {
        match $option {
            AnyOption::Swaption(o) => {
                let o = &o.get().0;
                $py.detach(|| $call(o))
            }
            AnyOption::CapFloor(o) => {
                let o = &o.get().0;
                $py.detach(|| $call(o))
            }
            AnyOption::Bermudan(o) => {
                let o = &o.get().0;
                $py.detach(|| $call(o))
            }
            AnyOption::Callable(o) => {
                let o = &o.get().0;
                $py.detach(|| $call(o))
            }
        }
    };
}

/// One volatility, or a dictionary with the date until which each one applies.
#[derive(FromPyObject)]
enum Volatilities<'py> {
    Flat(f64),
    ByDate(Bound<'py, PyDict>),
}

/// The Hull-White model with one factor, which moves all interest rates together.
///
/// Rates are random, but return to where the curve expects them: `reversion` is the speed. At zero
/// all rates move by the same amount, and with a higher one those far ahead move less than those
/// close by. `volatility` is that of the rate for the shortest time, where 0.01 is 100 basis points
/// in a year. Give a dictionary for one that changes: each applies until its date, and the last one
/// also after it.
///
/// The model returns every discount factor of the curve exactly. It moves the curve on which an
/// option is discounted, and keeps the spread to any other curve as it is. Its normal volatilities
/// hardly change with the strike, so fit it to the options that matter for a trade, with
/// `fit_hull_white`.
///
/// ```python
/// model = oi.HullWhite(reversion=0.03, volatility=0.009)
/// model.price(swaption, market).npv
/// ```
#[pyclass(frozen, eq, module = "oxi_ito")]
#[derive(Clone, PartialEq)]
pub(crate) struct HullWhite(pub(crate) oxi_ito::HullWhite);

#[pymethods]
impl HullWhite {
    #[new]
    #[pyo3(signature = (*, reversion, volatility))]
    fn new(reversion: f64, volatility: Volatilities<'_>) -> PyResult<Self> {
        let model = match volatility {
            Volatilities::Flat(volatility) => oxi_ito::HullWhite::new(reversion, volatility),
            Volatilities::ByDate(table) => {
                let one = |(date, v): (Bound<'_, PyAny>, Bound<'_, PyAny>)| {
                    Ok((read_date(date.cast::<PyDate>()?)?, v.extract()?))
                };
                let steps: Vec<_> = table.iter().map(one).collect::<PyResult<_>>()?;
                oxi_ito::HullWhite::by_date(reversion, &steps)
            }
        };
        model.map(Self).map_err(raise)
    }

    /// Speed at which rates return to where the curve expects them.
    #[getter]
    fn reversion(&self) -> f64 {
        self.0.reversion()
    }

    /// Every volatility, in order of time.
    #[getter]
    fn volatilities(&self) -> Vec<f64> {
        self.0.volatilities().to_vec()
    }

    /// Dates on which volatility changes, one fewer than `volatilities`.
    #[getter]
    fn changes<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDate>>> {
        write_dates(py, self.0.changes().iter().copied())
    }

    /// Value a `Swaption`, a `CapFloor`, a `BermudanSwaption` or a `CallableBond` in a market. Only
    /// its curves and past rates are used, not its volatilities.
    ///
    /// A callable bond gives a `CallableBondValue`, and the others a `HullWhiteValue`.
    fn price<'py>(
        &self,
        py: Python<'py>,
        option: AnyOption<'py>,
        market: &Market,
    ) -> PyResult<Bound<'py, PyAny>> {
        fn one<I: HullWhiteOption<Value: Send> + Sync>(
            py: Python<'_>,
            (model, market): (&HullWhite, &Market),
            option: &I,
        ) -> PyResult<I::Value> {
            py.detach(|| model.0.price(option, &market.0))
                .map_err(raise)
        }
        let with = (self, market);
        let value = match &option {
            AnyOption::Swaption(o) => one(py, with, &o.get().0)?,
            AnyOption::CapFloor(o) => one(py, with, &o.get().0)?,
            AnyOption::Bermudan(o) => one(py, with, &o.get().0)?,
            AnyOption::Callable(o) => {
                let value = CallableBondValue(one(py, with, &o.get().0)?);
                return Ok(Bound::new(py, value)?.into_any());
            }
        };
        Ok(Bound::new(py, HullWhiteValue(value))?.into_any())
    }

    /// The spread over the zero rates of its curve at which a `CallableBond` has a clean price
    /// under the model (OAS).
    ///
    /// It is what the price offers beyond the curve, once the value of the calls and puts is taken
    /// into account. `frequency` is as in `Bond.z_spread`, and a spread that the bond already has
    /// is ignored.
    #[pyo3(signature = (bond, market, clean_price, *, frequency=None))]
    fn option_adjusted_spread(
        &self,
        py: Python<'_>,
        bond: &CallableBond,
        market: &Market,
        clean_price: f64,
        frequency: Option<u32>,
    ) -> PyResult<f64> {
        let (model, bond, market) = (&self.0, &bond.0, &market.0);
        py.detach(|| model.option_adjusted_spread(bond, market, clean_price, frequency))
            .map_err(raise)
    }

    /// Exact derivative of an option's NPV with respect to each quote of a curve, for the same
    /// model.
    ///
    /// Values are per unit of quote; multiply by 1e-4 for one basis point of rate. The model is not
    /// fitted again to the volatilities of the market.
    fn quote_sensitivities<'py>(
        &self,
        py: Python<'py>,
        option: AnyOption<'py>,
        market: &Market,
        curve: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let slopes = with_option!(py, &option, |o| {
            self.0.quote_sensitivities(o, &market.0, curve)
        });
        label_slopes(py, market, curve, slopes.map_err(raise)?)
    }

    /// Exact derivative of an option's NPV with respect to each of the `volatilities`, in the same
    /// order. Multiply by 1e-4 for one basis point.
    fn volatility_sensitivities(
        &self,
        py: Python<'_>,
        option: AnyOption<'_>,
        market: &Market,
    ) -> PyResult<Vec<f64>> {
        with_option!(py, &option, |o| {
            self.0.volatility_sensitivities(o, &market.0)
        })
        .map_err(raise)
    }

    /// The value of an option on a bond that pays 1 on `maturity` and nothing before.
    ///
    /// `kind` is "call" for the right to buy it for `strike` on `expiry`, and "put" for the right
    /// to sell it. `curve` is the name of a curve in the market.
    #[pyo3(signature = (market, *, curve, kind, strike, expiry, maturity))]
    #[allow(clippy::too_many_arguments)]
    fn bond_option(
        &self,
        market: &Market,
        curve: &str,
        kind: &str,
        strike: f64,
        expiry: &Bound<'_, PyDate>,
        maturity: &Bound<'_, PyDate>,
    ) -> PyResult<f64> {
        let dates = (read_date(expiry)?, read_date(maturity)?);
        let value = (self.0).bond_option(&market.0, curve, read_kind(kind)?, strike, dates);
        value.map_err(raise)
    }

    /// How far the rate of a future lies above the forward rate for the same time, because gains
    /// are paid every day. Give it to `RateFuture` as `convexity`, or to a curve that is solved
    /// from futures.
    fn futures_convexity(&self, future: &RateFuture, market: &Market) -> PyResult<f64> {
        let found = self.0.futures_convexity(&future.0, &market.0);
        found.map_err(raise)
    }

    /// The discount factor from `date` to `maturity`, if the short rate is then `above` the
    /// forward rate that the curve has for that day.
    #[pyo3(signature = (market, *, curve, date, maturity, above=0.0))]
    fn future_discount(
        &self,
        market: &Market,
        curve: &str,
        date: &Bound<'_, PyDate>,
        maturity: &Bound<'_, PyDate>,
        above: f64,
    ) -> PyResult<f64> {
        let dates = (read_date(date)?, read_date(maturity)?);
        let found = self.0.future_discount(&market.0, curve, dates, above);
        found.map_err(raise)
    }

    /// Standard deviation of the short rate on `date`, seen from `start`.
    fn rate_deviation(&self, start: &Bound<'_, PyDate>, date: &Bound<'_, PyDate>) -> PyResult<f64> {
        Ok(self.0.rate_deviation(read_date(start)?, read_date(date)?))
    }

    fn __repr__(&self) -> String {
        let (changes, volatilities) = (self.0.changes(), self.0.volatilities());
        let volatility = if changes.is_empty() {
            format!("{}", volatilities[0])
        } else {
            let until = changes.iter().map(|d| format!("until {d}"));
            let until = until.chain(["then".to_owned()]).zip(volatilities);
            let all: Vec<String> = until.map(|(d, v)| format!("{v} {d}")).collect();
            format!("<{}>", all.join(", "))
        };
        format!(
            "HullWhite(reversion={}, volatility={volatility})",
            self.0.reversion()
        )
    }
}

/// The value of an option under a `HullWhite` model, and how it moves, for the whole notional.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct HullWhiteValue(oxi_ito::HullWhiteValue);

#[pymethods]
impl HullWhiteValue {
    /// Net present value.
    #[getter]
    fn npv(&self) -> f64 {
        self.0.npv
    }

    /// Derivative by a move of all rates of both curves by the same amount, compounded
    /// continuously. Multiply by 1e-4 for one basis point.
    #[getter]
    fn delta(&self) -> f64 {
        self.0.delta
    }

    /// Derivative of delta by the same move.
    #[getter]
    fn gamma(&self) -> f64 {
        self.0.gamma
    }

    /// Derivative by a move of all volatilities of the model by the same amount. Multiply by 1e-4
    /// for one basis point.
    #[getter]
    fn vega(&self) -> f64 {
        self.0.vega
    }

    /// Derivative by the reversion of the model.
    #[getter]
    fn by_reversion(&self) -> f64 {
        self.0.by_reversion
    }

    fn __repr__(&self) -> String {
        let v = &self.0;
        format!(
            "HullWhiteValue(npv={}, delta={}, vega={})",
            v.npv, v.delta, v.vega
        )
    }
}

/// One reversion, or the limits between which it is fitted.
#[derive(FromPyObject)]
pub(crate) enum Reversion {
    Fixed(f64),
    Between(f64, f64),
}

/// When volatility changes: "constant", "by_expiry", or the dates.
#[derive(FromPyObject)]
pub(crate) enum Steps<'py> {
    Named(String),
    Dates(Vec<Bound<'py, PyDate>>),
}

/// Fit a `HullWhite` model to the volatilities that a market holds for swaptions, caps and floors.
///
/// `reversion` is a number that stays as it is, or a pair of limits between which it is fitted. It
/// is fitted between -0.1 and 1 if none is given. `volatility` is "constant" for a single one,
/// "by_expiry" for one that changes on the expiry of every option, or a list of dates on which it
/// changes.
///
/// For a Bermudan swaption, it is usual to choose the reversion and to fit a volatility for each
/// exercise date to the European swaption on that date. All quotes are then fitted exactly, unless
/// they fall too fast over time.
///
/// `weights` says how much each option counts: "equal", "vega" for errors that count about as they
/// change prices, or a list of numbers, where zero leaves an option out.
///
/// ```python
/// fit = oi.fit_hull_white(swaptions, market, reversion=0.03, volatility="by_expiry")
/// fit.model, fit.largest_error
/// ```
#[pyfunction]
#[pyo3(signature = (options, market, *, reversion=None, volatility=None, weights=None))]
pub(crate) fn fit_hull_white(
    py: Python<'_>,
    options: Vec<Quoted<'_>>,
    market: &Market,
    reversion: Option<Reversion>,
    volatility: Option<Steps<'_>>,
    weights: Option<&Bound<'_, PyAny>>,
) -> PyResult<HullWhiteFit> {
    let options = options.iter().map(|option| -> RateOption {
        match option {
            Quoted::Swaption(o) => o.get().0.clone().into(),
            Quoted::CapFloor(o) => o.get().0.clone().into(),
        }
    });
    let mut calibration = HullWhiteCalibration::new(options).with_weights(read_weights(weights)?);
    calibration = match reversion {
        None => Ok(calibration),
        Some(Reversion::Fixed(reversion)) => calibration.with_reversion(reversion),
        Some(Reversion::Between(low, high)) => calibration.with_limits(low, high),
    }
    .map_err(raise)?;
    calibration = match volatility {
        None => calibration,
        Some(Steps::Dates(dates)) => {
            let dates: Vec<_> = dates.iter().map(read_date).collect::<PyResult<_>>()?;
            calibration.with_volatility_by_date(&dates)
        }
        Some(Steps::Named(name)) => match name.as_str() {
            "constant" => calibration,
            "by_expiry" => calibration.with_volatility_by_expiry(),
            _ => {
                return Err(invalid(format!(
                    "volatility must be \"constant\", \"by_expiry\" or a list of dates, got \
                     {name:?}"
                )));
            }
        },
    };
    let found = py.detach(|| calibration.fit(&market.0));
    found.map(HullWhiteFit).map_err(raise)
}

/// One option that a `HullWhite` model was fitted to.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct FittedOption(oxi_ito::FittedOption);

#[pymethods]
impl FittedOption {
    /// The expiry, or for a cap the last day on which a rate is fixed.
    #[getter]
    fn expiry<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.expiry)
    }

    /// The volatility in the market. For a cap, it is the single one for all periods.
    #[getter]
    fn quoted(&self) -> f64 {
        self.0.quoted
    }

    /// The volatility at which the option has the value that the model gives.
    #[getter]
    fn fitted(&self) -> f64 {
        self.0.fitted
    }

    /// How much the option counted. Weights are one on average.
    #[getter]
    fn weight(&self) -> f64 {
        self.0.weight
    }

    fn __repr__(&self) -> String {
        let q = &self.0;
        format!(
            "FittedOption(expiry={}, quoted={:.6}, fitted={:.6}, weight={:.3})",
            q.expiry, q.quoted, q.fitted, q.weight
        )
    }
}

/// The `HullWhite` model that fits quoted volatilities best, and how well.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct HullWhiteFit(oxi_ito::HullWhiteFit);

#[pymethods]
impl HullWhiteFit {
    /// The model that fits best.
    #[getter]
    fn model(&self) -> HullWhite {
        HullWhite(self.0.model().clone())
    }

    /// The volatility of every option, in the market and in the model.
    #[getter]
    fn quotes(&self) -> Vec<FittedOption> {
        self.0.quotes().iter().copied().map(FittedOption).collect()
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

    /// Whether no better parameters were found nearby.
    #[getter]
    fn converged(&self) -> bool {
        self.0.has_converged()
    }

    /// Names of parameters that ended at one of their limits. A volatility there means that quotes
    /// fall too fast for the model.
    #[getter]
    fn at_limits(&self) -> Vec<String> {
        let each = self.0.labels().iter().zip(self.0.at_limits());
        each.filter(|x| *x.1).map(|x| x.0.clone()).collect()
    }

    /// Standard deviation of each parameter if quotes had independent errors with a standard
    /// deviation of `noise`, which is `error` unless given.
    ///
    /// Large values mean that quite different parameters fit the quotes about as well, which is
    /// usual for the reversion. They are zero for parameters that are fixed or that a limit holds.
    #[pyo3(signature = (noise=None))]
    fn uncertainty<'py>(
        &self,
        py: Python<'py>,
        noise: Option<f64>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let spread = self.0.uncertainty(noise.unwrap_or(self.0.error()));
        labelled(py, self.0.labels().iter().cloned().zip(spread).collect())
    }

    fn __repr__(&self) -> String {
        format!(
            "HullWhiteFit(model={}, error={:.6}, converged={})",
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
