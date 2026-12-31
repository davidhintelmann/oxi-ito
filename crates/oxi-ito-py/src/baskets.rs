// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Options on several underlyings.

use std::collections::HashMap;

use oxi_ito::{PairRisk, SpreadEngine, UnderlyingRisk};
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDict};

use crate::options::{
    ExerciseInput, label_volatility_slopes, read_dates, read_kind, show_exercise, with_exercise,
};
use crate::{Market, invalid, label_slopes, raise, read_date, write_date};

/// Volatility strikes in the order of the underlyings.
fn read_strikes(names: &[String], strikes: &HashMap<String, f64>) -> PyResult<Vec<f64>> {
    if let Some(name) = strikes.keys().find(|name| !names.contains(name)) {
        return Err(invalid(format!("the option does not depend on {name:?}")));
    }
    let one = |name: &String| {
        let found = strikes.get(name).copied();
        found.ok_or_else(|| invalid(format!("volatility_strikes has none for {name:?}")))
    };
    names.iter().map(one).collect()
}

/// When an option can be exercised.
#[derive(IntoPyObject)]
enum ExerciseOutput<'py> {
    Style(&'static str),
    Dates(Vec<Bound<'py, PyDate>>),
}

/// Sets the terms that every option on several underlyings has.
macro_rules! with_terms {
    ($option:expr, $exercise:expr, $quantity:expr, $discount_curve:expr, $strikes:expr) => {{
        let option = with_exercise!($option, $exercise)
            .with_quantity($quantity)
            .map_err(raise)?;
        let option = match $discount_curve {
            Some(name) => option.with_discount_curve(name),
            None => option,
        };
        match $strikes {
            Some(strikes) => {
                let strikes = read_strikes(option.underlyings(), &strikes)?;
                option.with_volatility_strikes(&strikes).map_err(raise)?
            }
            None => option,
        }
    }};
}

macro_rules! basket_class {
    ($(#[$doc:meta])* $name:ident { $($own:tt)* }) => {
        $(#[$doc])*
        #[pyclass(frozen, module = "oxi_ito")]
        pub(crate) struct $name(pub(crate) oxi_ito::$name);

        #[pymethods]
        impl $name {
            $($own)*

            /// Names of the underlyings.
            #[getter]
            fn underlyings(&self) -> Vec<String> {
                self.0.underlyings().to_vec()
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

            /// "european", "american", or the dates on which it can be exercised as well as
            /// at expiry.
            #[getter]
            fn exercise<'py>(&self, py: Python<'py>) -> PyResult<ExerciseOutput<'py>> {
                Ok(match self.0.exercise_dates() {
                    None => ExerciseOutput::Style("american"),
                    Some([]) => ExerciseOutput::Style("european"),
                    Some(dates) => ExerciseOutput::Dates(
                        dates.iter().map(|&d| write_date(py, d)).collect::<PyResult<_>>()?,
                    ),
                })
            }

            /// Number of units.
            #[getter]
            fn quantity(&self) -> f64 {
                self.0.quantity()
            }

            /// Value the option in a market.
            fn price(&self, py: Python<'_>, market: &Market) -> PyResult<BasketValue> {
                let value = py.detach(|| self.0.price(&market.0));
                value.map(BasketValue).map_err(raise)
            }

            /// Exact derivative of the NPV with respect to each quote of a curve.
            ///
            /// Values are per unit of quote; multiply by 1e-4 for one basis point of
            /// rate.
            fn quote_sensitivities<'py>(
                &self,
                py: Python<'py>,
                market: &Market,
                curve: &str,
            ) -> PyResult<Bound<'py, PyDict>> {
                let slopes = py.detach(|| self.0.quote_sensitivities(&market.0, curve));
                label_slopes(py, market, curve, slopes.map_err(raise)?)
            }

            /// Exact derivative of the NPV with respect to each volatility quote of one
            /// of the underlyings.
            ///
            /// Values are per unit of quote; multiply by 0.01 for one percentage point.
            /// Labels are those of `Market.volatility_quotes`.
            fn volatility_sensitivities<'py>(
                &self,
                py: Python<'py>,
                market: &Market,
                underlying: &str,
            ) -> PyResult<Bound<'py, PyDict>> {
                let slopes = py.detach(|| self.0.volatility_sensitivities(&market.0, underlying));
                label_volatility_slopes(py, market, underlying, slopes)
            }
        }
    };
}

basket_class! {
/// An option on the best or the worst of several prices, also called a rainbow option.
///
/// The value is Stulz's closed form. It needs the correlation of the two, from
/// `Market.with_correlation`. `of_many` takes more underlyings, for `MonteCarlo`.
RainbowOption {
    /// Create an option.
    ///
    /// `pick` is "best" for the higher price at expiry or "worst" for the lower one.
    /// The strike can be zero. Volatilities are read at the strike unless
    /// `volatility_strikes` gives one for each underlying, by name. Other arguments are
    /// those of `EuropeanOption`.
    ///
    /// `exercise` is "european", "american" or a list of dates on which it can be
    /// exercised as well as at expiry. Early exercise needs `MonteCarlo`.
    #[new]
    #[pyo3(signature = (
        first, second, kind, *, pick, strike, expiry, exercise=ExerciseInput::default(),
        quantity=1.0, discount_curve=None, volatility_strikes=None
    ), text_signature = "(first, second, kind, *, pick, strike, expiry, exercise='european', quantity=1.0, discount_curve=None, volatility_strikes=None)")]
    #[allow(clippy::too_many_arguments)]
    fn new(
        first: &str,
        second: &str,
        kind: &str,
        pick: &str,
        strike: f64,
        expiry: &Bound<'_, PyDate>,
        exercise: ExerciseInput<'_>,
        quantity: f64,
        discount_curve: Option<String>,
        volatility_strikes: Option<HashMap<String, f64>>,
    ) -> PyResult<Self> {
        let names = vec![first.to_owned(), second.to_owned()];
        Self::of_many(
            names, kind, pick, strike, expiry, exercise, quantity, discount_curve,
            volatility_strikes,
        )
    }

    /// Create an option on two or more underlyings.
    ///
    /// There is no closed form for more than two: use `MonteCarlo`. Other arguments are
    /// those for two.
    #[staticmethod]
    #[pyo3(signature = (
        underlyings, kind, *, pick, strike, expiry, exercise=ExerciseInput::default(),
        quantity=1.0, discount_curve=None, volatility_strikes=None
    ), text_signature = "(underlyings, kind, *, pick, strike, expiry, exercise='european', quantity=1.0, discount_curve=None, volatility_strikes=None)")]
    #[allow(clippy::too_many_arguments)]
    fn of_many(
        underlyings: Vec<String>,
        kind: &str,
        pick: &str,
        strike: f64,
        expiry: &Bound<'_, PyDate>,
        exercise: ExerciseInput<'_>,
        quantity: f64,
        discount_curve: Option<String>,
        volatility_strikes: Option<HashMap<String, f64>>,
    ) -> PyResult<Self> {
        let is_best = match pick {
            "best" => true,
            "worst" => false,
            _ => {
                return Err(invalid(format!(
                    "pick must be \"best\" or \"worst\", got {pick:?}"
                )));
            }
        };
        let (kind, expiry) = (read_kind(kind)?, read_date(expiry)?);
        let names: Vec<&str> = underlyings.iter().map(String::as_str).collect();
        let option = oxi_ito::RainbowOption::of_many(&names, kind, is_best, strike, expiry);
        let option = option.map_err(raise)?;
        Ok(Self(with_terms!(option, exercise, quantity, discount_curve, volatility_strikes)))
    }

    /// "best" or "worst".
    #[getter]
    fn pick(&self) -> &'static str {
        if self.0.is_best() { "best" } else { "worst" }
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        format!(
            "RainbowOption({} of {}, {}, strike={}, expiry={}, exercise={}, quantity={})",
            self.pick(), o.underlyings().join(" and "), o.kind(), o.strike(), o.expiry(),
            show_exercise(o.exercise_dates()), o.quantity(),
        )
    }
}
}

basket_class! {
/// An option on the difference between two prices.
///
/// A call pays the first price less the second and the strike, if that is above zero. It
/// needs the correlation of the two, from `Market.with_correlation`.
SpreadOption {
    /// Create an option.
    ///
    /// The strike can be zero or negative. Volatilities are read at the forward of each
    /// underlying unless `volatility_strikes` gives a strike for each, by name. `exercise`
    /// is that of `RainbowOption`.
    ///
    /// `method` is "choi", "bjerksund-stensland" or "kirk". All are approximations
    /// unless the strike is zero. "choi" integrates over the prices and is by far the most
    /// accurate. The others are formulas that take about a microsecond: "kirk" is
    /// common for energy, and "bjerksund-stensland" is usually closer.
    #[new]
    #[pyo3(signature = (
        first, second, kind, *, strike, expiry, exercise=ExerciseInput::default(),
        method="choi", quantity=1.0, discount_curve=None, volatility_strikes=None
    ), text_signature = "(first, second, kind, *, strike, expiry, exercise='european', method='choi', quantity=1.0, discount_curve=None, volatility_strikes=None)")]
    #[allow(clippy::too_many_arguments)]
    fn new(
        first: &str,
        second: &str,
        kind: &str,
        strike: f64,
        expiry: &Bound<'_, PyDate>,
        exercise: ExerciseInput<'_>,
        method: &str,
        quantity: f64,
        discount_curve: Option<String>,
        volatility_strikes: Option<HashMap<String, f64>>,
    ) -> PyResult<Self> {
        let engine = match method {
            "choi" => SpreadEngine::Choi,
            "bjerksund-stensland" => SpreadEngine::BjerksundStensland,
            "kirk" => SpreadEngine::Kirk,
            _ => {
                return Err(invalid(format!(
                    "method must be \"choi\", \"bjerksund-stensland\" or \"kirk\", got {method:?}"
                )));
            }
        };
        let (kind, expiry) = (read_kind(kind)?, read_date(expiry)?);
        let option = oxi_ito::SpreadOption::new(first, second, kind, strike, expiry);
        let option = option.map_err(raise)?.with_engine(engine);
        Ok(Self(with_terms!(option, exercise, quantity, discount_curve, volatility_strikes)))
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        format!(
            "SpreadOption({}, {}, strike={}, expiry={}, exercise={}, quantity={})",
            o.underlyings().join(" less "), o.kind(), o.strike(), o.expiry(),
            show_exercise(o.exercise_dates()), o.quantity(),
        )
    }
}
}

basket_class! {
/// An option on a weighted sum of prices.
///
/// The value is an approximation by Choi's method. In tests with two and three prices near
/// 100, it is within 0.0005 for standard deviations up to 60% at expiry. It needs the
/// correlation of every pair, from `Market.with_correlations`.
BasketOption {
    /// Create an option.
    ///
    /// `weights` holds the weight of each underlying by name. Weights and the strike can
    /// be negative. Volatilities are read at the forward of each underlying unless
    /// `volatility_strikes` gives a strike for each, by name. `exercise` is that of
    /// `RainbowOption`.
    #[new]
    #[pyo3(signature = (
        weights, kind, *, strike, expiry, exercise=ExerciseInput::default(), quantity=1.0,
        discount_curve=None, volatility_strikes=None
    ), text_signature = "(weights, kind, *, strike, expiry, exercise='european', quantity=1.0, discount_curve=None, volatility_strikes=None)")]
    #[allow(clippy::too_many_arguments)]
    fn new(
        weights: &Bound<'_, PyDict>,
        kind: &str,
        strike: f64,
        expiry: &Bound<'_, PyDate>,
        exercise: ExerciseInput<'_>,
        quantity: f64,
        discount_curve: Option<String>,
        volatility_strikes: Option<HashMap<String, f64>>,
    ) -> PyResult<Self> {
        // In the order in which they were given.
        let weights = weights
            .iter()
            .map(|(name, weight)| Ok((name.extract()?, weight.extract()?)))
            .collect::<PyResult<Vec<(String, f64)>>>()?;
        let weights: Vec<_> = weights.iter().map(|(name, w)| (&name[..], *w)).collect();
        let (kind, expiry) = (read_kind(kind)?, read_date(expiry)?);
        let option = oxi_ito::BasketOption::new(&weights, kind, strike, expiry);
        let option = option.map_err(raise)?;
        Ok(Self(with_terms!(option, exercise, quantity, discount_curve, volatility_strikes)))
    }

    /// Weights by name.
    #[getter]
    fn weights<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let dict = PyDict::new(py);
        for (name, weight) in self.0.underlyings().iter().zip(self.0.weights()) {
            dict.set_item(name, weight)?;
        }
        Ok(dict)
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        format!(
            "BasketOption({} underlyings, {}, strike={}, expiry={}, exercise={}, quantity={})",
            o.underlyings().len(), o.kind(), o.strike(), o.expiry(),
            show_exercise(o.exercise_dates()), o.quantity(),
        )
    }
}
}

/// The value of an option on several underlyings and its Greeks, for the whole quantity.
///
/// `delta`, `gamma`, `vega` and `dividend_rho` are dictionaries by underlying.
/// `cross_gamma` and `correlation` are dictionaries by pairs of them.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct BasketValue(oxi_ito::BasketValue);

impl BasketValue {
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

    fn pairs<'py>(
        &self,
        py: Python<'py>,
        f: impl Fn(&PairRisk) -> f64,
    ) -> PyResult<Bound<'py, PyDict>> {
        let dict = PyDict::new(py);
        for risk in &self.0.pairs {
            dict.set_item((&risk.first, &risk.second), f(risk))?;
        }
        Ok(dict)
    }
}

#[pymethods]
impl BasketValue {
    /// Net present value.
    #[getter]
    fn npv(&self) -> f64 {
        self.0.npv
    }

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

    /// Change in the delta of one underlying per unit of the spot price of another.
    #[getter]
    fn cross_gamma<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        self.pairs(py, |r| r.cross_gamma)
    }

    /// Change in value per unit of each volatility. Multiply by 0.01 for one percentage
    /// point.
    #[getter]
    fn vega<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        self.each(py, |r| r.vega)
    }

    /// Change in value per unit of each correlation. Multiply by 0.01 for one percentage
    /// point.
    #[getter]
    fn correlation<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        self.pairs(py, |r| r.correlation)
    }

    /// Change in value per year that passes, if nothing else changes. Divide by 365
    /// for one day.
    #[getter]
    fn theta(&self) -> f64 {
        self.0.theta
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
        format!("BasketValue(npv={}, theta={})", self.0.npv, self.0.theta)
    }
}
