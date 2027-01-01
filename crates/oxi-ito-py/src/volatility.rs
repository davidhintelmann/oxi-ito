// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Volatility surfaces and currency pairs.

use std::sync::Arc;

use oxi_ito::{Butterfly, Date, DeltaConvention, DeltaSmile, Error, Volatility};
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDict};

use crate::{Market, invalid, raise, read, read_date, write_date};

/// One volatility, or one for each expiry, or for each expiry and strike, or a
/// function or a model.
#[derive(FromPyObject)]
pub(crate) enum VolatilityInput<'py> {
    Flat(f64),
    Table(Bound<'py, PyDict>),
    Model(PyRef<'py, Heston>),
    Custom(Bound<'py, PyAny>),
}

/// A Python function of years and strike.
#[derive(Debug)]
struct Function(Py<PyAny>);

impl oxi_ito::CustomVolatility for Function {
    fn volatility(&self, years: f64, strike: f64) -> oxi_ito::Result<f64> {
        Python::attach(|py| {
            let result = self.0.call1(py, (years, strike));
            result.and_then(|v| v.extract(py)).map_err(|e: PyErr| {
                Error::InvalidInput(format!("the volatility function failed with {e}"))
            })
        })
    }
}

pub(crate) fn pairs<'py, T>(table: &Bound<'py, PyDict>) -> PyResult<Vec<(Date, T)>>
where
    T: FromPyObjectOwned<'py>,
{
    let one = |(date, value): (Bound<'py, PyAny>, Bound<'py, PyAny>)| {
        let value = value.extract().map_err(Into::into)?;
        Ok((read_date(date.cast::<PyDate>()?)?, value))
    };
    table.iter().map(one).collect()
}

/// Whether a table holds volatilities by strike for each date.
pub(crate) fn strikes_of(table: &Bound<'_, PyDict>) -> bool {
    table.values().iter().any(|v| v.is_instance_of::<PyDict>())
}

impl VolatilityInput<'_> {
    pub(crate) fn read(&self, strikes: &str) -> PyResult<Volatility> {
        let cubic = match strikes {
            "linear" => false,
            "cubic" => true,
            _ => {
                return Err(invalid(format!(
                    "strikes must be \"linear\" or \"cubic\", got {strikes:?}"
                )));
            }
        };
        let volatility = match self {
            Self::Flat(volatility) => Volatility::flat(*volatility),
            Self::Table(table) => {
                if strikes_of(table) {
                    let mut smiles = Vec::new();
                    for (date, smile) in pairs::<Bound<'_, PyDict>>(table)? {
                        let smile: PyResult<Vec<(f64, f64)>> = smile
                            .iter()
                            .map(|(k, v)| Ok((k.extract()?, v.extract()?)))
                            .collect();
                        smiles.push((date, smile?));
                    }
                    Volatility::by_strike(&smiles)
                } else {
                    Volatility::by_expiry(&pairs(table)?)
                }
            }
            Self::Model(model) => Volatility::heston(model.0),
            Self::Custom(function) => {
                if !function.is_callable() {
                    return Err(invalid(
                        "volatility must be a number, a dictionary, a function or a Heston model"
                            .to_owned(),
                    ));
                }
                let function = Function(function.clone().unbind());
                Ok(Volatility::custom(Arc::new(function)))
            }
        };
        let volatility = volatility.map_err(raise)?;
        if cubic {
            volatility.with_cubic_strikes().map_err(raise)
        } else {
            Ok(volatility)
        }
    }
}

/// Jumps of a price at random times, for a `Heston` model.
///
/// `per_year` is how many to expect in a year. The logarithm of the price after a jump over
/// that before is normally distributed, with a `mean` such as -0.1 and a standard
/// `deviation`. Between jumps the price grows by less or more, so that they do not change
/// its forward.
#[pyclass(frozen, eq, from_py_object, module = "oxi_ito")]
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Jumps(oxi_ito::Jumps);

#[pymethods]
impl Jumps {
    #[new]
    #[pyo3(signature = (per_year, mean, deviation))]
    fn new(per_year: f64, mean: f64, deviation: f64) -> PyResult<Self> {
        let jumps = oxi_ito::Jumps {
            per_year,
            mean,
            deviation,
        };
        // Checked together with a model that is right.
        let model = oxi_ito::Heston {
            initial_variance: 0.04,
            mean_reversion: 1.0,
            long_term_variance: 0.04,
            volatility_of_variance: 0.3,
            correlation: 0.0,
            jumps: Some(jumps),
        };
        Volatility::heston(model).map_err(raise)?;
        Ok(Self(jumps))
    }

    /// How many jumps to expect in a year.
    #[getter]
    fn per_year(&self) -> f64 {
        self.0.per_year
    }

    /// Average logarithm of the price after a jump over that before.
    #[getter]
    fn mean(&self) -> f64 {
        self.0.mean
    }

    /// Standard deviation of that logarithm.
    #[getter]
    fn deviation(&self) -> f64 {
        self.0.deviation
    }

    fn __repr__(&self) -> String {
        let j = &self.0;
        format!(
            "Jumps(per_year={}, mean={}, deviation={})",
            j.per_year, j.mean, j.deviation
        )
    }
}

/// The model of Heston, in which the variance of a price moves at random. With `jumps`, it
/// is the model of Bates.
///
/// The variance starts at `initial_variance` and returns to `long_term_variance` at the
/// speed `mean_reversion`, per year. It moves by `volatility_of_variance`, with a
/// `correlation` to the price that is negative for most shares. All variances are per year:
/// 0.04 is a volatility of 20%.
///
/// Give it to `Market.with_volatility`. European options, digital options and variance swaps
/// are then worth what the model says.
///
/// With cash dividends, the model describes the price without the known value of those up to
/// an option's expiry, as quotes by strike do.
#[pyclass(frozen, eq, module = "oxi_ito")]
#[derive(PartialEq)]
pub(crate) struct Heston(pub(crate) oxi_ito::Heston);

#[pymethods]
impl Heston {
    #[new]
    #[pyo3(signature = (*, initial_variance, mean_reversion, long_term_variance,
        volatility_of_variance, correlation, jumps=None))]
    fn new(
        initial_variance: f64,
        mean_reversion: f64,
        long_term_variance: f64,
        volatility_of_variance: f64,
        correlation: f64,
        jumps: Option<Jumps>,
    ) -> PyResult<Self> {
        let model = oxi_ito::Heston {
            initial_variance,
            mean_reversion,
            long_term_variance,
            volatility_of_variance,
            correlation,
            jumps: jumps.map(|j| j.0),
        };
        Volatility::heston(model).map_err(raise)?;
        Ok(Self(model))
    }

    /// Variance now.
    #[getter]
    fn initial_variance(&self) -> f64 {
        self.0.initial_variance
    }

    /// How fast variance returns to its long-term level, per year.
    #[getter]
    fn mean_reversion(&self) -> f64 {
        self.0.mean_reversion
    }

    /// The level to which variance returns.
    #[getter]
    fn long_term_variance(&self) -> f64 {
        self.0.long_term_variance
    }

    /// How much variance moves.
    #[getter]
    fn volatility_of_variance(&self) -> f64 {
        self.0.volatility_of_variance
    }

    /// Correlation of the price and its variance.
    #[getter]
    fn correlation(&self) -> f64 {
        self.0.correlation
    }

    /// Jumps of the price, or None.
    #[getter]
    fn jumps(&self) -> Option<Jumps> {
        self.0.jumps.map(Jumps)
    }

    pub(crate) fn __repr__(&self) -> String {
        let m = &self.0;
        let jumps = self.jumps().map(|j| format!(", jumps={}", j.__repr__()));
        format!(
            "Heston(initial_variance={}, mean_reversion={}, long_term_variance={}, \
             volatility_of_variance={}, correlation={}{})",
            m.initial_variance,
            m.mean_reversion,
            m.long_term_variance,
            m.volatility_of_variance,
            m.correlation,
            jumps.unwrap_or_default()
        )
    }
}

/// Reads the quotes of one expiry: "ATM", and "25RR" and "25BF" for each delta.
fn read_smile(
    quotes: &Bound<'_, PyDict>,
    expiry: Date,
    convention: DeltaConvention,
) -> PyResult<DeltaSmile> {
    let mut money = None;
    let mut wings: Vec<(f64, Option<f64>, Option<f64>)> = Vec::new();
    for (label, value) in quotes {
        let label: String = label.extract()?;
        let value: f64 = value.extract()?;
        let upper = label.to_ascii_uppercase();
        if upper == "ATM" {
            money = Some(value);
            continue;
        }
        let reversal = upper.strip_suffix("RR");
        let level = reversal.or_else(|| upper.strip_suffix("BF"));
        let level: Option<f64> = level.and_then(|l| l.trim().parse().ok());
        let Some(level) = level else {
            return Err(invalid(format!(
                "quotes are named like \"ATM\", \"25RR\" and \"25BF\", not {label:?}"
            )));
        };
        let level = level / 100.0;
        let place = wings.iter().position(|w| w.0 == level);
        let place = place.unwrap_or_else(|| {
            wings.push((level, None, None));
            wings.len() - 1
        });
        if reversal.is_some() {
            wings[place].1 = Some(value);
        } else {
            wings[place].2 = Some(value);
        }
    }
    wings.sort_by(|a, b| b.0.total_cmp(&a.0));
    let wings: Option<Vec<_>> = wings.into_iter().map(|w| Some((w.0, w.1?, w.2?))).collect();
    let (Some(money), Some(wings)) = (money, wings) else {
        return Err(invalid(format!(
            "the smile for {expiry} needs \"ATM\", and both \"RR\" and \"BF\" for each delta"
        )));
    };
    Ok(DeltaSmile::new(expiry, convention, money, &wings))
}

/// Reads a smile by delta for each expiry or tenor.
pub(crate) fn read_smiles(
    pair: oxi_ito::FxPair,
    as_of: Date,
    smiles: &Bound<'_, PyDict>,
    butterfly: &str,
    at_the_money: &str,
    delta_convention: Option<&str>,
) -> PyResult<Volatility> {
    let butterfly = match butterfly {
        "broker" => Butterfly::Broker,
        "smile" => Butterfly::Smile,
        _ => {
            return Err(invalid(format!(
                "butterfly must be \"broker\" or \"smile\", got {butterfly:?}"
            )));
        }
    };
    let at_forward = match at_the_money {
        "delta_neutral" => false,
        "forward" => true,
        _ => {
            return Err(invalid(format!(
                "at_the_money must be \"delta_neutral\" or \"forward\", got {at_the_money:?}"
            )));
        }
    };
    let given = delta_convention
        .map(str::parse)
        .transpose()
        .map_err(raise)?;
    let mut rows = Vec::with_capacity(smiles.len());
    for (expiry, quotes) in smiles {
        let expiry = match expiry.cast::<PyDate>() {
            Ok(date) => read_date(date)?,
            Err(_) => {
                let tenor: String = expiry.extract()?;
                pair.expiry_date(as_of, read(&tenor)?).map_err(raise)?
            }
        };
        let convention = match given {
            Some(convention) => convention,
            None => pair.delta_convention(as_of, expiry).map_err(raise)?,
        };
        let smile = read_smile(quotes.cast::<PyDict>()?, expiry, convention)?;
        rows.push(if at_forward {
            smile.with_forward_at_the_money()
        } else {
            smile
        });
    }
    Volatility::by_delta(&rows)
        .and_then(|v| v.with_butterfly(butterfly))
        .map_err(raise)
}

/// Reads a delta convention, or finds that of a currency pair.
pub(crate) fn read_convention(
    market: &Market,
    underlying: &str,
    expiry: Date,
    convention: Option<&str>,
) -> PyResult<DeltaConvention> {
    if let Some(name) = convention {
        return name.parse().map_err(raise);
    }
    let found = market.0.underlying(underlying).map_err(raise)?;
    let pair = found.pair().ok_or_else(|| {
        invalid(format!(
            "{underlying:?} is not a currency pair, so give a delta convention"
        ))
    })?;
    pair.delta_convention(market.0.as_of(), expiry)
        .map_err(raise)
}

/// A place where option prices from a volatility surface allow a riskless profit.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct Arbitrage(pub(crate) oxi_ito::Arbitrage);

#[pymethods]
impl Arbitrage {
    /// "butterfly" if prices at one expiry imply a negative probability, or
    /// "calendar" if total variance falls from the expiry before.
    #[getter]
    fn kind(&self) -> String {
        self.0.kind.to_string()
    }

    /// The expiry date, or the later of the two.
    #[getter]
    fn expiry<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.expiry)
    }

    /// The strike, or the middle one of three.
    #[getter]
    fn strike(&self) -> f64 {
        self.0.strike
    }

    fn __repr__(&self) -> String {
        let a = &self.0;
        format!("Arbitrage({}, {}, strike={})", a.kind, a.expiry, a.strike)
    }
}

/// Two currencies in the order in which the market quotes them, such as "EURUSD",
/// with the dates and conventions of their options.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct FxPair(oxi_ito::FxPair);

#[pymethods]
impl FxPair {
    /// Read a pair of EUR, GBP, USD, CAD, CHF and JPY, such as "EURUSD".
    #[new]
    fn new(name: &str) -> PyResult<Self> {
        name.parse().map(Self).map_err(raise)
    }

    /// The currency that is bought and sold.
    #[getter]
    fn base(&self) -> String {
        self.0.base().to_string()
    }

    /// The currency in which it is priced.
    #[getter]
    fn quote(&self) -> String {
        self.0.quote().to_string()
    }

    /// The currency in which option premiums are usually paid.
    #[getter]
    fn premium_currency(&self) -> String {
        self.0.premium_currency().to_string()
    }

    /// Day on which currencies bought on `trade_date` are exchanged. For an
    /// option's expiry date, this is its delivery date.
    fn spot_date<'py>(
        &self,
        py: Python<'py>,
        trade_date: &Bound<'py, PyDate>,
    ) -> PyResult<Bound<'py, PyDate>> {
        let date = self.0.spot_date(read_date(trade_date)?).map_err(raise)?;
        write_date(py, date)
    }

    /// Expiry date of an option quoted for a tenor, such as "1W" or "3M".
    fn expiry_date<'py>(
        &self,
        py: Python<'py>,
        trade_date: &Bound<'py, PyDate>,
        tenor: &str,
    ) -> PyResult<Bound<'py, PyDate>> {
        let date = self.0.expiry_date(read_date(trade_date)?, read(tenor)?);
        write_date(py, date.map_err(raise)?)
    }

    /// The delta in which the market quotes volatilities for an expiry: "spot" up
    /// to one year and "forward" after that, with "_premium_adjusted" added if the
    /// premium is paid in the base currency.
    fn delta_convention(
        &self,
        trade_date: &Bound<'_, PyDate>,
        expiry: &Bound<'_, PyDate>,
    ) -> PyResult<String> {
        let found = self
            .0
            .delta_convention(read_date(trade_date)?, read_date(expiry)?);
        Ok(found.map_err(raise)?.to_string())
    }

    fn __str__(&self) -> String {
        self.0.to_string()
    }

    fn __repr__(&self) -> String {
        format!("FxPair({:?})", self.0.to_string())
    }
}
