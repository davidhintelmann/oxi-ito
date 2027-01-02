// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Swaptions and the volatilities of swap rates.

use oxi_ito::{
    RateIndex, RateSwap, Side, SwaptionExpiry, SwaptionSettlement, SwaptionStrike,
    SwaptionVolatility, Tenor,
};
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDict};

use crate::rate_options::{kind_with, read_kind};
use crate::sabr::Sabr;
use crate::{
    Market, OvernightSwap, TermSwap, invalid, label_slopes, labelled, raise, read, read_date,
    write_date,
};

/// One volatility, or a table by expiry and length of the swap.
#[derive(FromPyObject)]
pub(crate) enum SwaptionInput<'py> {
    Flat(f64),
    Table(Bound<'py, PyDict>),
}

type Rows = Vec<(SwaptionExpiry, Vec<(Tenor, Vec<(SwaptionStrike, f64)>)>)>;

fn read_strike(strike: &Bound<'_, PyAny>) -> PyResult<SwaptionStrike> {
    match strike.extract::<String>() {
        Ok(text) => text.parse().map_err(raise),
        Err(_) => Ok(SwaptionStrike::Rate(strike.extract()?)),
    }
}

/// Volatilities by expiry, length of the swap and strike. One without strikes is at the money.
fn read_table(table: &Bound<'_, PyDict>) -> PyResult<Rows> {
    let mut rows = Vec::with_capacity(table.len());
    for (expiry, lengths) in table.iter() {
        let expiry = read_expiry(&expiry)?;
        let mut row = Vec::new();
        for (length, smile) in lengths.cast::<PyDict>()?.iter() {
            let smile = if let Ok(smile) = smile.cast::<PyDict>() {
                let one = |(k, v): (Bound<'_, PyAny>, Bound<'_, PyAny>)| {
                    Ok((read_strike(&k)?, v.extract()?))
                };
                smile.iter().map(one).collect::<PyResult<Vec<_>>>()?
            } else {
                vec![(SwaptionStrike::AT_THE_MONEY, smile.extract()?)]
            };
            row.push((read(&length.extract::<String>()?)?, smile));
        }
        rows.push((expiry, row));
    }
    Ok(rows)
}

/// SABR models by expiry and length of the swap. None if the table has volatilities instead.
#[allow(clippy::type_complexity)]
fn read_models(
    table: &Bound<'_, PyDict>,
) -> PyResult<Option<Vec<(SwaptionExpiry, Vec<(Tenor, oxi_ito::Sabr)>)>>> {
    let mut rows = Vec::with_capacity(table.len());
    for (expiry, lengths) in table.iter() {
        let lengths = lengths.cast::<PyDict>()?;
        if !lengths.values().iter().any(|v| v.is_instance_of::<Sabr>()) {
            return Ok(None);
        }
        let mut row = Vec::with_capacity(lengths.len());
        for (length, model) in lengths.iter() {
            let model: Sabr = model.extract().map_err(PyErr::from)?;
            row.push((read(&length.extract::<String>()?)?, model.0));
        }
        rows.push((read_expiry(&expiry)?, row));
    }
    Ok(Some(rows))
}

fn read_expiry(expiry: &Bound<'_, PyAny>) -> PyResult<SwaptionExpiry> {
    match expiry.cast::<PyDate>() {
        Ok(date) => Ok(SwaptionExpiry::On(read_date(date)?)),
        Err(_) => Ok(SwaptionExpiry::After(read(&expiry.extract::<String>()?)?)),
    }
}

impl SwaptionInput<'_> {
    pub(crate) fn read(
        &self,
        smiles: Option<&Bound<'_, PyDict>>,
        kind: &str,
        shift: f64,
        day_count: &str,
    ) -> PyResult<SwaptionVolatility> {
        let volatility = match self {
            Self::Flat(volatility) => SwaptionVolatility::flat(*volatility),
            Self::Table(table) => match read_models(table)? {
                Some(models) => SwaptionVolatility::by_sabr(&models),
                None => SwaptionVolatility::by_strike(&read_table(table)?),
            },
        };
        let volatility = volatility.map_err(raise)?;
        let model = volatility.sabr_models().first().map(|m| m.2);
        let kind = kind_with(kind, shift, model)?;
        let volatility = (volatility.with_kind(kind))
            .and_then(|v| v.with_day_count(day_count.parse()?))
            .map_err(raise)?;
        match smiles {
            Some(smiles) => volatility.with_smiles(&read_table(smiles)?).map_err(raise),
            None => Ok(volatility),
        }
    }
}

fn read_settlement(name: &str) -> PyResult<SwaptionSettlement> {
    match name {
        "delivery" => Ok(SwaptionSettlement::Delivery),
        "cash" => Ok(SwaptionSettlement::CollateralizedCash),
        "par_yield" => Ok(SwaptionSettlement::ParYieldCash),
        _ => Err(invalid(format!(
            "settlement must be \"delivery\", \"cash\" or \"par_yield\", got {name:?}"
        ))),
    }
}

/// A swap of either kind.
#[derive(FromPyObject)]
pub(crate) enum AnySwap<'py> {
    Overnight(Bound<'py, OvernightSwap>),
    Term(Bound<'py, TermSwap>),
}

impl AnySwap<'_> {
    pub(crate) fn read(&self) -> RateSwap {
        match self {
            Self::Overnight(swap) => swap.get().0.clone().into(),
            Self::Term(swap) => swap.get().0.clone().into(),
        }
    }
}

/// An option to enter a swap on one date.
///
/// An option on a swap that pays the fixed rate is called a payer swaption, and gains when rates
/// rise. One on a swap that receives it is a receiver swaption. The strike is the fixed rate.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct Swaption(pub(crate) oxi_ito::Swaption);

#[pymethods]
impl Swaption {
    /// Create an option on an `OvernightSwap` or a `TermSwap` that starts on `expiry` or later.
    ///
    /// The swap's notional is that of the option. A negative one means that the option was sold,
    /// and does not exchange the legs.
    ///
    /// `settlement` is "delivery" for the swap itself; "cash" for its value with payments
    /// discounted as a clearing house does, which ISDA calls collateralized cash price; or
    /// "par_yield" for payments discounted at the swap rate, which was usual in euros until
    /// November 2018.
    #[new]
    #[pyo3(signature = (swap, *, expiry, settlement="delivery"))]
    fn new(swap: AnySwap<'_>, expiry: &Bound<'_, PyDate>, settlement: &str) -> PyResult<Self> {
        let option = oxi_ito::Swaption::new(swap.read(), read_date(expiry)?).map_err(raise)?;
        Ok(Self(option.with_settlement(read_settlement(settlement)?)))
    }

    /// Create an option from its time to expiry and the length of its swap, such as "5Y" and
    /// "10Y".
    ///
    /// Expiry is counted from `trade_date`, and the swap starts on the usual spot date after it.
    /// The holder can pay `fixed_rate`, or receive it if `receive_fixed` is true. Call
    /// `at_the_money` for the forward rate of a market. Payments are discounted on the index's own
    /// curve unless `discount_curve` names another. `payment_lag` is for overnight swaps.
    ///
    /// For other terms, build the swap from the result of `dates`.
    #[staticmethod]
    #[pyo3(signature = (expiry, length, *, index, trade_date, fixed_rate=0.0, notional=1.0,
        receive_fixed=false, discount_curve=None, payment_lag=0, settlement="delivery"))]
    #[allow(clippy::too_many_arguments)]
    fn from_tenors(
        expiry: &str,
        length: &str,
        index: &str,
        trade_date: &Bound<'_, PyDate>,
        fixed_rate: f64,
        notional: f64,
        receive_fixed: bool,
        discount_curve: Option<String>,
        payment_lag: i32,
        settlement: &str,
    ) -> PyResult<Self> {
        let index: RateIndex = index.parse().map_err(raise)?;
        let (expiry, length, trade_date) = (read(expiry)?, read(length)?, read_date(trade_date)?);
        let option = match index {
            RateIndex::Overnight(index) => oxi_ito::Swaption::dates(index, trade_date, expiry)
                .and_then(|(expiry, start)| {
                    let swap = oxi_ito::OvernightSwap::starting(index, start, length)?;
                    oxi_ito::Swaption::new(swap.with_payment_lag(payment_lag)?, expiry)
                }),
            _ if payment_lag != 0 => {
                return Err(invalid(format!(
                    "a payment lag applies to overnight rates, not to {index}"
                )));
            }
            _ => oxi_ito::Swaption::from_tenors(index, trade_date, expiry, length),
        };
        let side = if receive_fixed {
            Side::ReceiveFixed
        } else {
            Side::PayFixed
        };
        let option = option
            .and_then(|o| o.with_fixed_rate(fixed_rate))
            .and_then(|o| o.with_notional(notional))
            .map_err(raise)?
            .with_side(side)
            .with_settlement(read_settlement(settlement)?);
        Ok(Self(match discount_curve {
            Some(name) => option.with_discount_curve(name),
            None => option,
        }))
    }

    /// The expiry date of an option traded on a date, and the start of its swap.
    #[staticmethod]
    #[pyo3(signature = (expiry, *, index, trade_date))]
    fn dates<'py>(
        py: Python<'py>,
        expiry: &str,
        index: &str,
        trade_date: &Bound<'py, PyDate>,
    ) -> PyResult<(Bound<'py, PyDate>, Bound<'py, PyDate>)> {
        let index: RateIndex = index.parse().map_err(raise)?;
        let dates = oxi_ito::Swaption::dates(index, read_date(trade_date)?, read(expiry)?);
        let (expiry, start) = dates.map_err(raise)?;
        Ok((write_date(py, expiry)?, write_date(py, start)?))
    }

    /// The same option with the fixed rate at which its swap is worth zero in a market.
    fn at_the_money(&self, py: Python<'_>, market: &Market) -> PyResult<Self> {
        let option = py.detach(|| self.0.at_the_money(&market.0));
        option.map(Self).map_err(raise)
    }

    /// The day on which the option can be exercised.
    #[getter]
    fn expiry<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.expiry())
    }

    /// The first day of the swap.
    #[getter]
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.swap().fixed_schedule().dates()[0])
    }

    /// The fixed rate of the swap, which is the strike.
    #[getter]
    fn fixed_rate(&self) -> f64 {
        self.0.swap().fixed_rate()
    }

    /// The notional.
    #[getter]
    fn notional(&self) -> f64 {
        self.0.swap().notional()
    }

    /// Value the option in a market.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<SwaptionValue> {
        let value = py.detach(|| self.0.price(&market.0)).map_err(raise)?;
        Ok(SwaptionValue(value))
    }

    /// Exact derivative of the NPV with respect to each quote of a curve, for the same volatility
    /// quotes.
    ///
    /// Values are per unit of quote; multiply by 1e-4 for one basis point of rate. `curve` can be
    /// any curve the swap depends on. If volatility was given by distance from the forward rate,
    /// it moves with that rate, which is included here but not in `SwaptionValue.delta`.
    fn quote_sensitivities<'py>(
        &self,
        py: Python<'py>,
        market: &Market,
        curve: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let slopes = py.detach(|| self.0.quote_sensitivities(&market.0, curve));
        label_slopes(py, market, curve, slopes.map_err(raise)?)
    }

    /// Exact derivative of the NPV with respect to each volatility given for swaps on the index,
    /// as in `Market.swaption_volatility_quotes`.
    fn volatility_sensitivities<'py>(
        &self,
        py: Python<'py>,
        market: &Market,
    ) -> PyResult<Bound<'py, PyDict>> {
        let slopes = py.detach(|| self.0.volatility_sensitivities(&market.0));
        let slopes = slopes.map_err(raise)?;
        let surface = market.0.swaption_volatility_surface(self.0.swap().index());
        let labels = surface.map_err(raise)?.quotes().into_iter().map(|q| q.0);
        labelled(py, labels.zip(slopes).collect())
    }

    /// The volatility at which the option is worth `price`.
    ///
    /// `kind` and `shift` work as in `Market.with_swaption_volatility`. The sign of `price` follows
    /// that of the notional. Multiply a premium that is paid when the swap starts by the discount
    /// factor to that date first.
    #[pyo3(signature = (market, price, *, kind="normal", shift=0.0))]
    fn implied_volatility(
        &self,
        py: Python<'_>,
        market: &Market,
        price: f64,
        kind: &str,
        shift: f64,
    ) -> PyResult<f64> {
        let kind = read_kind(kind, shift)?;
        py.detach(|| self.0.implied_volatility(&market.0, price, kind))
            .map_err(raise)
    }

    fn __repr__(&self) -> String {
        let swap = self.0.swap();
        let dates = swap.fixed_schedule().dates();
        let side = match swap.side() {
            Side::PayFixed => "pay",
            Side::ReceiveFixed => "receive",
        };
        format!(
            "Swaption(expiry {}, {side} {} on {} {} to {}, notional={})",
            self.0.expiry(),
            swap.fixed_rate(),
            swap.index(),
            dates[0],
            dates[dates.len() - 1],
            swap.notional(),
        )
    }
}

/// The value of a `Swaption` and its Greeks, for the whole notional.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct SwaptionValue(oxi_ito::SwaptionValue);

#[pymethods]
impl SwaptionValue {
    /// Net present value.
    #[getter]
    fn npv(&self) -> f64 {
        self.0.npv
    }

    /// The same value as a premium paid when the swap starts, which is how dealers often quote it.
    #[getter]
    fn forward_premium(&self) -> f64 {
        self.0.forward_premium
    }

    /// Forward rate of the swap, without any spread on its floating rate, or None after expiry.
    #[getter]
    fn forward(&self) -> Option<f64> {
        self.0.forward
    }

    /// Fixed rate less what the spread is worth, which is what the forward rate is compared to.
    #[getter]
    fn strike(&self) -> f64 {
        self.0.strike
    }

    /// Value of one unit of rate paid on the fixed dates, as the settlement measures it.
    #[getter]
    fn annuity(&self) -> f64 {
        self.0.annuity
    }

    /// Volatility of the forward rate at this strike. Zero from the expiry date on.
    #[getter]
    fn volatility(&self) -> f64 {
        self.0.volatility
    }

    /// Derivative with respect to the forward rate, at the same discount factors and volatility.
    /// Multiply by 1e-4 for one basis point.
    #[getter]
    fn delta(&self) -> f64 {
        self.0.delta
    }

    /// Derivative of delta with respect to the forward rate.
    #[getter]
    fn gamma(&self) -> f64 {
        self.0.gamma
    }

    /// Derivative with respect to volatility. Multiply by 1e-4 for one basis point of a normal
    /// volatility, or by 0.01 for one percentage point of a lognormal one.
    #[getter]
    fn vega(&self) -> f64 {
        self.0.vega
    }

    fn __repr__(&self) -> String {
        let v = &self.0;
        format!(
            "SwaptionValue(npv={}, delta={}, vega={})",
            v.npv, v.delta, v.vega
        )
    }
}
