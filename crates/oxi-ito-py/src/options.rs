// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Options.

use numpy::{IntoPyArray, PyArrayDyn, PyArrayMethods, PyReadonlyArrayDyn};
use oxi_ito::{Barrier, Error, OptionKind, Payout, PricingEngine};
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDict, PyFloat, PyTuple};

use crate::volatility::read_convention;
use crate::{Market, invalid, label_slopes, labelled, raise, read_date, write_date};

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
        label_volatility_slopes(py, market, self.0.underlying(), slopes)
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

/// Declares the class of an option, with what every option has. The methods given are
/// those of this class alone.
macro_rules! option_class {
    ($(#[$doc:meta])* $name:ident { $($own:tt)* }) => {
        $(#[$doc])*
        #[pyclass(frozen, module = "oxi_ito")]
        pub(crate) struct $name(pub(crate) oxi_ito::$name);

        #[pymethods]
        impl $name {
            $($own)*

            /// Name of the underlying.
            #[getter]
            fn underlying(&self) -> &str {
                self.0.underlying()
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
                label_volatility_slopes(py, market, self.0.underlying(), slopes)
            }
        }
    };
}

fn label_volatility_slopes<'py>(
    py: Python<'py>,
    market: &Market,
    underlying: &str,
    slopes: oxi_ito::Result<Vec<f64>>,
) -> PyResult<Bound<'py, PyDict>> {
    let slopes = slopes.map_err(raise)?;
    let surface = market.0.volatility_surface(underlying).map_err(raise)?;
    let labels = surface.quotes().into_iter().map(|q| q.0);
    labelled(py, labels.zip(slopes).collect())
}

/// Sets the terms that every option has.
macro_rules! with_terms {
    ($option:expr, $quantity:expr, $discount_curve:expr) => {{
        let option = $option.with_quantity($quantity).map_err(raise)?;
        match $discount_curve {
            Some(name) => option.with_discount_curve(name),
            None => option,
        }
    }};
}

/// An amount of money, or "asset".
#[derive(FromPyObject, IntoPyObject)]
enum PayoutValue {
    Cash(f64),
    Asset(String),
}

impl PayoutValue {
    fn read(self) -> PyResult<Payout> {
        match self {
            Self::Cash(amount) => Ok(Payout::Cash(amount)),
            Self::Asset(text) if text == "asset" => Ok(Payout::Asset),
            Self::Asset(text) => Err(invalid(format!(
                "payout must be an amount or \"asset\", got {text:?}"
            ))),
        }
    }

    fn write(payout: Payout) -> Self {
        match payout {
            Payout::Cash(amount) => Self::Cash(amount),
            Payout::Asset => Self::Asset("asset".to_owned()),
        }
    }
}

fn read_barrier(lower: Option<f64>, upper: Option<f64>, watched: &str) -> PyResult<Barrier> {
    let barrier = match (lower, upper) {
        (Some(lower), Some(upper)) => Barrier::outside(lower, upper),
        (Some(level), None) => Barrier::below(level),
        (None, Some(level)) => Barrier::above(level),
        (None, None) => return Err(invalid("give a lower or an upper barrier, or both".into())),
    };
    let barrier = barrier.map_err(raise)?;
    match watched {
        "continuously" => Ok(barrier),
        "daily" => Ok(barrier.watched_daily()),
        _ => Err(invalid(format!(
            "watched must be \"continuously\" or \"daily\", got {watched:?}"
        ))),
    }
}

fn write_watched(barrier: Barrier) -> &'static str {
    if barrier.is_watched_daily() {
        "daily"
    } else {
        "continuously"
    }
}

/// Reads whether something is paid at expiry rather than on a touch.
fn read_at_expiry(name: &str, paid: &str) -> PyResult<bool> {
    match paid {
        "touch" => Ok(false),
        "expiry" => Ok(true),
        _ => Err(invalid(format!(
            "{name} must be \"touch\" or \"expiry\", got {paid:?}"
        ))),
    }
}

fn write_paid(at_expiry: bool) -> &'static str {
    if at_expiry { "expiry" } else { "touch" }
}

fn describe(barrier: Barrier) -> String {
    let level = |x: Option<f64>| x.map_or_else(|| "None".to_owned(), |x| x.to_string());
    let (lower, upper) = (level(barrier.lower()), level(barrier.upper()));
    format!("lower={lower}, upper={upper}")
}

option_class! {
/// An option that can be exercised on any day up to its expiry date.
///
/// The market needs an underlying of this name with a volatility. On a currency pair,
/// exercise settles on the spot date of the day of exercise.
AmericanOption {
    /// Create an option.
    ///
    /// Arguments are those of `EuropeanOption`.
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
        let (kind, expiry) = (read_kind(kind)?, read_date(expiry)?);
        let option = oxi_ito::AmericanOption::new(underlying, kind, strike, expiry);
        Ok(Self(with_terms!(option.map_err(raise)?, quantity, discount_curve)))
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

    /// Value the option in a market, by the method of Andersen, Lake and Offengenden.
    ///
    /// Values are within a millionth of the strike for expiries up to ten years.
    /// `precise=True` is about a hundred times more accurate and six times slower.
    #[pyo3(signature = (market, *, precise=false))]
    fn price(&self, py: Python<'_>, market: &Market, precise: bool) -> PyResult<OptionValue> {
        let engine = if precise {
            oxi_ito::AmericanEngine::precise()
        } else {
            oxi_ito::AmericanEngine::default()
        };
        let value = py.detach(|| engine.price(&self.0, &market.0));
        value.map(OptionValue).map_err(raise)
    }

    /// The volatility at which one option, bought, is worth `price`.
    ///
    /// The price must be above the value of exercising at once, which implies no
    /// volatility. Time to expiry is measured as the market's volatility for the
    /// underlying measures it, or in ACT/365F if it has none.
    fn implied_volatility(&self, py: Python<'_>, market: &Market, price: f64) -> PyResult<f64> {
        py.detach(|| self.0.implied_volatility(&market.0, price))
            .map_err(raise)
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        format!(
            "AmericanOption({} {}, strike={}, expiry={}, quantity={})",
            o.underlying(), o.kind(), o.strike(), o.expiry(), o.quantity(),
        )
    }
}
}

option_class! {
/// An option that pays a set amount, or the underlying, if the price is beyond the
/// strike at expiry.
///
/// A call pays above the strike and a put below. Its value takes the slope of a smile
/// into account. For an option that pays when a level is touched, see `TouchOption`.
DigitalOption {
    /// Create an option.
    ///
    /// `payout` is an amount of money for each unit of `quantity`, or "asset" for one unit
    /// of the underlying. Other arguments are those of `EuropeanOption`.
    #[new]
    #[pyo3(signature = (
        underlying, kind, *, strike, expiry, payout=PayoutValue::Cash(1.0), quantity=1.0,
        discount_curve=None
    ), text_signature = "(underlying, kind, *, strike, expiry, payout=1.0, quantity=1.0, discount_curve=None)")]
    fn new(
        underlying: &str,
        kind: &str,
        strike: f64,
        expiry: &Bound<'_, PyDate>,
        payout: PayoutValue,
        quantity: f64,
        discount_curve: Option<String>,
    ) -> PyResult<Self> {
        let (kind, expiry, payout) = (read_kind(kind)?, read_date(expiry)?, payout.read()?);
        let option = oxi_ito::DigitalOption::new(underlying, kind, strike, expiry, payout);
        Ok(Self(with_terms!(option.map_err(raise)?, quantity, discount_curve)))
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

    /// The amount it pays, or "asset".
    #[getter]
    fn payout(&self) -> PayoutValue {
        PayoutValue::write(self.0.payout())
    }

    /// Value the option in a market, in closed form.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<OptionValue> {
        let value = py.detach(|| self.0.price(&market.0));
        value.map(OptionValue).map_err(raise)
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        format!(
            "DigitalOption({} {}, strike={}, expiry={}, payout={}, quantity={})",
            o.underlying(), o.kind(), o.strike(), o.expiry(), o.payout(), o.quantity(),
        )
    }
}
}

option_class! {
/// A European option that starts or ends when the price of its underlying touches a
/// barrier.
///
/// It does not know past prices. If a barrier was touched before the market date, a
/// knock-in has become a `EuropeanOption` and a knock-out has ended.
///
/// One volatility is used, that of the strike. With a pronounced smile, market prices
/// differ.
BarrierOption {
    /// Create an option.
    ///
    /// `kind` is "call" or "put". `knock` is "in" for an option that starts when a barrier
    /// is touched and "out" for one that ends. Give a `lower` barrier, an `upper` one, or
    /// both.
    ///
    /// `rebate` is paid for each unit if the option ends or never starts. A knock-out
    /// pays it at once with `rebate_paid="touch"` and at expiry with "expiry"; a knock-in
    /// always pays it at expiry.
    ///
    /// Barriers are watched "continuously" or "daily". Daily means once each weekday, and
    /// values are then approximate.
    #[new]
    #[pyo3(signature = (
        underlying, kind, knock, *, strike, expiry, lower=None, upper=None, rebate=0.0,
        rebate_paid="touch", watched="continuously", quantity=1.0, discount_curve=None
    ))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        underlying: &str,
        kind: &str,
        knock: &str,
        strike: f64,
        expiry: &Bound<'_, PyDate>,
        lower: Option<f64>,
        upper: Option<f64>,
        rebate: f64,
        rebate_paid: &str,
        watched: &str,
        quantity: f64,
        discount_curve: Option<String>,
    ) -> PyResult<Self> {
        let (kind, expiry) = (read_kind(kind)?, read_date(expiry)?);
        let knock = knock.parse().map_err(raise)?;
        let barrier = read_barrier(lower, upper, watched)?;
        let option = oxi_ito::BarrierOption::new(underlying, kind, strike, expiry, knock, barrier)
            .and_then(|o| o.with_rebate(rebate))
            .map_err(raise)?;
        let option = if read_at_expiry("rebate_paid", rebate_paid)? {
            option.with_rebate_at_expiry()
        } else {
            option
        };
        Ok(Self(with_terms!(option, quantity, discount_curve)))
    }

    /// "call" or "put".
    #[getter]
    fn kind(&self) -> String {
        self.0.kind().to_string()
    }

    /// "in" or "out".
    #[getter]
    fn knock(&self) -> String {
        self.0.knock().to_string()
    }

    /// The strike.
    #[getter]
    fn strike(&self) -> f64 {
        self.0.strike()
    }

    /// The barrier below the price, if there is one.
    #[getter]
    fn lower(&self) -> Option<f64> {
        self.0.barrier().lower()
    }

    /// The barrier above the price, if there is one.
    #[getter]
    fn upper(&self) -> Option<f64> {
        self.0.barrier().upper()
    }

    /// Amount paid for each unit if the option ends or never starts.
    #[getter]
    fn rebate(&self) -> f64 {
        self.0.rebate()
    }

    /// When the rebate is paid: "touch" or "expiry".
    #[getter]
    fn rebate_paid(&self) -> &'static str {
        write_paid(self.0.is_rebate_at_expiry())
    }

    /// "continuously" or "daily".
    #[getter]
    fn watched(&self) -> &'static str {
        write_watched(self.0.barrier())
    }

    /// Value the option in a market, in closed form.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<OptionValue> {
        let value = py.detach(|| self.0.price(&market.0));
        value.map(OptionValue).map_err(raise)
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        format!(
            "BarrierOption({} {} knock-{}, strike={}, expiry={}, {}, quantity={})",
            o.underlying(), o.kind(), o.knock(), o.strike(), o.expiry(), describe(o.barrier()),
            o.quantity(),
        )
    }
}
}

option_class! {
/// An option that pays if a barrier is touched before expiry, or if none is.
///
/// With two barriers these are known as double one-touch and double no-touch options.
/// It does not know past prices: if a barrier was touched before the market date, the
/// outcome is already certain.
///
/// One volatility is used, that of the barrier, or of the geometric mean of two. With a
/// pronounced smile, market prices differ.
TouchOption {
    /// Create an option.
    ///
    /// `pays_on` is "one_touch" or "no_touch". Give a `lower` barrier, an `upper` one, or
    /// both. `payout` is an amount of money for each unit of `quantity`, or "asset" for one
    /// unit of the underlying.
    ///
    /// `paid` is "touch" for payment when a barrier is touched, which is usual for
    /// "one_touch", or "expiry". A "no_touch" option pays at expiry.
    ///
    /// Barriers are watched "continuously" or "daily". Daily means once each weekday, and
    /// values are then approximate.
    #[new]
    #[pyo3(signature = (
        underlying, pays_on, *, expiry, lower=None, upper=None, payout=PayoutValue::Cash(1.0),
        paid=None, watched="continuously", quantity=1.0, discount_curve=None
    ), text_signature = "(underlying, pays_on, *, expiry, lower=None, upper=None, payout=1.0, paid=None, watched='continuously', quantity=1.0, discount_curve=None)")]
    #[allow(clippy::too_many_arguments)]
    fn new(
        underlying: &str,
        pays_on: &str,
        expiry: &Bound<'_, PyDate>,
        lower: Option<f64>,
        upper: Option<f64>,
        payout: PayoutValue,
        paid: Option<&str>,
        watched: &str,
        quantity: f64,
        discount_curve: Option<String>,
    ) -> PyResult<Self> {
        let (expiry, payout) = (read_date(expiry)?, payout.read()?);
        let barrier = read_barrier(lower, upper, watched)?;
        let at_expiry = paid.map(|p| read_at_expiry("paid", p)).transpose()?;
        let option = match pays_on {
            "one_touch" => oxi_ito::TouchOption::one_touch(underlying, barrier, expiry, payout),
            "no_touch" if at_expiry == Some(false) => {
                return Err(invalid("a no_touch option can only be paid at expiry".into()));
            }
            "no_touch" => oxi_ito::TouchOption::no_touch(underlying, barrier, expiry, payout),
            _ => {
                return Err(invalid(format!(
                    "pays_on must be \"one_touch\" or \"no_touch\", got {pays_on:?}"
                )));
            }
        };
        let mut option = option.map_err(raise)?;
        if at_expiry == Some(true) {
            option = option.paid_at_expiry();
        }
        Ok(Self(with_terms!(option, quantity, discount_curve)))
    }

    /// "one_touch" or "no_touch".
    #[getter]
    fn pays_on(&self) -> &'static str {
        if self.0.is_one_touch() { "one_touch" } else { "no_touch" }
    }

    /// The barrier below the price, if there is one.
    #[getter]
    fn lower(&self) -> Option<f64> {
        self.0.barrier().lower()
    }

    /// The barrier above the price, if there is one.
    #[getter]
    fn upper(&self) -> Option<f64> {
        self.0.barrier().upper()
    }

    /// The amount it pays, or "asset".
    #[getter]
    fn payout(&self) -> PayoutValue {
        PayoutValue::write(self.0.payout())
    }

    /// When it pays: "touch" or "expiry".
    #[getter]
    fn paid(&self) -> &'static str {
        write_paid(self.0.is_paid_at_expiry())
    }

    /// "continuously" or "daily".
    #[getter]
    fn watched(&self) -> &'static str {
        write_watched(self.0.barrier())
    }

    /// Value the option in a market, in closed form.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<OptionValue> {
        let value = py.detach(|| self.0.price(&market.0));
        value.map(OptionValue).map_err(raise)
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        format!(
            "TouchOption({} {}, expiry={}, {}, payout={}, quantity={})",
            o.underlying(), self.pays_on(), o.expiry(), describe(o.barrier()), o.payout(),
            o.quantity(),
        )
    }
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
