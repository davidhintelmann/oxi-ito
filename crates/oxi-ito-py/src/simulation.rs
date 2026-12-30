// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Values by simulation.

use oxi_ito::PricingEngine;
use pyo3::prelude::*;

use crate::options::{DigitalOption, EuropeanOption, PayoffOption};
use crate::{Market, invalid, raise};

/// Values options by simulating paths of the price.
///
/// Every value comes with a standard error. A seed always gives the same result, to the
/// last bit, on every platform and for any number of threads.
///
/// `EuropeanOption`, `DigitalOption` and `PayoffOption` can be simulated, unless they can be
/// exercised before expiry. The function of a `PayoffOption` is called once for every 1,024
/// paths or fewer.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct MonteCarlo(oxi_ito::MonteCarloEngine);

/// Options that can be simulated.
#[derive(FromPyObject)]
enum Simulated<'py> {
    European(Bound<'py, EuropeanOption>),
    Digital(Bound<'py, DigitalOption>),
    Payoff(Bound<'py, PayoffOption>),
}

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
    #[new]
    #[pyo3(signature = (*, paths=65536, seed=42, standard_error=None, method="sobol",
        local_volatility=false, steps_per_year=50))]
    fn new(
        paths: usize,
        seed: u64,
        standard_error: Option<f64>,
        method: &str,
        local_volatility: bool,
        steps_per_year: usize,
    ) -> PyResult<Self> {
        let engine = oxi_ito::MonteCarloEngine::default().with_seed(seed);
        let mut engine = match standard_error {
            Some(error) => engine.with_accuracy(error, paths),
            None => engine.with_paths(paths),
        }
        .and_then(|e| e.with_steps_per_year(steps_per_year))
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

    /// Steps per year with local volatility.
    #[getter]
    fn steps_per_year(&self) -> usize {
        self.0.steps_per_year()
    }

    /// Value an option in a market.
    fn price(
        &self,
        py: Python<'_>,
        option: Simulated<'_>,
        market: &Market,
    ) -> PyResult<SimulatedValue> {
        let (engine, market) = (&self.0, &market.0);
        let value = match &option {
            Simulated::European(o) => {
                let option = &o.get().0;
                py.detach(|| engine.price(option, market))
            }
            Simulated::Digital(o) => {
                let option = &o.get().0;
                py.detach(|| engine.price(option, market))
            }
            Simulated::Payoff(o) => {
                let option = &o.get().0;
                py.detach(|| engine.price(option, market))
            }
        };
        value.map(SimulatedValue).map_err(raise)
    }

    fn __repr__(&self) -> String {
        let error = self.0.accuracy();
        format!(
            "MonteCarlo(paths={}, seed={}, standard_error={}, method='{}', \
             local_volatility={}, steps_per_year={})",
            self.0.paths(),
            self.0.seed(),
            error.map_or("None".to_owned(), |e| e.to_string()),
            self.method(),
            if self.0.uses_local_volatility() {
                "True"
            } else {
                "False"
            },
            self.0.steps_per_year(),
        )
    }
}

/// The value of an option from a simulation, for the whole quantity.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct SimulatedValue(oxi_ito::SimulatedValue);

#[pymethods]
impl SimulatedValue {
    /// Net present value.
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

    fn __repr__(&self) -> String {
        format!(
            "SimulatedValue(npv={}, standard_error={}, paths={})",
            self.0.npv, self.0.standard_error, self.0.paths
        )
    }
}
