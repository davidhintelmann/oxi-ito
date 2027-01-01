// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Options.

use std::sync::Arc;

use numpy::{IntoPyArray, PyArrayDyn, PyArrayMethods, PyReadonlyArrayDyn};
use oxi_ito::{AsianEngine, Barrier, Date, Error, OptionKind, Payout, PricingEngine};
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDict, PyFloat, PyList, PyTuple};

use crate::volatility::read_convention;
use crate::{Market, invalid, label_slopes, labelled, raise, read_date, write_date};

/// Sets the terms that every option has.
macro_rules! with_terms {
    ($option:expr, $quantity:expr, $discount_curve:expr) => {{
        let option = $option.with_quantity($quantity).map_err(raise)?;
        match $discount_curve {
            Some(name) => option.with_discount_curve(name),
            None => option,
        }
    }};
    ($option:expr, $quantity:expr, $discount_curve:expr, $finite_differences:expr) => {{
        let option = with_terms!($option, $quantity, $discount_curve);
        match $finite_differences {
            Some(engine) => option.with_finite_differences(engine.get().0),
            None => option,
        }
    }};
}

/// Sets the currency in which an option is paid.
macro_rules! with_payout {
    ($option:expr, $paid_in:expr, $fx:expr, $fx_rate:expr) => {
        match ($paid_in, $fx) {
            (None, None) => $option,
            (Some(currency), Some(fx)) => {
                let currency = currency.parse().map_err(raise)?;
                $option.paid_in(currency, fx, $fx_rate).map_err(raise)?
            }
            _ => return Err(invalid("give paid_in and fx together".to_owned())),
        }
    };
}

pub(crate) fn read_kind(kind: &str) -> PyResult<OptionKind> {
    kind.parse().map_err(raise)
}

/// Settings for valuing options by finite differences.
///
/// Give one to an option as `finite_differences`. Options that have no other method, such
/// as `BermudanOption` and `PayoffOption`, and all options on an underlying with cash
/// dividends, use the default settings by themselves. So do options with barriers or early
/// exercise under a `Heston` model or after `Market.with_random_variance`.
///
/// `local_volatility=True` uses the local volatility that agrees with the whole
/// volatility surface, found by Dupire's formula, instead of the one volatility of the
/// option's strike. That matters most for barriers. Volatilities that contradict each other
/// are then an error: see `Market.with_arbitrage_removed`.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct FiniteDifferences(oxi_ito::FiniteDifferenceEngine);

#[pymethods]
impl FiniteDifferences {
    /// Choose the approximate number of prices and of steps through time.
    ///
    /// The time a value takes grows with their product.
    #[new]
    #[pyo3(signature = (*, prices=200, steps=200, local_volatility=false))]
    fn new(prices: usize, steps: usize, local_volatility: bool) -> PyResult<Self> {
        let engine = oxi_ito::FiniteDifferenceEngine::default();
        let engine = engine.with_size(prices, steps).map_err(raise)?;
        Ok(Self(if local_volatility {
            engine.with_local_volatility()
        } else {
            engine
        }))
    }

    /// Approximate number of prices.
    #[getter]
    fn prices(&self) -> usize {
        self.0.prices()
    }

    /// Approximate number of steps through time.
    #[getter]
    fn steps(&self) -> usize {
        self.0.steps()
    }

    /// Whether it uses local volatility.
    #[getter]
    fn local_volatility(&self) -> bool {
        self.0.uses_local_volatility()
    }

    fn __repr__(&self) -> String {
        let local = if self.0.uses_local_volatility() {
            "True"
        } else {
            "False"
        };
        format!(
            "FiniteDifferences(prices={}, steps={}, local_volatility={local})",
            self.0.prices(),
            self.0.steps(),
        )
    }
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
    /// the collateral. `finite_differences` sets how to value it on a grid.
    ///
    /// `paid_in` is a currency other than the underlying's, such as "EUR", in which the
    /// option is paid at the fixed `fx_rate`: units of that currency for one of the
    /// underlying's. `fx` then names the exchange rate between the two, such as "EURUSD",
    /// which must be in the market with its volatility and its correlation with the
    /// underlying. The option is discounted in the currency in which it is paid.
    #[new]
    #[pyo3(signature = (underlying, kind, *, strike, expiry, quantity=1.0, discount_curve=None,
        finite_differences=None, paid_in=None, fx=None, fx_rate=1.0))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        underlying: &str,
        kind: &str,
        strike: f64,
        expiry: &Bound<'_, PyDate>,
        quantity: f64,
        discount_curve: Option<String>,
        finite_differences: Option<Bound<'_, FiniteDifferences>>,
        paid_in: Option<&str>,
        fx: Option<&str>,
        fx_rate: f64,
    ) -> PyResult<Self> {
        let kind = read_kind(kind)?;
        let option = oxi_ito::EuropeanOption::new(underlying, kind, strike, read_date(expiry)?);
        let option = with_terms!(
            option.map_err(raise)?,
            quantity,
            discount_curve,
            finite_differences
        );
        Ok(Self(with_payout!(option, paid_in, fx, fx_rate)))
    }

    /// Name of the underlying.
    #[getter]
    fn underlying(&self) -> &str {
        self.0.underlying()
    }

    /// How the value depends on the exchange rate, for an option with `paid_in`.
    fn quanto_risk(&self, py: Python<'_>, market: &Market) -> PyResult<QuantoRisk> {
        let risk = py.detach(|| self.0.quanto_risk(&market.0));
        risk.map(QuantoRisk).map_err(raise)
    }

    /// The currency in which it is paid, the exchange rate and the fixed rate, or `None`.
    #[getter]
    fn paid_in(&self) -> Option<(String, String, f64)> {
        let (currency, fx, rate) = self.0.payout()?;
        Some((currency.code().to_owned(), fx.to_owned(), rate))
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

    /// Value the option in a market, by the Black-Scholes formula unless it needs or has
    /// finite differences.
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

pub(crate) fn label_volatility_slopes<'py>(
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

fn read_barrier(
    lower: Option<f64>,
    upper: Option<f64>,
    watched: &WatchedInput<'_>,
) -> PyResult<Barrier> {
    let barrier = match (lower, upper) {
        (Some(lower), Some(upper)) => Barrier::outside(lower, upper),
        (Some(level), None) => Barrier::below(level),
        (None, Some(level)) => Barrier::above(level),
        (None, None) => return Err(invalid("give a lower or an upper barrier, or both".into())),
    };
    let barrier = barrier.map_err(raise)?;
    Ok(if read_watched(watched)? {
        barrier.watched_daily()
    } else {
        barrier
    })
}

/// When prices are watched: "continuously", "daily" or dates.
#[derive(FromPyObject)]
enum WatchedInput<'py> {
    Style(String),
    Dates(Vec<Bound<'py, PyDate>>),
}

/// The same for the way back.
#[derive(IntoPyObject)]
enum WatchedValue<'py> {
    Style(&'static str),
    Dates(Vec<Bound<'py, PyDate>>),
}

/// Reads whether prices are watched only once each weekday.
fn read_watched(watched: &WatchedInput<'_>) -> PyResult<bool> {
    match watched {
        WatchedInput::Dates(_) => Ok(false),
        WatchedInput::Style(style) => match style.as_str() {
            "continuously" => Ok(false),
            "daily" => Ok(true),
            _ => Err(invalid(format!(
                "watched must be \"continuously\", \"daily\" or dates, got {style:?}"
            ))),
        },
    }
}

fn write_watched<'py>(
    py: Python<'py>,
    daily: bool,
    dates: Option<&[Date]>,
) -> PyResult<WatchedValue<'py>> {
    Ok(match dates {
        Some(dates) => {
            let dates = dates.iter().map(|&d| write_date(py, d));
            WatchedValue::Dates(dates.collect::<PyResult<_>>()?)
        }
        None if daily => WatchedValue::Style("daily"),
        None => WatchedValue::Style("continuously"),
    })
}

/// Sets the dates on which prices are watched, if some are given.
macro_rules! with_watched {
    ($option:expr, $watched:expr) => {
        match &$watched {
            WatchedInput::Dates(dates) => $option.watched_on(&read_dates(dates)?).map_err(raise)?,
            WatchedInput::Style(_) => $option,
        }
    };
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
    #[pyo3(signature = (underlying, kind, *, strike, expiry, quantity=1.0, discount_curve=None,
        finite_differences=None, paid_in=None, fx=None, fx_rate=1.0))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        underlying: &str,
        kind: &str,
        strike: f64,
        expiry: &Bound<'_, PyDate>,
        quantity: f64,
        discount_curve: Option<String>,
        finite_differences: Option<Bound<'_, FiniteDifferences>>,
        paid_in: Option<&str>,
        fx: Option<&str>,
        fx_rate: f64,
    ) -> PyResult<Self> {
        let (kind, expiry) = (read_kind(kind)?, read_date(expiry)?);
        let option = oxi_ito::AmericanOption::new(underlying, kind, strike, expiry);
        let option = with_terms!(option.map_err(raise)?, quantity, discount_curve, finite_differences);
        Ok(Self(with_payout!(option, paid_in, fx, fx_rate)))
    }

    /// How the value depends on the exchange rate, for an option with `paid_in`.
    fn quanto_risk(&self, py: Python<'_>, market: &Market) -> PyResult<QuantoRisk> {
        let risk = py.detach(|| self.0.quanto_risk(&market.0));
        risk.map(QuantoRisk).map_err(raise)
    }

    /// The currency in which it is paid, the exchange rate and the fixed rate, or `None`.
    #[getter]
    fn paid_in(&self) -> Option<(String, String, f64)> {
        let (currency, fx, rate) = self.0.payout()?;
        Some((currency.code().to_owned(), fx.to_owned(), rate))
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
    ///
    /// Finite differences are used instead if the option has `finite_differences`, if
    /// the underlying pays cash dividends, or if interest rates and dividend yields are
    /// negative in such a way that exercise is best only between two prices.
    /// `precise` cannot be used then.
    #[pyo3(signature = (market, *, precise=false))]
    fn price(&self, py: Python<'_>, market: &Market, precise: bool) -> PyResult<OptionValue> {
        if precise && self.0.finite_differences().is_some() {
            return Err(invalid(
                "precise is not for finite differences: give FiniteDifferences more prices and steps"
                    .to_owned(),
            ));
        }
        let value = py.detach(|| {
            if precise {
                oxi_ito::AmericanEngine::precise().price(&self.0, &market.0)
            } else {
                self.0.price(&market.0)
            }
        });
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
        discount_curve=None, finite_differences=None
    ), text_signature = "(underlying, kind, *, strike, expiry, payout=1.0, quantity=1.0, discount_curve=None, finite_differences=None)")]
    #[allow(clippy::too_many_arguments)]
    fn new(
        underlying: &str,
        kind: &str,
        strike: f64,
        expiry: &Bound<'_, PyDate>,
        payout: PayoutValue,
        quantity: f64,
        discount_curve: Option<String>,
        finite_differences: Option<Bound<'_, FiniteDifferences>>,
    ) -> PyResult<Self> {
        let (kind, expiry, payout) = (read_kind(kind)?, read_date(expiry)?, payout.read()?);
        let option = oxi_ito::DigitalOption::new(underlying, kind, strike, expiry, payout);
        Ok(Self(with_terms!(option.map_err(raise)?, quantity, discount_curve, finite_differences)))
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

    /// Value the option in a market, in closed form unless it needs or has finite
    /// differences.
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
    /// Barriers are watched "continuously", "daily" or on a list of dates. Daily means once
    /// each weekday, and values are then approximate. Dates before the market date do not
    /// count, and today counts only if it is on the list. A list is valued by finite
    /// differences.
    #[new]
    #[pyo3(signature = (
        underlying, kind, knock, *, strike, expiry, lower=None, upper=None, rebate=0.0,
        rebate_paid="touch", watched=WatchedInput::Style("continuously".to_owned()), quantity=1.0, discount_curve=None,
        finite_differences=None, paid_in=None, fx=None, fx_rate=1.0
    ), text_signature = "(underlying, kind, knock, *, strike, expiry, lower=None, upper=None, rebate=0.0, rebate_paid='touch', watched='continuously', quantity=1.0, discount_curve=None, finite_differences=None, paid_in=None, fx=None, fx_rate=1.0)")]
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
        watched: WatchedInput<'_>,
        quantity: f64,
        discount_curve: Option<String>,
        finite_differences: Option<Bound<'_, FiniteDifferences>>,
        paid_in: Option<&str>,
        fx: Option<&str>,
        fx_rate: f64,
    ) -> PyResult<Self> {
        let (kind, expiry) = (read_kind(kind)?, read_date(expiry)?);
        let knock = knock.parse().map_err(raise)?;
        let barrier = read_barrier(lower, upper, &watched)?;
        let option = oxi_ito::BarrierOption::new(underlying, kind, strike, expiry, knock, barrier)
            .and_then(|o| o.with_rebate(rebate))
            .map_err(raise)?;
        let option = if read_at_expiry("rebate_paid", rebate_paid)? {
            option.with_rebate_at_expiry()
        } else {
            option
        };
        let option = with_watched!(option, watched);
        let option = with_terms!(option, quantity, discount_curve, finite_differences);
        Ok(Self(with_payout!(option, paid_in, fx, fx_rate)))
    }

    /// How the value depends on the exchange rate, for an option with `paid_in`.
    fn quanto_risk(&self, py: Python<'_>, market: &Market) -> PyResult<QuantoRisk> {
        let risk = py.detach(|| self.0.quanto_risk(&market.0));
        risk.map(QuantoRisk).map_err(raise)
    }

    /// The currency in which it is paid, the exchange rate and the fixed rate, or `None`.
    #[getter]
    fn paid_in(&self) -> Option<(String, String, f64)> {
        let (currency, fx, rate) = self.0.payout()?;
        Some((currency.code().to_owned(), fx.to_owned(), rate))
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

    /// "continuously", "daily" or the dates.
    #[getter]
    fn watched<'py>(&self, py: Python<'py>) -> PyResult<WatchedValue<'py>> {
        write_watched(py, self.0.barrier().is_watched_daily(), self.0.watch_dates())
    }

    /// Value the option in a market, in closed form unless it needs or has finite
    /// differences.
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
    /// Barriers are watched "continuously", "daily" or on a list of dates. Daily means once
    /// each weekday, and values are then approximate. Dates before the market date do not
    /// count, and today counts only if it is on the list. A list is valued by finite
    /// differences.
    #[new]
    #[pyo3(signature = (
        underlying, pays_on, *, expiry, lower=None, upper=None, payout=PayoutValue::Cash(1.0),
        paid=None, watched=WatchedInput::Style("continuously".to_owned()), quantity=1.0, discount_curve=None, finite_differences=None
    ), text_signature = "(underlying, pays_on, *, expiry, lower=None, upper=None, payout=1.0, paid=None, watched='continuously', quantity=1.0, discount_curve=None, finite_differences=None)")]
    #[allow(clippy::too_many_arguments)]
    fn new(
        underlying: &str,
        pays_on: &str,
        expiry: &Bound<'_, PyDate>,
        lower: Option<f64>,
        upper: Option<f64>,
        payout: PayoutValue,
        paid: Option<&str>,
        watched: WatchedInput<'_>,
        quantity: f64,
        discount_curve: Option<String>,
        finite_differences: Option<Bound<'_, FiniteDifferences>>,
    ) -> PyResult<Self> {
        let (expiry, payout) = (read_date(expiry)?, payout.read()?);
        let barrier = read_barrier(lower, upper, &watched)?;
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
        let option = with_watched!(option, watched);
        Ok(Self(with_terms!(option, quantity, discount_curve, finite_differences)))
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

    /// "continuously", "daily" or the dates.
    #[getter]
    fn watched<'py>(&self, py: Python<'py>) -> PyResult<WatchedValue<'py>> {
        write_watched(py, self.0.barrier().is_watched_daily(), self.0.watch_dates())
    }

    /// Value the option in a market, in closed form unless it needs or has finite
    /// differences.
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

/// Reads dates, in any order.
pub(crate) fn read_dates(dates: &[Bound<'_, PyDate>]) -> PyResult<Vec<Date>> {
    dates.iter().map(read_date).collect()
}

fn write_dates<'py>(py: Python<'py>, dates: &[Date]) -> PyResult<Bound<'py, PyList>> {
    let dates: PyResult<Vec<_>> = dates.iter().map(|&date| write_date(py, date)).collect();
    PyList::new(py, dates?)
}

option_class! {
/// An option that can be exercised on some dates, of which the last is its expiry.
///
/// It is valued by finite differences. Dates before the market date no longer count.
BermudanOption {
    /// Create an option.
    ///
    /// Other arguments are those of `EuropeanOption`.
    #[new]
    #[pyo3(signature = (underlying, kind, *, strike, exercise_dates, quantity=1.0,
        discount_curve=None, finite_differences=None))]
    fn new(
        underlying: &str,
        kind: &str,
        strike: f64,
        exercise_dates: Vec<Bound<'_, PyDate>>,
        quantity: f64,
        discount_curve: Option<String>,
        finite_differences: Option<Bound<'_, FiniteDifferences>>,
    ) -> PyResult<Self> {
        let (kind, dates) = (read_kind(kind)?, read_dates(&exercise_dates)?);
        let option = oxi_ito::BermudanOption::new(underlying, kind, strike, &dates);
        Ok(Self(with_terms!(option.map_err(raise)?, quantity, discount_curve, finite_differences)))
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

    /// Dates on which it can be exercised, in order.
    #[getter]
    fn exercise_dates<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        write_dates(py, self.0.exercise_dates())
    }

    /// Value the option in a market, by finite differences.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<OptionValue> {
        let value = py.detach(|| self.0.price(&market.0));
        value.map(OptionValue).map_err(raise)
    }

    /// The volatility at which one option, bought, is worth `price`.
    fn implied_volatility(&self, py: Python<'_>, market: &Market, price: f64) -> PyResult<f64> {
        py.detach(|| self.0.implied_volatility(&market.0, price))
            .map_err(raise)
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        format!(
            "BermudanOption({} {}, strike={}, {} exercise dates to {}, quantity={})",
            o.underlying(), o.kind(), o.strike(), o.exercise_dates().len(), o.expiry(),
            o.quantity(),
        )
    }
}
}

/// A Python function of an array of prices.
#[derive(Debug)]
struct PayoffFunction(Py<PyAny>);

impl oxi_ito::CustomPayoff for PayoffFunction {
    fn values(&self, prices: &[f64]) -> oxi_ito::Result<Vec<f64>> {
        Python::attach(|py| {
            let call = || -> PyResult<Vec<f64>> {
                let result = self.0.bind(py).call1((prices.to_vec().into_pyarray(py),))?;
                let numpy = py.import("numpy")?;
                let result = numpy.call_method1("asarray", (result, "float64"))?;
                let result: PyReadonlyArrayDyn<'_, f64> = result.extract()?;
                let result = result.as_array();
                if result.shape() != [prices.len()] {
                    return Err(invalid(format!(
                        "it returned an array of shape {:?} for {} prices",
                        result.shape(),
                        prices.len(),
                    )));
                }
                Ok(result.iter().copied().collect())
            };
            call().map_err(|e| Error::InvalidInput(format!("the payoff function failed with {e}")))
        })
    }
}

/// When an option can be exercised: "european", "american" or dates.
#[derive(FromPyObject)]
pub(crate) enum ExerciseInput<'py> {
    Style(String),
    Dates(Vec<Bound<'py, PyDate>>),
}

impl Default for ExerciseInput<'_> {
    fn default() -> Self {
        Self::Style("european".to_owned())
    }
}

/// Sets when an option can be exercised.
macro_rules! with_exercise {
    ($option:expr, $exercise:expr) => {{
        let option = $option;
        match $exercise {
            ExerciseInput::Style(style) => match style.as_str() {
                "european" => option,
                "american" => option.exercisable_at_any_time(),
                _ => {
                    return Err(invalid(format!(
                        "exercise must be \"european\", \"american\" or dates, got {style:?}"
                    )));
                }
            },
            ExerciseInput::Dates(dates) => {
                option.exercisable_on(&read_dates(&dates)?).map_err(raise)?
            }
        }
    }};
}
pub(crate) use with_exercise;

/// Says when an option can be exercised.
pub(crate) fn show_exercise(dates: Option<&[oxi_ito::Date]>) -> String {
    match dates {
        None => "american".to_owned(),
        Some([]) => "european".to_owned(),
        Some(dates) => format!("{} dates", dates.len()),
    }
}

option_class! {
/// An option with a payoff of your own, valued by finite differences.
///
/// `payoff` is a function that takes a NumPy array of prices of the underlying and
/// returns an array of what one option pays at each. It is called a few times for each
/// value, never once per price, and must return the same amounts every time.
///
/// If volatility depends on the strike, local volatility is used, because the option has
/// no strike of its own.
PayoffOption {
    /// Create an option.
    ///
    /// `exercise` is "european", "american" or a list of dates on which it can be
    /// exercised as well as at expiry. Name the prices at which the payoff bends or
    /// jumps, such as strikes, in `bends`: values are more accurate with them. Other
    /// arguments are those of `EuropeanOption`.
    #[new]
    #[pyo3(signature = (
        underlying, payoff, *, expiry, exercise=ExerciseInput::default(),
        bends=Vec::new(), quantity=1.0, discount_curve=None, finite_differences=None
    ), text_signature = "(underlying, payoff, *, expiry, exercise='european', bends=(), quantity=1.0, discount_curve=None, finite_differences=None)")]
    #[allow(clippy::too_many_arguments)]
    fn new(
        underlying: &str,
        payoff: Bound<'_, PyAny>,
        expiry: &Bound<'_, PyDate>,
        exercise: ExerciseInput<'_>,
        bends: Vec<f64>,
        quantity: f64,
        discount_curve: Option<String>,
        finite_differences: Option<Bound<'_, FiniteDifferences>>,
    ) -> PyResult<Self> {
        if !payoff.is_callable() {
            return Err(invalid("payoff must be a function".to_owned()));
        }
        let payoff = Arc::new(PayoffFunction(payoff.unbind()));
        let option = oxi_ito::PayoffOption::new(underlying, payoff, read_date(expiry)?);
        let option = option.with_bends(&bends).map_err(raise)?;
        let option = with_exercise!(option, exercise);
        Ok(Self(with_terms!(option, quantity, discount_curve, finite_differences)))
    }

    /// Prices at which the payoff bends or jumps.
    #[getter]
    fn bends(&self) -> Vec<f64> {
        self.0.bends().to_vec()
    }

    /// Value the option in a market, by finite differences.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<OptionValue> {
        let value = py.detach(|| self.0.price(&market.0));
        value.map(OptionValue).map_err(raise)
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        let exercise = show_exercise(o.exercise_dates());
        format!(
            "PayoffOption({}, expiry={}, exercise={exercise}, quantity={})",
            o.underlying(), o.expiry(), o.quantity(),
        )
    }
}
}

option_class! {
/// An option on the average price over given dates, paid at expiry.
///
/// Without a strike, the average is the strike of the price at expiry, and only `MonteCarlo`
/// can value the option.
///
/// Prices on dates before the market date come from `Market.with_past_prices`. Today's
/// price is the spot price, unless it is among them.
///
/// One volatility is used for each date, at the strike that the prices still to come
/// must average for the option to be at the money. `finite_differences` with
/// `local_volatility=True` uses the whole smile instead.
AsianOption {
    /// Create an option.
    ///
    /// `dates` are those whose prices are averaged, such as
    /// `Calendar("NYSE").business_days(start, end)`. `average` is "arithmetic" or
    /// "geometric".
    ///
    /// `method` applies to arithmetic averages. "choi" is accurate and takes up to
    /// milliseconds. "turnbull-wakeman" takes microseconds and is off by about 0.05 for a
    /// price of 100, a volatility of 25% and one year, and by more for higher ones.
    ///
    /// `finite_differences` values the option on a grid, which takes a few tenths of a
    /// second, or up to about a second for daily prices. That happens by itself with cash
    /// dividends if the average is geometric or volatility is the same at all strikes.
    #[new]
    #[pyo3(signature = (
        underlying, kind, *, expiry, dates, strike=None, average="arithmetic", method="choi",
        quantity=1.0, discount_curve=None, finite_differences=None
    ))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        underlying: &str,
        kind: &str,
        expiry: &Bound<'_, PyDate>,
        dates: Vec<Bound<'_, PyDate>>,
        strike: Option<f64>,
        average: &str,
        method: &str,
        quantity: f64,
        discount_curve: Option<String>,
        finite_differences: Option<Bound<'_, FiniteDifferences>>,
    ) -> PyResult<Self> {
        let (kind, expiry, dates) = (read_kind(kind)?, read_date(expiry)?, read_dates(&dates)?);
        let option = match strike {
            Some(strike) => {
                oxi_ito::AsianOption::new(underlying, kind, strike, expiry, &dates)
            }
            None => oxi_ito::AsianOption::floating(underlying, kind, expiry, &dates),
        };
        let option = option.map_err(raise)?;
        let option = match average {
            "arithmetic" => option,
            "geometric" => option.with_geometric_average(),
            _ => {
                return Err(invalid(format!(
                    "average must be \"arithmetic\" or \"geometric\", got {average:?}"
                )));
            }
        };
        let option = match method {
            "choi" => option,
            "turnbull-wakeman" => option.with_engine(AsianEngine::TurnbullWakeman),
            _ => {
                return Err(invalid(format!(
                    "method must be \"choi\" or \"turnbull-wakeman\", got {method:?}"
                )));
            }
        };
        Ok(Self(with_terms!(option, quantity, discount_curve, finite_differences)))
    }

    /// "call" or "put".
    #[getter]
    fn kind(&self) -> String {
        self.0.kind().to_string()
    }

    /// The strike, or `None` if it is the average.
    #[getter]
    fn strike(&self) -> Option<f64> {
        self.0.strike()
    }

    /// The dates whose prices are averaged, in order.
    #[getter]
    fn dates<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDate>>> {
        self.0.dates().iter().map(|&d| write_date(py, d)).collect()
    }

    /// "arithmetic" or "geometric".
    #[getter]
    fn average(&self) -> &'static str {
        if self.0.is_geometric() {
            "geometric"
        } else {
            "arithmetic"
        }
    }

    /// Value the option in a market.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<OptionValue> {
        let value = py.detach(|| self.0.price(&market.0));
        value.map(OptionValue).map_err(raise)
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        let strike = o.strike().map_or_else(|| "None".to_owned(), |x| x.to_string());
        format!(
            "AsianOption({} {}, strike={strike}, expiry={}, {} average of {} dates, quantity={})",
            o.underlying(), o.kind(), o.expiry(), self.average(), o.dates().len(),
            o.quantity(),
        )
    }
}
}

option_class! {
/// An option on the highest or lowest price up to expiry.
///
/// With a strike, a call pays what the highest price is above it, and a put what the
/// lowest price is below it. Without one, a call buys at the lowest price and a put sells at
/// the highest.
///
/// In closed form, one volatility is used: that of the strike or, if better or without a
/// strike, of the best price so far. With a pronounced smile, market prices differ. Use
/// `finite_differences`, which takes the whole smile into account and about 10
/// milliseconds. With cash dividends, that happens by itself.
LookbackOption {
    /// Create an option.
    ///
    /// Leave out `strike` for one that floats. `extreme` is the best price so far, for an
    /// option that is already running: the lowest for a floating call and a fixed put, and
    /// the highest for a floating put and a fixed call. Without it, prices count from now
    /// on.
    ///
    /// Prices are watched "continuously", "daily" or on a list of dates. Daily means once
    /// each weekday. Values in closed form are then approximate, and those by finite
    /// differences are not. A list is valued by finite differences. If the strike floats,
    /// that needs a price that already counts, and `expiry` on the list. `MonteCarlo` needs
    /// neither.
    #[new]
    #[pyo3(signature = (
        underlying, kind, *, expiry, strike=None, extreme=None,
        watched=WatchedInput::Style("continuously".to_owned()), quantity=1.0,
        discount_curve=None, finite_differences=None
    ), text_signature = "(underlying, kind, *, expiry, strike=None, extreme=None, watched='continuously', quantity=1.0, discount_curve=None, finite_differences=None)")]
    #[allow(clippy::too_many_arguments)]
    fn new(
        underlying: &str,
        kind: &str,
        expiry: &Bound<'_, PyDate>,
        strike: Option<f64>,
        extreme: Option<f64>,
        watched: WatchedInput<'_>,
        quantity: f64,
        discount_curve: Option<String>,
        finite_differences: Option<Bound<'_, FiniteDifferences>>,
    ) -> PyResult<Self> {
        let (kind, expiry) = (read_kind(kind)?, read_date(expiry)?);
        let mut option = match strike {
            Some(strike) => oxi_ito::LookbackOption::fixed(underlying, kind, strike, expiry)
                .map_err(raise)?,
            None => oxi_ito::LookbackOption::floating(underlying, kind, expiry),
        };
        if let Some(price) = extreme {
            option = option.with_extreme(price).map_err(raise)?;
        }
        if read_watched(&watched)? {
            option = option.watched_daily();
        }
        let option = with_watched!(option, watched);
        Ok(Self(with_terms!(option, quantity, discount_curve, finite_differences)))
    }

    /// "call" or "put".
    #[getter]
    fn kind(&self) -> String {
        self.0.kind().to_string()
    }

    /// The strike, or `None` if it floats.
    #[getter]
    fn strike(&self) -> Option<f64> {
        self.0.strike()
    }

    /// The best price so far, if it was given.
    #[getter]
    fn extreme(&self) -> Option<f64> {
        self.0.extreme()
    }

    /// "continuously", "daily" or the dates.
    #[getter]
    fn watched<'py>(&self, py: Python<'py>) -> PyResult<WatchedValue<'py>> {
        write_watched(py, self.0.is_watched_daily(), self.0.watch_dates())
    }

    /// Value the option in a market.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<OptionValue> {
        let value = py.detach(|| self.0.price(&market.0));
        value.map(OptionValue).map_err(raise)
    }

    fn __repr__(&self) -> String {
        let o = &self.0;
        let number = |x: Option<f64>| x.map_or_else(|| "None".to_owned(), |x| x.to_string());
        format!(
            "LookbackOption({} {}, strike={}, extreme={}, expiry={}, quantity={})",
            o.underlying(), o.kind(), number(o.strike()), number(o.extreme()), o.expiry(),
            o.quantity(),
        )
    }
}
}

option_class! {
/// A swap of the variance that prices turn out to have against a fixed one.
///
/// At expiry, each unit pays `annual_days` times the average squared logarithmic return,
/// less the square of the strike. Past prices come from `Market.with_past_prices`.
///
/// The variance still to come is worth options at all strikes of the volatility surface.
/// That assumes no jumps: see `jumps`.
VarianceSwap {
    /// Create a swap that receives realised variance.
    ///
    /// `strike` is a volatility. `dates` are those on which a price is taken: the first
    /// starts the first return and the last is the expiry. Give the size as `quantity`,
    /// for a payment on each 1.00 of variance, or as `vega_notional`, the approximate gain
    /// for each percentage point of volatility above the strike. Either is negative for
    /// variance sold.
    ///
    /// `dividends` is "removed" if the price before an ex-date is first lowered by the
    /// cash dividend, as is usual for single shares, or "included" if the fall counts as a
    /// return, as is usual for indices. `Market.with_underlying` must then also know the
    /// dividends paid since the first date.
    ///
    /// `cap` limits the realised variance to the square of a volatility. It needs
    /// `volatility_of_variance`, the annual volatility of the variance expected at any
    /// moment, which option prices do not say.
    ///
    /// `jumps` is a pair of the return of a jump, such as -0.2, and the number of them to
    /// expect in a year. It adds the variance that options do not pay for.
    /// `quoted_volatility` is the market's own fair strike over the remaining dates, to
    /// use in place of options.
    #[new]
    #[pyo3(signature = (
        underlying, *, strike, dates, quantity=None, vega_notional=None, annual_days=252.0,
        dividends="removed", cap=None, volatility_of_variance=None, jumps=None,
        quoted_volatility=None, discount_curve=None
    ))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        underlying: &str,
        strike: f64,
        dates: Vec<Bound<'_, PyDate>>,
        quantity: Option<f64>,
        vega_notional: Option<f64>,
        annual_days: f64,
        dividends: &str,
        cap: Option<f64>,
        volatility_of_variance: Option<f64>,
        jumps: Option<(f64, f64)>,
        quoted_volatility: Option<f64>,
        discount_curve: Option<String>,
    ) -> PyResult<Self> {
        let swap = oxi_ito::VarianceSwap::new(underlying, strike, &read_dates(&dates)?)
            .and_then(|s| s.with_annual_days(annual_days))
            .map_err(raise)?;
        let swap = match dividends {
            "removed" => swap,
            "included" => swap.with_dividends_in_returns(),
            _ => {
                return Err(invalid(format!(
                    "dividends must be \"removed\" or \"included\", got {dividends:?}"
                )));
            }
        };
        let swap = match (cap, volatility_of_variance) {
            (None, None) => swap,
            (Some(cap), Some(moves)) => swap.with_cap(cap, moves).map_err(raise)?,
            _ => {
                return Err(invalid(
                    "give cap and volatility_of_variance together".to_owned(),
                ));
            }
        };
        let swap = match jumps {
            Some((size, per_year)) => swap.with_jumps(size, per_year).map_err(raise)?,
            None => swap,
        };
        let swap = match quoted_volatility {
            Some(level) => swap.with_quoted_volatility(level).map_err(raise)?,
            None => swap,
        };
        let (swap, quantity) = match (quantity, vega_notional) {
            (Some(_), Some(_)) => {
                return Err(invalid("give quantity or vega_notional, not both".to_owned()));
            }
            (None, Some(notional)) => {
                let swap = swap.with_vega_notional(notional).map_err(raise)?;
                let quantity = swap.quantity();
                (swap, quantity)
            }
            (quantity, None) => (swap, quantity.unwrap_or(1.0)),
        };
        Ok(Self(with_terms!(swap, quantity, discount_curve)))
    }

    /// The strike, as a volatility.
    #[getter]
    fn strike(&self) -> f64 {
        self.0.strike()
    }

    /// The highest variance that counts, as a volatility.
    #[getter]
    fn cap(&self) -> Option<f64> {
        self.0.cap()
    }

    /// The dates on which prices are taken.
    #[getter]
    fn dates<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDate>>> {
        self.0.dates().iter().map(|&d| write_date(py, d)).collect()
    }

    /// Value the swap in a market.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<OptionValue> {
        let value = py.detach(|| self.0.price(&market.0));
        value.map(OptionValue).map_err(raise)
    }

    /// The strike at which the swap is worth nothing, given the prices so far and the cap.
    fn fair_strike(&self, py: Python<'_>, market: &Market) -> PyResult<f64> {
        py.detach(|| self.0.fair_strike(&market.0)).map_err(raise)
    }

    /// Volatility of the returns between past prices, or `None` before there are any.
    fn realised_volatility(&self, market: &Market) -> PyResult<Option<f64>> {
        self.0.realised_volatility(&market.0).map_err(raise)
    }

    fn __repr__(&self) -> String {
        let s = &self.0;
        format!(
            "VarianceSwap({}, strike={}, expiry={}, {} dates, quantity={})",
            s.underlying(), s.strike(), s.expiry(), s.dates().len(), s.quantity(),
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

/// How the value of an option paid in another currency depends on the exchange rate, for
/// the whole quantity.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct QuantoRisk(oxi_ito::QuantoRisk);

#[pymethods]
impl QuantoRisk {
    /// Change in value per unit of volatility of the exchange rate.
    #[getter]
    fn fx_vega(&self) -> f64 {
        self.0.fx_vega
    }

    /// Change in value per unit of correlation between the underlying and the exchange
    /// rate, as the market has it.
    #[getter]
    fn correlation(&self) -> f64 {
        self.0.correlation
    }

    fn __repr__(&self) -> String {
        let r = &self.0;
        format!(
            "QuantoRisk(fx_vega={}, correlation={})",
            r.fx_vega, r.correlation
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

/// Price European options on a forward, by Bachelier's formula.
///
/// Every argument can be one value or an array; shapes are matched as NumPy does.
/// `kind` is "call" or "put", `volatility` is in units of the forward per square root of a
/// year, so 0.008 is 80 basis points for a rate, `years` the time to expiry and `discount` the
/// discount factor to payment. Forwards and strikes can be negative. Returns a number if every
/// argument is one, and an array otherwise.
#[pyfunction]
#[pyo3(signature = (kind, forward, strike, volatility, years, discount=None))]
pub(crate) fn bachelier_price<'py>(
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
        oxi_ito::bachelier_price(kind, f, k, v, t, d)
    })
}

/// Find the volatilities at which `bachelier_price` gives these prices.
///
/// Arguments work as in `bachelier_price`. The result is NaN where the price is, and
/// where the price is below the intrinsic value. It is zero where the price equals the
/// intrinsic value.
#[pyfunction]
#[pyo3(signature = (kind, price, forward, strike, years, discount=None))]
pub(crate) fn bachelier_volatility<'py>(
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
        match oxi_ito::bachelier_volatility(kind, p, f, k, t, d) {
            Err(Error::ImpossiblePrice(_)) => Ok(f64::NAN),
            other => other,
        }
    })
}
