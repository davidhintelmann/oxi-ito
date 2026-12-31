// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Values by simulation.

use std::sync::Arc;

use numpy::ndarray::Array;
use numpy::{IntoPyArray, PyReadonlyArrayDyn};
use oxi_ito::{PricingEngine, UnderlyingRisk};
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDict};

use crate::baskets::{BasketOption, RainbowOption, SpreadOption};
use crate::options::{
    AmericanOption, AsianOption, BarrierOption, BermudanOption, DigitalOption, EuropeanOption,
    LookbackOption, PayoffOption, TouchOption, read_dates,
};
use crate::{Market, invalid, raise, read_date, write_date};

/// Values options by simulating paths of the price.
///
/// Every value comes with a standard error. A seed always gives the same result, to the
/// last bit, on every platform and for any number of threads.
///
/// It takes `EuropeanOption`, `AmericanOption`, `BermudanOption`, `DigitalOption`,
/// `PayoffOption`, `AsianOption`, `RainbowOption`, `SpreadOption`, `BasketOption` and
/// `PathOption`, as well as `LookbackOption`, `BarrierOption` and `TouchOption` watched daily
/// or on given dates. Prices can follow a `Heston` model without jumps, also
/// one scaled to a surface by `Market.with_random_variance`. Functions of your own are called once for every 1,024 paths or fewer,
/// and with early exercise once more for each day on which it is possible.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct MonteCarlo(pub(crate) oxi_ito::MonteCarloEngine);

macro_rules! simulated {
    ($($name:ident)*) => {
        /// Options that can be simulated.
        #[derive(FromPyObject)]
        #[allow(clippy::enum_variant_names)] // Named after the classes.
        enum Simulated<'py> {
            $($name(Bound<'py, $name>),)*
        }

        impl Simulated<'_> {
            fn price(
                &self,
                py: Python<'_>,
                engine: &oxi_ito::MonteCarloEngine,
                market: &oxi_ito::Market,
            ) -> oxi_ito::Result<oxi_ito::SimulatedValue> {
                match self {
                    $(Self::$name(option) => {
                        let option = &option.get().0;
                        py.detach(|| engine.price(option, market))
                    })*
                }
            }
        }
    };
}

simulated!(EuropeanOption AmericanOption BermudanOption DigitalOption PayoffOption AsianOption
    LookbackOption BarrierOption TouchOption RainbowOption SpreadOption BasketOption PathOption);

#[pymethods]
impl MonteCarlo {
    /// Choose how to simulate.
    ///
    /// `paths` is rounded up to a power of two, or to a multiple of 1,024 with
    /// `method="random"`. If `standard_error` is given, the number of paths doubles until
    /// the error of the value, for the whole quantity, is no larger, and `paths` is the most
    /// it may take. A `ConvergenceError` says if that is not enough.
    ///
    /// `method` is "sobol", for points that fill the space of paths evenly, or "random",
    /// for random numbers, whose error is usually larger. `local_volatility=True` uses the
    /// local volatility that agrees with the whole surface, in `steps_per_year` steps.
    /// `Heston` models take such steps too, and need no local volatility. For both a local
    /// volatility and `Market.with_random_variance`, prefer volatilities by strike with
    /// `strikes="cubic"`: straight lines between quotes make simulated values about 0.02 too high
    /// near quotes for a price of 100, and 0.05 with quotes as far apart as 20.
    ///
    /// `greeks=True` also finds how the value changes, which takes several times as long.
    /// The same paths are followed again after small moves of prices, volatilities and rates.
    /// Payoffs that jump, such as those with barriers and all of `PathOption`, need larger
    /// moves, and their Greeks are less exact: look at `greek_errors`.
    ///
    /// Options with early exercise first take `exercise_paths` more paths, which show when to
    /// exercise. An option that can be exercised at any time has about `steps_per_year` days
    /// a year to do so, which makes it worth slightly less than with every day.
    /// `upper_bound=True` also finds a value that the option cannot exceed. That
    /// takes seconds with many days, and very long with functions of your own.
    #[new]
    #[pyo3(signature = (*, paths=65536, seed=42, standard_error=None, method="sobol",
        local_volatility=false, steps_per_year=50, greeks=false,
        exercise_paths=32768, upper_bound=false))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        paths: usize,
        seed: u64,
        standard_error: Option<f64>,
        method: &str,
        local_volatility: bool,
        steps_per_year: usize,
        greeks: bool,
        exercise_paths: usize,
        upper_bound: bool,
    ) -> PyResult<Self> {
        let engine = oxi_ito::MonteCarloEngine::default().with_seed(seed);
        let mut engine = match standard_error {
            Some(error) => engine.with_accuracy(error, paths),
            None => engine.with_paths(paths),
        }
        .and_then(|e| e.with_steps_per_year(steps_per_year))
        .and_then(|e| e.with_exercise_paths(exercise_paths))
        .map_err(raise)?;
        match method {
            "sobol" => {}
            "random" => engine = engine.with_random_numbers(),
            _ => {
                return Err(invalid(format!(
                    "method must be \"sobol\" or \"random\", got {method:?}"
                )));
            }
        }
        if local_volatility {
            engine = engine.with_local_volatility();
        }
        if greeks {
            engine = engine.with_greeks();
        }
        if upper_bound {
            engine = engine.with_upper_bound();
        }
        Ok(Self(engine))
    }

    /// Number of paths, or the most there can be with `standard_error`.
    #[getter]
    fn paths(&self) -> usize {
        self.0.paths()
    }

    /// The seed.
    #[getter]
    fn seed(&self) -> u64 {
        self.0.seed()
    }

    /// The standard error to reach, or `None`.
    #[getter]
    fn standard_error(&self) -> Option<f64> {
        self.0.accuracy()
    }

    /// "sobol" or "random".
    #[getter]
    fn method(&self) -> &'static str {
        if self.0.uses_random_numbers() {
            "random"
        } else {
            "sobol"
        }
    }

    /// Whether it uses local volatility.
    #[getter]
    fn local_volatility(&self) -> bool {
        self.0.uses_local_volatility()
    }

    /// Steps per year with local volatility, and days per year for exercise at any time.
    #[getter]
    fn steps_per_year(&self) -> usize {
        self.0.steps_per_year()
    }

    /// Whether it finds Greeks.
    #[getter]
    fn greeks(&self) -> bool {
        self.0.has_greeks()
    }

    /// Number of paths that show when to exercise.
    #[getter]
    fn exercise_paths(&self) -> usize {
        self.0.exercise_paths()
    }

    /// Whether it finds an upper bound for options with early exercise.
    #[getter]
    fn upper_bound(&self) -> bool {
        self.0.has_upper_bound()
    }

    /// Value an option in a market.
    fn price(
        &self,
        py: Python<'_>,
        option: Simulated<'_>,
        market: &Market,
    ) -> PyResult<SimulatedValue> {
        let value = option.price(py, &self.0, &market.0);
        value.map(SimulatedValue).map_err(raise)
    }

    fn __repr__(&self) -> String {
        let error = self.0.accuracy();
        format!(
            "MonteCarlo(paths={}, seed={}, standard_error={}, method='{}', \
             local_volatility={}, steps_per_year={}, greeks={}, \
             exercise_paths={}, upper_bound={})",
            self.0.paths(),
            self.0.seed(),
            error.map_or("None".to_owned(), |e| e.to_string()),
            self.method(),
            truth(self.0.uses_local_volatility()),
            self.0.steps_per_year(),
            truth(self.0.has_greeks()),
            self.0.exercise_paths(),
            truth(self.0.has_upper_bound()),
        )
    }
}

fn truth(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

/// The value of an option from a simulation, for the whole quantity.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct SimulatedValue(oxi_ito::SimulatedValue);

#[pymethods]
impl SimulatedValue {
    /// Net present value. With early exercise, that is for exercise by the rule that was
    /// found, which is worth slightly less than the best one.
    #[getter]
    fn npv(&self) -> f64 {
        self.0.npv
    }

    /// How far the value is off by chance: two times out of three by less than this. It is
    /// less than twice this 19 times out of 20 with random numbers, and about 9 times out of
    /// 10 with Sobol points, whose error is much smaller but is estimated from 16 rounds.
    #[getter]
    fn standard_error(&self) -> f64 {
        self.0.standard_error
    }

    /// Number of paths used.
    #[getter]
    fn paths(&self) -> usize {
        self.0.paths
    }

    /// Greeks, or `None` unless they were asked for.
    #[getter]
    fn greeks(&self) -> Option<SimulatedGreeks> {
        self.0.greeks.clone().map(SimulatedGreeks)
    }

    /// The standard error of each Greek, or `None`.
    #[getter]
    fn greek_errors(&self) -> Option<SimulatedGreeks> {
        self.0.greek_errors.clone().map(SimulatedGreeks)
    }

    /// A value that the option cannot exceed, apart from `upper_bound_error`, however well it
    /// is exercised. For options sold, it cannot be lower. `None` without early exercise, or
    /// unless asked for.
    #[getter]
    fn upper_bound(&self) -> Option<f64> {
        self.0.upper_bound
    }

    /// The standard error of the upper bound, or `None`.
    #[getter]
    fn upper_bound_error(&self) -> Option<f64> {
        self.0.upper_bound_error
    }

    fn __repr__(&self) -> String {
        format!(
            "SimulatedValue(npv={}, standard_error={}, paths={})",
            self.0.npv, self.0.standard_error, self.0.paths
        )
    }
}

/// How a simulated value moves with market data, for the whole quantity.
///
/// `delta`, `gamma`, `vega` and `dividend_rho` are dictionaries by underlying.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct SimulatedGreeks(oxi_ito::SimulatedGreeks);

impl SimulatedGreeks {
    fn each<'py>(
        &self,
        py: Python<'py>,
        f: impl Fn(&UnderlyingRisk) -> f64,
    ) -> PyResult<Bound<'py, PyDict>> {
        let dict = PyDict::new(py);
        for risk in &self.0.underlyings {
            dict.set_item(&risk.name, f(risk))?;
        }
        Ok(dict)
    }
}

#[pymethods]
impl SimulatedGreeks {
    /// Change in value per unit of each spot price.
    #[getter]
    fn delta<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        self.each(py, |r| r.delta)
    }

    /// Change in each delta per unit of the same spot price.
    #[getter]
    fn gamma<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        self.each(py, |r| r.gamma)
    }

    /// Change in value per unit of each volatility. Multiply by 0.01 for one percentage
    /// point.
    #[getter]
    fn vega<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        self.each(py, |r| r.vega)
    }

    /// Change in value per unit of interest rate, moving all curves on which the
    /// underlyings grow and the discount curve together.
    #[getter]
    fn rho(&self) -> f64 {
        self.0.rho
    }

    /// Change in value per unit of each dividend yield, or of the rate of its dividend
    /// curve.
    #[getter]
    fn dividend_rho<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        self.each(py, |r| r.dividend_rho)
    }

    fn __repr__(&self) -> String {
        let names: Vec<_> = self.0.underlyings.iter().map(|r| &r.name[..]).collect();
        format!("SimulatedGreeks(rho={}, underlyings={names:?})", self.0.rho)
    }
}

/// A Python function of prices on paths.
#[derive(Debug)]
struct PathFunction(Py<PyAny>);

impl oxi_ito::PathPayoff for PathFunction {
    fn values(&self, paths: &oxi_ito::Paths<'_>) -> oxi_ito::Result<Vec<f64>> {
        Python::attach(|py| {
            let call = || -> PyResult<Vec<f64>> {
                let mut shape = vec![paths.count(), paths.dates()];
                if paths.underlyings() > 1 {
                    shape.push(paths.underlyings());
                }
                let prices = Array::from_shape_vec(shape, paths.prices().to_vec());
                let prices = prices.map_err(|e| invalid(e.to_string()))?;
                let result = self.0.bind(py).call1((prices.into_pyarray(py),))?;
                let numpy = py.import("numpy")?;
                let result = numpy.call_method1("asarray", (result, "float64"))?;
                let result: PyReadonlyArrayDyn<'_, f64> = result.extract()?;
                let result = result.as_array();
                if result.shape() != [paths.count()] {
                    return Err(invalid(format!(
                        "it returned an array of shape {:?} for {} paths",
                        result.shape(),
                        paths.count(),
                    )));
                }
                Ok(result.iter().copied().collect())
            };
            call().map_err(|e| {
                oxi_ito::Error::InvalidInput(format!("the payoff function failed with {e}"))
            })
        })
    }
}

/// One name or several.
#[derive(FromPyObject)]
enum Names {
    One(String),
    Several(Vec<String>),
}

/// An option with a payoff of your own on whole paths of prices, valued by `MonteCarlo`.
///
/// `payoff` is a function that takes a NumPy array of prices and returns an array of what one
/// option pays at expiry on each path. For one underlying the array has a row for each path
/// and a column for each date. For a list of underlyings it has a third axis for them. It is
/// called with up to 1,024 paths at once, possibly from several threads, and must return the
/// same amounts every time.
///
/// Prices on dates before the market date come from `Market.with_past_prices`. Today's price
/// is the spot price, unless it is among them. If volatility depends on the strike, local
/// volatility is used, because the option has no strike of its own.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct PathOption(pub(crate) oxi_ito::PathOption);

#[pymethods]
impl PathOption {
    /// Create an option.
    ///
    /// `underlying` is a name or a list of names, in the order in which the function gets
    /// them. `dates` are those whose prices it gets, in order. Other arguments are those of
    /// `EuropeanOption`.
    #[new]
    #[pyo3(signature = (
        underlying, payoff, *, dates, expiry, quantity=1.0, discount_curve=None
    ))]
    fn new(
        underlying: Names,
        payoff: Bound<'_, PyAny>,
        dates: Vec<Bound<'_, PyDate>>,
        expiry: &Bound<'_, PyDate>,
        quantity: f64,
        discount_curve: Option<String>,
    ) -> PyResult<Self> {
        if !payoff.is_callable() {
            return Err(invalid("payoff must be a function".to_owned()));
        }
        let names = match underlying {
            Names::One(name) => vec![name],
            Names::Several(names) => names,
        };
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let payoff = Arc::new(PathFunction(payoff.unbind()));
        let (dates, expiry) = (read_dates(&dates)?, read_date(expiry)?);
        let option = oxi_ito::PathOption::new(&names, payoff, &dates, expiry)
            .and_then(|o| o.with_quantity(quantity))
            .map_err(raise)?;
        Ok(Self(match discount_curve {
            Some(name) => option.with_discount_curve(name),
            None => option,
        }))
    }

    /// Names of the underlyings.
    #[getter]
    fn underlyings(&self) -> Vec<String> {
        self.0.underlyings().to_vec()
    }

    /// The dates whose prices the function gets, in order.
    #[getter]
    fn dates<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDate>>> {
        self.0.dates().iter().map(|&d| write_date(py, d)).collect()
    }

    /// The expiry date.
    #[getter]
    fn expiry<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.expiry())
    }

    /// Number of units.
    #[getter]
    fn quantity(&self) -> f64 {
        self.0.quantity()
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        format!(
            "PathOption({}, {} dates, expiry={}, quantity={})",
            o.underlyings().join(", "),
            o.dates().len(),
            o.expiry(),
            o.quantity(),
        )
    }
}
