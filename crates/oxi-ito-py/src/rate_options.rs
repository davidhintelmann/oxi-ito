// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Caps, floors and the volatilities of interest rates.

use oxi_ito::{
    CapQuotes, CapStrike, CapletVolatility, RateIndex, RateLimits, Tenor, VolatilityKind,
};
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDict};

use crate::instruments::from_dates;
use crate::sabr::Sabr;
use crate::volatility::{pairs, strikes_of};
use crate::{Market, invalid, label_slopes, labelled, raise, read, read_accrual, write_date};

/// One volatility, or one for each date, or for each date and strike.
#[derive(FromPyObject)]
pub(crate) enum CapletInput<'py> {
    Flat(f64),
    Table(Bound<'py, PyDict>),
}

impl CapletInput<'_> {
    pub(crate) fn read(&self) -> PyResult<CapletVolatility> {
        match self {
            Self::Flat(volatility) => CapletVolatility::flat(*volatility),
            Self::Table(table) if models_of(table) => {
                let models = pairs::<Sabr>(table)?
                    .into_iter()
                    .map(|(date, m)| (date, m.0));
                CapletVolatility::by_sabr(&models.collect::<Vec<_>>())
            }
            Self::Table(table) if strikes_of(table) => {
                let mut smiles = Vec::new();
                for (date, smile) in pairs::<Bound<'_, PyDict>>(table)? {
                    let smile: PyResult<Vec<(f64, f64)>> = smile
                        .iter()
                        .map(|(k, v)| Ok((k.extract()?, v.extract()?)))
                        .collect();
                    smiles.push((date, smile?));
                }
                CapletVolatility::by_strike(&smiles)
            }
            Self::Table(table) => CapletVolatility::by_date(&pairs(table)?),
        }
        .map_err(raise)
    }
}

/// Whether a table holds SABR models.
fn models_of(table: &Bound<'_, PyDict>) -> bool {
    table.values().iter().any(|v| v.is_instance_of::<Sabr>())
}

/// What volatilities measure. The shift need not be given again for SABR models that have one.
pub(crate) fn kind_with(
    kind: &str,
    shift: f64,
    model: Option<oxi_ito::Sabr>,
) -> PyResult<VolatilityKind> {
    match model {
        Some(model) if kind == "lognormal" && shift == 0.0 => read_kind(kind, model.shift),
        _ => read_kind(kind, shift),
    }
}

/// Volatilities of whole caps by length, or by length and strike.
pub(crate) fn read_cap_quotes(index: RateIndex, table: &Bound<'_, PyDict>) -> PyResult<CapQuotes> {
    let mut smiles = Vec::with_capacity(table.len());
    for (length, quotes) in table.iter() {
        let length: Tenor = read(&length.extract::<String>()?)?;
        let smile = if let Ok(smile) = quotes.cast::<PyDict>() {
            let one = |(strike, volatility): (Bound<'_, PyAny>, Bound<'_, PyAny>)| {
                let strike = match strike.extract::<String>() {
                    Ok(text) if text.eq_ignore_ascii_case("ATM") => CapStrike::AtTheMoney,
                    Ok(text) => {
                        return Err(invalid(format!(
                            "a strike must be a number or \"ATM\", got {text:?}"
                        )));
                    }
                    Err(_) => CapStrike::Rate(strike.extract()?),
                };
                Ok((strike, volatility.extract()?))
            };
            smile.iter().map(one).collect::<PyResult<Vec<_>>>()?
        } else {
            vec![(CapStrike::AtTheMoney, quotes.extract()?)]
        };
        smiles.push((length, smile));
    }
    CapQuotes::by_strike(index, &smiles).map_err(raise)
}

/// One strike, or one for each period.
#[derive(FromPyObject)]
enum Strikes {
    One(f64),
    Each(Vec<f64>),
}

impl Strikes {
    fn at(&self, period: usize) -> f64 {
        match self {
            Self::One(strike) => *strike,
            Self::Each(strikes) => strikes[period],
        }
    }

    fn count(&self) -> Option<usize> {
        match self {
            Self::One(_) => None,
            Self::Each(strikes) => Some(strikes.len()),
        }
    }
}

/// Strikes for all periods, or for each, if any are lists.
fn read_limits(cap: Option<&Strikes>, floor: Option<&Strikes>) -> PyResult<Vec<RateLimits>> {
    let counts = (cap.and_then(Strikes::count), floor.and_then(Strikes::count));
    let count = match counts {
        (Some(a), Some(b)) if a != b => {
            return Err(invalid(format!(
                "got {a} strikes for the cap and {b} for the floor"
            )));
        }
        (Some(0), _) | (_, Some(0)) => return Err(invalid("no strikes given".to_owned())),
        (a, b) => a.or(b).unwrap_or(1),
    };
    let one = |i| match (cap, floor) {
        (Some(cap), None) => Ok(RateLimits::Cap(cap.at(i))),
        (None, Some(floor)) => Ok(RateLimits::Floor(floor.at(i))),
        (Some(cap), Some(floor)) => Ok(RateLimits::Collar {
            cap: cap.at(i),
            floor: floor.at(i),
        }),
        (None, None) => Err(invalid("give cap, floor or both".to_owned())),
    };
    (0..count).map(one).collect()
}

pub(crate) fn read_kind(kind: &str, shift: f64) -> PyResult<VolatilityKind> {
    match kind {
        "normal" if shift == 0.0 => Ok(VolatilityKind::Normal),
        "normal" => Err(invalid(
            "a normal volatility needs no shift, because rates can be negative".to_owned(),
        )),
        "lognormal" => Ok(VolatilityKind::Lognormal { shift }),
        _ => Err(invalid(format!(
            "kind must be \"normal\" or \"lognormal\", got {kind:?}"
        ))),
    }
}

/// A cap, a floor or a collar: one option on a floating rate for each of several periods.
///
/// In every period, a cap pays what the rate exceeds the strike by, and a floor what it falls
/// short of it by. The rate is a term rate such as EURIBOR, set before the period begins, or the
/// average of overnight rates during it.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct CapFloor(pub(crate) oxi_ito::CapFloor);

#[pymethods]
impl CapFloor {
    /// Create a cap, a floor or a collar from its length.
    ///
    /// Give `cap`, `floor` or both, which are strikes. With both, the cap is bought and the floor
    /// sold. A negative `notional` means the opposite trade. A list gives each period its own
    /// strike, in the order of `periods`.
    ///
    /// Give either `trade_date`, for a start on the usual spot date, or an explicit `start`.
    /// `first_period` says whether the first period has an option. If left out, it has one, except
    /// on a term rate with a `trade_date`, where the first rate is known almost at once.
    ///
    /// `step`, `payment_lag`, `averaging`, `lookback`, `lockout` and `observation_shift` are for
    /// overnight rates and work as in `OvernightSwap`. Periods last three months if `step` is left
    /// out. Caps on SOFR typically pay two business days late, so pass `payment_lag=2` for them.
    /// Swaps usually pay 1 day late on ESTR and CORRA, 0 on SONIA, and 2 on SARON and TONA. The
    /// index's own curve discounts payments unless `discount_curve` names another.
    #[staticmethod]
    #[pyo3(signature = (tenor, *, index, cap=None, floor=None, trade_date=None, start=None,
        notional=1.0, first_period=None, discount_curve=None, step=None, payment_lag=0,
        averaging="compounded", lookback=0, lockout=0, observation_shift=false))]
    #[allow(clippy::too_many_arguments)]
    fn from_tenor(
        tenor: &str,
        index: &str,
        cap: Option<Strikes>,
        floor: Option<Strikes>,
        trade_date: Option<&Bound<'_, PyDate>>,
        start: Option<&Bound<'_, PyDate>>,
        notional: f64,
        first_period: Option<bool>,
        discount_curve: Option<String>,
        step: Option<&str>,
        payment_lag: i32,
        averaging: &str,
        lookback: i32,
        lockout: i32,
        observation_shift: bool,
    ) -> PyResult<Self> {
        let index: RateIndex = index.parse().map_err(raise)?;
        let tenor: Tenor = read(tenor)?;
        let by_period = [&cap, &floor]
            .iter()
            .any(|s| matches!(s, Some(Strikes::Each(_))));
        let each = read_limits(cap.as_ref(), floor.as_ref())?;
        let limits = each[0];
        let accrual = read_accrual(averaging, lookback, lockout, observation_shift)?;
        let mut option = from_dates(
            trade_date,
            start,
            |date| oxi_ito::CapFloor::new(index, date, tenor, limits),
            |date| oxi_ito::CapFloor::starting(index, date, tenor, limits),
        )?
        .with_notional(notional)
        .map_err(raise)?;
        if let Some(step) = step {
            option = option.with_step(read(step)?).map_err(raise)?;
        }
        if accrual != oxi_ito::OvernightAccrual::default() {
            option = option.with_accrual(accrual).map_err(raise)?;
        }
        if payment_lag != 0 {
            option = option.with_payment_lag(payment_lag).map_err(raise)?;
        }
        if let Some(included) = first_period {
            option = option.with_first_period(included).map_err(raise)?;
        }
        if by_period {
            option = option.with_period_limits(&each).map_err(raise)?;
        }
        Ok(Self(match discount_curve {
            Some(name) => option.with_discount_curve(name),
            None => option,
        }))
    }

    /// The notional.
    #[getter]
    fn notional(&self) -> f64 {
        self.0.notional()
    }

    /// First and last day of each period with an option.
    #[getter]
    fn periods<'py>(
        &self,
        py: Python<'py>,
    ) -> PyResult<Vec<(Bound<'py, PyDate>, Bound<'py, PyDate>)>> {
        let both = |(start, end)| Ok((write_date(py, start)?, write_date(py, end)?));
        self.0.periods().map(both).collect()
    }

    /// Value the options in a market.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<CapFloorValue> {
        let value = py.detach(|| self.0.price(&market.0)).map_err(raise)?;
        Ok(CapFloorValue(value))
    }

    /// Exact derivative of the NPV with respect to each quote of a curve, at the same
    /// volatilities.
    ///
    /// Values are per unit of quote; multiply by 1e-4 for one basis point of rate. `curve` can be
    /// any curve the options depend on.
    fn quote_sensitivities<'py>(
        &self,
        py: Python<'py>,
        market: &Market,
        curve: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let slopes = py.detach(|| self.0.quote_sensitivities(&market.0, curve));
        label_slopes(py, market, curve, slopes.map_err(raise)?)
    }

    /// Exact derivative of the NPV with respect to each volatility given for the index, as in
    /// `Market.caplet_volatility_quotes`. They are those of whole caps after
    /// `Market.with_cap_quotes`.
    fn volatility_sensitivities<'py>(
        &self,
        py: Python<'py>,
        market: &Market,
    ) -> PyResult<Bound<'py, PyDict>> {
        let slopes = py.detach(|| self.0.volatility_sensitivities(&market.0));
        let slopes = slopes.map_err(raise)?;
        let quotes = market.0.caplet_volatility_quotes(self.0.index());
        let labels = quotes.map_err(raise)?.into_iter().map(|q| q.0);
        labelled(py, labels.zip(slopes).collect())
    }

    /// The single volatility at which all options together are worth `price`.
    ///
    /// `kind`, `shift` and `whole_periods` work as in `Market.with_caplet_volatility`, except that
    /// `whole_periods` is true unless you change it, because volatilities of whole caps are quoted
    /// that way. Pass False for the volatility of an averaged overnight rate before its period. On
    /// EURIBOR it makes no difference. The sign of `price` follows that of the notional. A collar
    /// has no implied volatility.
    #[pyo3(signature = (market, price, *, kind="normal", shift=0.0, whole_periods=true))]
    fn implied_volatility(
        &self,
        py: Python<'_>,
        market: &Market,
        price: f64,
        kind: &str,
        shift: f64,
        whole_periods: bool,
    ) -> PyResult<f64> {
        let kind = read_kind(kind, shift)?;
        py.detach(|| {
            if whole_periods {
                self.0.implied_volatility(&market.0, price, kind)
            } else {
                self.0.implied_falling_volatility(&market.0, price, kind)
            }
        })
        .map_err(raise)
    }

    fn __repr__(&self) -> String {
        let limits = match self.0.limits() {
            [RateLimits::Cap(cap)] => format!("cap={cap}"),
            [RateLimits::Floor(floor)] => format!("floor={floor}"),
            [RateLimits::Collar { cap, floor }] => format!("cap={cap}, floor={floor}"),
            _ => "strikes by period".to_owned(),
        };
        let start = self.0.periods().next().map(|p| p.0.to_string());
        let end = self.0.periods().last().map(|p| p.1.to_string());
        format!(
            "CapFloor({} {} to {}, {limits}, notional={})",
            self.0.index(),
            start.unwrap_or_default(),
            end.unwrap_or_default(),
            self.0.notional(),
        )
    }
}

/// The value of a `CapFloor` and its Greeks, for the whole notional.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct CapFloorValue(oxi_ito::CapFloorValue);

#[pymethods]
impl CapFloorValue {
    /// Net present value.
    #[getter]
    fn npv(&self) -> f64 {
        self.0.npv
    }

    /// Strike at which a cap and a floor on these periods are worth the same, or None once every
    /// payment has been made.
    #[getter]
    fn fair_rate(&self) -> Option<f64> {
        self.0.fair_rate
    }

    /// Derivative with respect to all forward rates at once, at the same discount factors.
    /// Multiply by 1e-4 for one basis point.
    #[getter]
    fn delta(&self) -> f64 {
        self.0.delta
    }

    /// Derivative of delta with respect to all forward rates at once.
    #[getter]
    fn gamma(&self) -> f64 {
        self.0.gamma
    }

    /// Derivative with respect to all volatilities at once. Multiply by 1e-4 for one basis point
    /// of a normal volatility, or by 0.01 for one percentage point of a lognormal one.
    #[getter]
    fn vega(&self) -> f64 {
        self.0.vega
    }

    /// The options that are not settled, one period after another.
    #[getter]
    fn caplets(&self) -> Vec<CapletValue> {
        self.0.caplets.iter().copied().map(CapletValue).collect()
    }

    fn __repr__(&self) -> String {
        let v = &self.0;
        format!("CapFloorValue(npv={}, vega={})", v.npv, v.vega)
    }
}

/// The value of the option on the rate of one period.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct CapletValue(oxi_ito::CapletValue);

#[pymethods]
impl CapletValue {
    /// First day of the period.
    #[getter]
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.start)
    }

    /// Last day of the period.
    #[getter]
    fn end<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.end)
    }

    /// Day on which the rate is known.
    #[getter]
    fn last_fixing<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.last_fixing)
    }

    /// Day of payment.
    #[getter]
    fn payment<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.payment)
    }

    /// Forward rate for the period, including what is already known of it.
    #[getter]
    fn forward(&self) -> f64 {
        self.0.forward
    }

    /// Net present value.
    #[getter]
    fn npv(&self) -> f64 {
        self.0.npv
    }

    /// Derivative with respect to the forward rate.
    #[getter]
    fn delta(&self) -> f64 {
        self.0.delta
    }

    /// Derivative of delta with respect to the forward rate.
    #[getter]
    fn gamma(&self) -> f64 {
        self.0.gamma
    }

    /// Derivative with respect to volatility.
    #[getter]
    fn vega(&self) -> f64 {
        self.0.vega
    }

    fn __repr__(&self) -> String {
        let v = &self.0;
        format!("CapletValue({} to {}, npv={})", v.start, v.end, v.npv)
    }
}
