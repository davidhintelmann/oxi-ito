// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Python bindings. Every class is frozen, and anything that may solve a curve
//! or price an instrument releases the GIL.

mod baskets;
mod calibration;
mod early_rates;
mod hull_white;
mod instruments;
mod options;
mod rate_options;
mod sabr;
mod simulation;
mod swaptions;
mod volatility;

use std::str::FromStr;

use numpy::datetime::{Datetime, units::Days};
use numpy::{IntoPyArray, PyArray1, PyArrayDyn, PyArrayLike1, PyArrayLike2, PyArrayMethods};
use std::collections::HashMap;

use hull_white::{AnyOption, ModelInput, ShowFn, Shown, shown};
use oxi_ito::PricingEngine;
use oxi_ito::{
    Convention, CurveInput, Date, DateError, DayCount, DiscountCurve, Error, Interpolation,
    OisCurve, OvernightAccrual, OvernightIndex, RateIndex, Side, Tenor, TermCurve, TermIndex,
};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyDate, PyDict, PyMapping, PyType};

/// Raises the matching class from `oxi_ito._exceptions`.
fn raise(error: Error) -> PyErr {
    let name = match error {
        Error::InvalidInput(_) | Error::ImpossiblePrice(_) => "InvalidInputError",
        Error::MissingCurve(_)
        | Error::MissingQuote { .. }
        | Error::MissingFixing { .. }
        | Error::MissingUnderlying(_)
        | Error::MissingVolatility(_)
        | Error::MissingCorrelation { .. } => "MissingDataError",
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

fn read_accrual(
    averaging: &str,
    lookback: i32,
    lockout: i32,
    observation_shift: bool,
) -> PyResult<OvernightAccrual> {
    let rules = match averaging {
        "compounded" => OvernightAccrual::compounded(),
        "simple" => OvernightAccrual::simple(),
        _ => {
            return Err(invalid(format!(
                "averaging must be \"compounded\" or \"simple\", got {averaging:?}"
            )));
        }
    };
    let rules = rules
        .with_lookback(lookback)
        .and_then(|r| r.with_lockout(lockout))
        .map_err(raise)?;
    Ok(if observation_shift {
        rules.with_observation_shift()
    } else {
        rules
    })
}

fn read_interpolation(name: &str) -> PyResult<Interpolation> {
    name.parse()
        .map_err(|e: oxi_ito::UnknownInterpolation| invalid(e.to_string()))
}

fn read_side(receive_fixed: bool) -> Side {
    if receive_fixed {
        Side::ReceiveFixed
    } else {
        Side::PayFixed
    }
}

fn read_rate_index(name: &str) -> PyResult<RateIndex> {
    name.parse().map_err(raise)
}

/// Reads labelled quotes, in order.
fn read_quotes(quotes: &Bound<'_, PyDict>) -> PyResult<(Vec<CurveInput>, Vec<f64>)> {
    let mut inputs = Vec::with_capacity(quotes.len());
    let mut values = Vec::with_capacity(quotes.len());
    for (label, value) in quotes {
        let label: String = label.extract()?;
        inputs.push(label.parse().map_err(raise)?);
        values.push(value.extract()?);
    }
    Ok((inputs, values))
}

/// Reads convexity adjustments by quote label.
fn read_convexity(convexity: Option<&Bound<'_, PyDict>>) -> PyResult<Vec<(CurveInput, f64)>> {
    let (inputs, values) = convexity.map_or(Ok(Default::default()), read_quotes)?;
    Ok(inputs.into_iter().zip(values).collect())
}

/// Reads a tenor, calendar, convention or day count.
fn read<T: FromStr<Err = DateError>>(text: &str) -> PyResult<T> {
    text.parse().map_err(|e| raise(Error::from(e)))
}

fn write_dates<'py>(
    py: Python<'py>,
    dates: impl IntoIterator<Item = Date>,
) -> PyResult<Vec<Bound<'py, PyDate>>> {
    dates.into_iter().map(|d| write_date(py, d)).collect()
}

/// Python bindings for oxi-ito.
#[pymodule]
mod _native {
    #[pymodule_export]
    use super::baskets::{BasketOption, BasketValue, RainbowOption, SpreadOption};
    #[pymodule_export]
    use super::calibration::{FittedQuote, HestonFit};
    #[pymodule_export]
    use super::early_rates::{BermudanSwaption, CallableBond, CallableBondValue};
    #[pymodule_export]
    use super::hull_white::{
        FittedOption, HullWhite, HullWhiteFit, HullWhiteValue, fit_hull_white,
    };
    #[pymodule_export]
    use super::instruments::{
        Bond, BondRisk, BondValue, Deposit, DepositValue, FloatingRateBond, Fra, FraValue,
        FutureValue, RateFuture,
    };
    #[pymodule_export]
    use super::options::{
        AmericanOption, AsianOption, BarrierOption, BermudanOption, DigitalOption, EuropeanOption,
        FiniteDifferences, LookbackOption, OptionValue, PayoffOption, QuantoRisk, TouchOption,
        VarianceSwap, bachelier_price, bachelier_volatility, black_price, black_volatility,
    };
    #[pymodule_export]
    use super::rate_options::{CapFloor, CapFloorValue, CapletValue};
    #[pymodule_export]
    use super::sabr::{FittedStrike, Sabr, SabrFit, SabrMarketFit, fit_sabr};
    #[pymodule_export]
    use super::simulation::{MonteCarlo, PathOption, SimulatedGreeks, SimulatedValue};
    #[pymodule_export]
    use super::swaptions::{Swaption, SwaptionValue};
    #[pymodule_export]
    use super::volatility::{Arbitrage, FxPair, Heston, Jumps};
    #[pymodule_export]
    use super::{
        Calendar, Index, Market, OvernightSwap, Schedule, SwapValue, TermSwap, TermSwapValue,
        ladder, price_many, rate_ladder, scenarios, year_fraction,
    };

    #[pymodule_export]
    #[allow(non_upper_case_globals)]
    const __version__: &str = env!("CARGO_PKG_VERSION");
}

/// A business-day calendar.
///
/// Names: "TARGET", "US" (federal employees), "US-FED" (Federal Reserve Banks,
/// for dollar payments), "US-GOVT", "US-SOFR", "NYSE", "CA" (banks), "TSX", "UK",
/// "DE" (banks), "FRANKFURT", "XETRA", "EUREX", "EUWAX", "FR" (public holidays),
/// "PARIS", "JP", "CH", and "NONE", where every day is a business day. Join names
/// with a plus sign, as in "US+UK", for a calendar that is open only when all of
/// them are.
///
/// Conventions for moving a date to a business day are "unadjusted",
/// "following", "modified_following", "preceding" and "modified_preceding".
#[pyclass(frozen, eq, hash, module = "oxi_ito")]
#[derive(PartialEq, Eq, Hash)]
struct Calendar(oxi_ito::Calendar);

#[pymethods]
impl Calendar {
    /// Look up a calendar by name.
    #[new]
    fn new(name: &str) -> PyResult<Self> {
        Ok(Self(read(name)?))
    }

    /// The calendar's name.
    #[getter]
    fn name(&self) -> String {
        self.0.to_string()
    }

    /// Whether markets are open on a date.
    fn is_business_day(&self, date: &Bound<'_, PyDate>) -> PyResult<bool> {
        Ok(self.0.is_business_day(read_date(date)?))
    }

    /// Move a date to a business day, if it is not one already.
    #[pyo3(signature = (date, convention="following"))]
    fn adjust<'py>(
        &self,
        date: &Bound<'py, PyDate>,
        convention: &str,
    ) -> PyResult<Bound<'py, PyDate>> {
        let moved = self.0.adjust(read_date(date)?, read(convention)?);
        write_date(date.py(), moved.map_err(|e| raise(e.into()))?)
    }

    /// Move a date by a tenor such as "3M" or "-2D", then adjust it.
    ///
    /// Days count business days. With `end_of_month`, steps of months and years
    /// from the end of a month stay at the end of the month.
    #[pyo3(signature = (date, tenor, *, convention="following", end_of_month=false))]
    fn advance<'py>(
        &self,
        date: &Bound<'py, PyDate>,
        tenor: &str,
        convention: &str,
        end_of_month: bool,
    ) -> PyResult<Bound<'py, PyDate>> {
        let start = read_date(date)?;
        let moved = self
            .0
            .advance(start, read(tenor)?, read(convention)?, end_of_month);
        write_date(date.py(), moved.map_err(|e| raise(e.into()))?)
    }

    /// Business days from `start` to `end`, both included.
    fn business_days<'py>(
        &self,
        start: &Bound<'py, PyDate>,
        end: &Bound<'py, PyDate>,
    ) -> PyResult<Vec<Bound<'py, PyDate>>> {
        let days = self.0.business_days(read_date(start)?, read_date(end)?);
        write_dates(start.py(), days)
    }

    /// Weekdays from `start` to `end`, both included, on which markets close.
    fn holidays<'py>(
        &self,
        start: &Bound<'py, PyDate>,
        end: &Bound<'py, PyDate>,
    ) -> PyResult<Vec<Bound<'py, PyDate>>> {
        let days = self.0.holidays(read_date(start)?, read_date(end)?);
        write_dates(start.py(), days)
    }

    fn __repr__(&self) -> String {
        format!("Calendar(\"{}\")", self.0)
    }
}

/// The accrual dates of a leg, one every `step` from `start` to `end`.
///
/// Dates are counted back from `end`, or forward from `start` if `forward` is
/// true. `first_date` ends the first period and `next_to_last_date` starts the
/// last one, for periods of unusual length. `calendar` and `convention` take
/// the names listed under `Calendar`; `end_convention` applies to the last date
/// and defaults to `convention`. With `end_of_month`, dates stay at month end if
/// the date they are counted from is one.
#[pyclass(frozen, eq, module = "oxi_ito")]
#[derive(PartialEq, Eq)]
struct Schedule(oxi_ito::Schedule);

#[pymethods]
impl Schedule {
    /// Generate a schedule.
    #[new]
    #[pyo3(signature = (start, end, step, *, calendar="NONE", convention="unadjusted",
        end_convention=None, forward=false, end_of_month=false, first_date=None,
        next_to_last_date=None))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        start: &Bound<'_, PyDate>,
        end: &Bound<'_, PyDate>,
        step: &str,
        calendar: &str,
        convention: &str,
        end_convention: Option<&str>,
        forward: bool,
        end_of_month: bool,
        first_date: Option<&Bound<'_, PyDate>>,
        next_to_last_date: Option<&Bound<'_, PyDate>>,
    ) -> PyResult<Self> {
        let convention: Convention = read(convention)?;
        let mut builder =
            oxi_ito::Schedule::builder(read_date(start)?, read_date(end)?, read(step)?)
                .with_calendar(read(calendar)?, convention)
                .with_end_convention(end_convention.map_or(Ok(convention), read)?)
                .with_end_of_month(end_of_month);
        if forward {
            builder = builder.forward();
        }
        if let Some(date) = first_date {
            builder = builder.with_first_date(read_date(date)?);
        }
        if let Some(date) = next_to_last_date {
            builder = builder.with_next_to_last_date(read_date(date)?);
        }
        builder.build().map(Self).map_err(|e| raise(e.into()))
    }

    /// Create a schedule from dates already known.
    ///
    /// Bonds also need the `step` between full coupons to work out yields. All
    /// periods count as full ones unless `regular` says otherwise for each.
    #[staticmethod]
    #[pyo3(signature = (dates, *, step=None, regular=None))]
    fn from_dates(
        dates: Vec<Bound<'_, PyDate>>,
        step: Option<&str>,
        regular: Option<Vec<bool>>,
    ) -> PyResult<Self> {
        instruments::given_dates(&dates, step, regular).map(Self)
    }

    /// Accrual dates, first to last.
    #[getter]
    fn dates<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDate>>> {
        write_dates(py, self.0.dates().iter().copied())
    }

    /// Whether each period has the full length of the step.
    #[getter]
    fn regular(&self) -> Vec<bool> {
        self.0.regular().to_vec()
    }

    fn __repr__(&self) -> String {
        let dates: Vec<String> = self.0.dates().iter().map(Date::to_string).collect();
        format!("Schedule([{}])", dates.join(", "))
    }
}

/// Years between two dates; negative if `end` comes first.
///
/// `day_count` is "ACT/360", "ACT/365F", "ACT/ACT ISDA", "ACT/ACT ISMA",
/// "30/360", "30/360 US" or "30E/360". Only "ACT/ACT ISMA" uses `period`, the
/// start and end of the coupon period that the dates belong to.
#[pyfunction]
#[pyo3(signature = (start, end, day_count, *, period=None))]
fn year_fraction(
    start: &Bound<'_, PyDate>,
    end: &Bound<'_, PyDate>,
    day_count: &str,
    period: Option<(Bound<'_, PyDate>, Bound<'_, PyDate>)>,
) -> PyResult<f64> {
    let (start, end): (Date, Date) = (read_date(start)?, read_date(end)?);
    let day_count: DayCount = read(day_count)?;
    match period {
        None => Ok(day_count.year_fraction(start, end)),
        Some((from, to)) => day_count
            .year_fraction_in(start, end, (read_date(&from)?, read_date(&to)?))
            .map_err(|e| raise(e.into())),
    }
}

/// A published interest rate.
///
/// Overnight: "ESTR", "SOFR", "SONIA", "TONA", "SARON" and "CORRA". Term:
/// "EURIBOR-1W", "EURIBOR-1M", "EURIBOR-3M", "EURIBOR-6M" and "EURIBOR-12M".
/// Functions that take an index expect its name.
#[pyclass(frozen, eq, hash, module = "oxi_ito")]
#[derive(PartialEq, Eq, Hash)]
struct Index(RateIndex);

#[pymethods]
impl Index {
    /// Look up an index by name.
    #[new]
    fn new(name: &str) -> PyResult<Self> {
        name.parse().map(Self).map_err(raise)
    }

    /// Name of the index, its curve and its fixings.
    #[getter]
    fn name(&self) -> &'static str {
        self.0.name()
    }

    /// Currency code, such as "EUR".
    #[getter]
    fn currency(&self) -> &'static str {
        self.0.currency().code()
    }

    /// Calendar on which the rate is published.
    #[getter]
    fn calendar(&self) -> Calendar {
        Calendar(self.0.calendar())
    }

    /// Day count used to accrue the rate.
    #[getter]
    fn day_count(&self) -> String {
        self.0.day_count().to_string()
    }

    /// Length of the loan, such as "3M".
    #[getter]
    fn tenor(&self) -> String {
        self.0.tenor().to_string()
    }

    /// Day on which the rate of a loan starting on `value_date` is fixed.
    fn fixing_date<'py>(&self, value_date: &Bound<'py, PyDate>) -> PyResult<Bound<'py, PyDate>> {
        let date = self.0.fixing_date(read_date(value_date)?).map_err(raise)?;
        write_date(value_date.py(), date)
    }

    /// Start of the loan whose rate is fixed on `fixing_date`.
    fn value_date<'py>(&self, fixing_date: &Bound<'py, PyDate>) -> PyResult<Bound<'py, PyDate>> {
        let date = self.0.value_date(read_date(fixing_date)?).map_err(raise)?;
        write_date(fixing_date.py(), date)
    }

    /// End of the loan starting on `value_date`.
    fn maturity_date<'py>(&self, value_date: &Bound<'py, PyDate>) -> PyResult<Bound<'py, PyDate>> {
        let date = self.0.maturity_date(read_date(value_date)?);
        write_date(value_date.py(), date.map_err(raise)?)
    }

    fn __repr__(&self) -> String {
        format!("Index(\"{}\")", self.0)
    }
}

/// An immutable snapshot of the evaluation date, curves, fixings, underlyings and
/// their volatilities.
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
    /// `day_count` is a name accepted by `year_fraction`, except "ACT/ACT ISMA".
    #[pyo3(signature = (name, rate, *, reference=None, day_count="ACT/365F"))]
    fn with_flat_curve(
        &self,
        name: &str,
        rate: f64,
        reference: Option<&Bound<'_, PyDate>>,
        day_count: &str,
    ) -> PyResult<Self> {
        let start = reference.map_or(Ok(self.0.as_of()), read_date)?;
        let curve = DiscountCurve::flat(start, rate, read(day_count)?);
        Ok(Self(self.0.with_curve(name, curve.map_err(raise)?)))
    }

    /// Add an overnight index's curve, solved from quoted rates.
    ///
    /// Quote labels are:
    ///
    /// - "ON", "TN": deposit for one business day, from today or the next one
    /// - "DEP-3M": deposit from the spot date
    /// - "FUT-2026-06": three-month future starting on the third Wednesday of that
    ///   month, quoted as a price such as 97.95
    /// - "10Y": swap from the spot date
    ///
    /// All but futures are quoted as rates. The curve is named after the index.
    /// `payment_lag` to `observation_shift` describe the quoted swaps and mean the
    /// same as in `OvernightSwap.from_tenor`. The curve discounts its own swaps
    /// unless `discount_curve` names another.
    ///
    /// `interpolation` is "flat_forward", "linear_zero" or "monotone_cubic".
    /// `convexity` gives, by label, how far a future's rate lies above the forward
    /// rate; 0.0001 is one basis point.
    #[pyo3(signature = (index, quotes, *, payment_lag=0, step="1Y", averaging="compounded",
        lookback=0, lockout=0, observation_shift=false, discount_curve=None,
        interpolation="flat_forward", convexity=None))]
    #[allow(clippy::too_many_arguments)]
    fn with_ois_curve(
        &self,
        index: &str,
        quotes: &Bound<'_, PyDict>,
        payment_lag: i32,
        step: &str,
        averaging: &str,
        lookback: i32,
        lockout: i32,
        observation_shift: bool,
        discount_curve: Option<String>,
        interpolation: &str,
        convexity: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Self> {
        let index = read_index(index)?;
        let (inputs, values) = read_quotes(quotes)?;
        let mut spec = OisCurve::new(index, inputs)
            .and_then(|spec| spec.with_payment_lag(payment_lag))
            .map_err(raise)?
            .with_step(read(step)?)
            .with_accrual(read_accrual(
                averaging,
                lookback,
                lockout,
                observation_shift,
            )?)
            .with_interpolation(read_interpolation(interpolation)?);
        for (input, adjustment) in read_convexity(convexity)? {
            spec = spec.with_convexity(input, adjustment).map_err(raise)?;
        }
        if let Some(name) = discount_curve {
            spec = spec.with_discount_curve(name);
        }
        let market = self.0.with_quoted_curve(index.name(), spec, values);
        market.map(Self).map_err(raise)
    }

    /// Add a term index's curve, solved from quotes.
    ///
    /// Quote labels are those of `with_ois_curve`, where swaps now exchange a
    /// fixed rate for the term index, and also "FRA-1X4": a forward rate agreement
    /// starting one month and ending four months after the spot date. Futures are
    /// for "EURIBOR-3M" only.
    ///
    /// Quoted swaps are discounted on the curve that `discount_curve` names, such
    /// as "ESTR", or on this curve itself if omitted. Their fixed payments are
    /// `fixed_step` apart and accrue on `fixed_day_count`. `interpolation` and
    /// `convexity` mean the same as in `with_ois_curve`.
    #[pyo3(signature = (index, quotes, *, discount_curve=None, fixed_step="1Y",
        fixed_day_count="30/360", interpolation="flat_forward", convexity=None))]
    #[allow(clippy::too_many_arguments)]
    fn with_term_curve(
        &self,
        index: &str,
        quotes: &Bound<'_, PyDict>,
        discount_curve: Option<String>,
        fixed_step: &str,
        fixed_day_count: &str,
        interpolation: &str,
        convexity: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Self> {
        let index: TermIndex = index.parse().map_err(raise)?;
        let (inputs, values) = read_quotes(quotes)?;
        let mut spec = TermCurve::new(index, inputs)
            .map_err(raise)?
            .with_fixed_step(read(fixed_step)?)
            .with_fixed_day_count(read(fixed_day_count)?)
            .with_interpolation(read_interpolation(interpolation)?);
        for (input, adjustment) in read_convexity(convexity)? {
            spec = spec.with_convexity(input, adjustment).map_err(raise)?;
        }
        if let Some(name) = discount_curve {
            spec = spec.with_discount_curve(name);
        }
        let market = self.0.with_quoted_curve(index.name(), spec, values);
        market.map(Self).map_err(raise)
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

    /// Move every quote of a curve by the same amount of rate.
    ///
    /// Futures are quoted as prices, which fall by 100 times as much if rates rise.
    fn with_curve_shift(&self, curve: &str, shift: f64) -> PyResult<Self> {
        let market = self.0.with_curve_shift(curve, shift);
        market.map(Self).map_err(raise)
    }

    /// Add published rates of an index, by date.
    fn with_fixings(&self, index: &str, rates: &Bound<'_, PyDict>) -> PyResult<Self> {
        let rates = rates
            .iter()
            .map(|(date, rate)| Ok((read_date(date.cast::<PyDate>()?)?, rate.extract()?)))
            .collect::<PyResult<Vec<_>>>()?;
        let index = read_rate_index(index)?;
        self.0.with_fixings(index, &rates).map(Self).map_err(raise)
    }

    /// The rate of an index fixed on a given day.
    ///
    /// Past rates come from fixings and future ones from the curve named after
    /// the index. Today's is forecast unless its fixing is present.
    fn rate(&self, py: Python<'_>, index: &str, fixing_date: &Bound<'_, PyDate>) -> PyResult<f64> {
        let index = read_rate_index(index)?;
        let date = read_date(fixing_date)?;
        py.detach(|| self.0.rate(index, date)).map_err(raise)
    }

    /// Add past prices of an underlying, by date.
    ///
    /// `AsianOption` and `VarianceSwap` look up the prices they have already seen. Today's
    /// price can be among them: it then counts as final, while the spot price goes on
    /// moving.
    fn with_past_prices(&self, underlying: &str, prices: &Bound<'_, PyDict>) -> PyResult<Self> {
        let prices = prices
            .iter()
            .map(|(date, price)| Ok((read_date(date.cast::<PyDate>()?)?, price.extract()?)))
            .collect::<PyResult<Vec<_>>>()?;
        let market = self.0.with_past_prices(underlying, &prices);
        market.map(Self).map_err(raise)
    }

    /// Add something that options are written on: a share, an index or a currency.
    ///
    /// The price is expected to grow at the rates of `discount_curve`, less
    /// dividends. Give those as a continuously compounded `dividend_yield` in
    /// ACT/365F, or name a `dividend_curve`; for a currency, that is a curve of its
    /// own interest rates. `volatility` sets one volatility for every expiry; for
    /// more, use `with_volatility`.
    ///
    /// `cash_dividends` gives amounts per share by ex-dividend date, on which the price
    /// drops by that amount. They come on top of a dividend yield or curve. Options
    /// that expire on or after such a date are valued by finite differences.
    /// Volatilities by strike are then read as options are quoted, by Black's formula
    /// on the forward. One volatility for all strikes is that of the price itself.
    #[pyo3(signature = (name, spot, *, discount_curve, dividend_yield=None, dividend_curve=None,
        cash_dividends=None, volatility=None))]
    #[allow(clippy::too_many_arguments)]
    fn with_underlying(
        &self,
        name: &str,
        spot: f64,
        discount_curve: &str,
        dividend_yield: Option<f64>,
        dividend_curve: Option<&str>,
        cash_dividends: Option<&Bound<'_, PyDict>>,
        volatility: Option<f64>,
    ) -> PyResult<Self> {
        let underlying = oxi_ito::Underlying::new(spot, discount_curve).map_err(raise)?;
        let underlying = match (dividend_yield, dividend_curve) {
            (None, None) => underlying,
            (Some(rate), None) => underlying.with_dividend_yield(rate).map_err(raise)?,
            (None, Some(curve)) => underlying.with_dividend_curve(curve),
            (Some(_), Some(_)) => {
                return Err(invalid(
                    "give either dividend_yield or dividend_curve, not both".to_owned(),
                ));
            }
        };
        let underlying = match cash_dividends {
            Some(table) => {
                let read = |(date, amount): (Bound<'_, PyAny>, Bound<'_, PyAny>)| {
                    Ok((read_date(date.cast::<PyDate>()?)?, amount.extract()?))
                };
                let dividends = table.iter().map(read).collect::<PyResult<Vec<_>>>()?;
                underlying.with_cash_dividends(&dividends).map_err(raise)?
            }
            None => underlying,
        };
        let market = self.0.with_underlying(name, underlying);
        Ok(Self(match volatility {
            Some(v) => oxi_ito::Volatility::flat(v)
                .and_then(|v| market.with_volatility(name, v))
                .map_err(raise)?,
            None => market,
        }))
    }

    /// Add a currency pair, such as "EURUSD", at its spot rate.
    ///
    /// `base_curve` and `quote_curve` name discount curves in the two currencies.
    /// The spot rate is for exchange on the pair's spot date, and options settle on
    /// the spot date of their expiry. `volatility` sets one volatility for every
    /// expiry and strike; for more, use `with_fx_smile` or `with_volatility`.
    #[pyo3(signature = (pair, spot, *, base_curve, quote_curve, volatility=None))]
    fn with_fx(
        &self,
        pair: &str,
        spot: f64,
        base_curve: &str,
        quote_curve: &str,
        volatility: Option<f64>,
    ) -> PyResult<Self> {
        let pair: oxi_ito::FxPair = pair.parse().map_err(raise)?;
        let underlying = oxi_ito::Underlying::fx(pair, spot, base_curve, quote_curve);
        let market = self
            .0
            .with_underlying(pair.to_string(), underlying.map_err(raise)?);
        Ok(Self(match volatility {
            Some(v) => oxi_ito::Volatility::flat(v)
                .and_then(|v| market.with_volatility(pair.to_string(), v))
                .map_err(raise)?,
            None => market,
        }))
    }

    /// Set the volatility of a currency pair from quotes by delta.
    ///
    /// `smiles` holds, for each expiry date or tenor, a dictionary of quotes: "ATM"
    /// at the money, and for each delta the risk reversal and butterfly, such as
    /// "25RR" and "25BF". The risk reversal is the volatility of the call less that
    /// of the put.
    ///
    /// A `butterfly` from a "broker" (the market strangle) is a single volatility,
    /// added to "ATM", that prices a call and a put together. With "smile" it is the
    /// average volatility of the two less "ATM". `at_the_money` is the
    /// "delta_neutral" strike or the "forward". `delta_convention` replaces that of
    /// `FxPair.delta_convention`.
    #[pyo3(signature = (pair, smiles, *, butterfly="broker", at_the_money="delta_neutral",
        delta_convention=None, day_count="ACT/365F", extrapolate=false))]
    #[allow(clippy::too_many_arguments)]
    fn with_fx_smile(
        &self,
        pair: &str,
        smiles: &Bound<'_, PyDict>,
        butterfly: &str,
        at_the_money: &str,
        delta_convention: Option<&str>,
        day_count: &str,
        extrapolate: bool,
    ) -> PyResult<Self> {
        let pair: oxi_ito::FxPair = pair.parse().map_err(raise)?;
        let volatility = volatility::read_smiles(
            pair,
            self.0.as_of(),
            smiles,
            butterfly,
            at_the_money,
            delta_convention,
        )?;
        self.set_volatility(&pair.to_string(), volatility, day_count, extrapolate)
    }

    /// Change the spot price of an underlying.
    fn with_spot(&self, underlying: &str, spot: f64) -> PyResult<Self> {
        self.0.with_spot(underlying, spot).map(Self).map_err(raise)
    }

    /// Add or change the volatility of an underlying.
    ///
    /// `volatility` is one number, where 0.2 is 20%; a dictionary of volatilities by
    /// expiry date; a dictionary of such dictionaries by strike for each expiry date;
    /// a function of the years to expiry and the strike; or a `Heston` model, whose
    /// parameters are then its quotes.
    ///
    /// Between expiries, total variance is linear in time. The first volatility also
    /// applies before its expiry, and the last one after it if `extrapolate` is true.
    /// Between strikes, variance is "linear", or a "cubic" spline if `strikes` says
    /// so. Beyond the first and last strike, the slope of the smile fades over about one
    /// standard deviation of the price. `day_count`
    /// measures time from the evaluation date.
    #[pyo3(signature = (underlying, volatility, *, strikes="linear", day_count="ACT/365F",
        extrapolate=false))]
    fn with_volatility(
        &self,
        underlying: &str,
        volatility: volatility::VolatilityInput<'_>,
        strikes: &str,
        day_count: &str,
        extrapolate: bool,
    ) -> PyResult<Self> {
        self.set_volatility(
            underlying,
            volatility.read(strikes)?,
            day_count,
            extrapolate,
        )
    }

    /// Add the same amount to every volatility given for an underlying.
    ///
    /// Between quotes, volatility changes by nearly the same amount.
    /// Smiles by delta keep their risk reversals and butterflies. In a `Heston` model, the
    /// square roots of both variances change.
    fn with_volatility_shift(&self, underlying: &str, shift: f64) -> PyResult<Self> {
        let market = self.0.with_volatility_shift(underlying, shift);
        market.map(Self).map_err(raise)
    }

    /// Let the volatility of an underlying move at random as in a `Heston` model, scaled so that
    /// European options stay worth what the volatilities given for it say.
    ///
    /// This is also known as stochastic local volatility. `mixing` is the share of the model's
    /// volatility of variance to use, from 0 to 1. With 0, all moves of volatility come from the
    /// price, which is local volatility. With 1 and a model fitted to the same volatilities,
    /// nearly all of them come from the model. Quotes for barrier options and touches tell which
    /// share is right.
    ///
    /// Options with barriers or early exercise use it by themselves, and all others in
    /// `MonteCarlo`. The model needs a variance above zero today and no jumps. Sensitivities to
    /// volatilities keep its parameters. A new volatility of the underlying ends it.
    #[pyo3(signature = (underlying, model, *, mixing=1.0))]
    fn with_random_variance(
        &self,
        underlying: &str,
        model: &volatility::Heston,
        mixing: f64,
    ) -> PyResult<Self> {
        let market = self.0.with_random_variance(underlying, model.0, mixing);
        market.map(Self).map_err(raise)
    }

    /// The model and the mixing given to `with_random_variance`, or None.
    fn random_variance(&self, underlying: &str) -> PyResult<Option<(volatility::Heston, f64)>> {
        let surface = self.0.volatility_surface(underlying).map_err(raise)?;
        let found = surface.random_variance();
        Ok(found.map(|(model, mixing)| (volatility::Heston(model), mixing)))
    }

    /// Set the correlation of two underlyings, between -1 and 1.
    ///
    /// It is that of their daily returns, for prices as they are quoted: a share and
    /// "EURUSD" are positively correlated if the share tends to rise with the euro.
    fn with_correlation(&self, first: &str, second: &str, value: f64) -> PyResult<Self> {
        let market = self.0.with_correlation(first, second, value);
        market.map(Self).map_err(raise)
    }

    /// Set several correlations at once, by pairs of names: `{("ACME", "BOLT"): 0.6}`.
    ///
    /// Correlations that no real prices could have together are an error. Setting them
    /// at once avoids such errors on the way.
    fn with_correlations(&self, correlations: HashMap<(String, String), f64>) -> PyResult<Self> {
        let mut all: Vec<_> = (correlations.iter())
            .map(|((a, b), &value)| (&a[..], &b[..], value))
            .collect();
        all.sort_by_key(|x| (x.0, x.1));
        for &(a, b, _) in &all {
            if a < b && all.iter().any(|x| (x.0, x.1) == (b, a)) {
                return Err(invalid(format!("{a:?} and {b:?} are given twice")));
            }
        }
        let market = self.0.with_correlations(&all);
        market.map(Self).map_err(raise)
    }

    /// The correlation of two underlyings.
    fn correlation(&self, first: &str, second: &str) -> PyResult<f64> {
        self.0.correlation(first, second).map_err(raise)
    }

    /// All correlations, by pairs of names in alphabetical order.
    #[getter]
    fn correlations<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let dict = PyDict::new(py);
        for (first, second, value) in self.0.correlations() {
            dict.set_item((first, second), value)?;
        }
        Ok(dict)
    }

    /// Add or change the volatilities of the rates of an index, one period at a time.
    ///
    /// `volatility` is one number; a dictionary of volatilities by date; or a dictionary of such
    /// dictionaries by strike for each date. Dates are those on which a rate is fixed. Between
    /// dates and strikes, volatility follows straight lines. It stays the same before the first
    /// date and beyond the outer strikes, and after the last date if `extrapolate` is true.
    ///
    /// A dictionary by date can also hold a `Sabr` model for each. Volatilities then depend on the
    /// forward rate too. Between dates, parameters follow straight lines, for which the models need
    /// the same `beta`, `shift` and `grid`.
    ///
    /// `kind` is "normal", for absolute moves, where 0.008 is 80 basis points in a year; or
    /// "lognormal", for relative moves, where 0.2 is 20%. `shift` is added to rates and strikes of
    /// lognormal volatilities, so that rates down to `-shift` are possible. It is that of `Sabr`
    /// models unless given.
    ///
    /// For averages of overnight rates, volatilities are those of the rate for a period before it
    /// begins, dates are those of its first fixing, and during the period the volatility falls to
    /// zero in a straight line. If `whole_periods` is true, volatilities hold until the last
    /// fixing of each period instead, and dates are those of that fixing.
    #[pyo3(signature = (index, volatility, *, kind="normal", shift=0.0, day_count="ACT/365F",
        extrapolate=false, whole_periods=false))]
    #[allow(clippy::too_many_arguments)]
    fn with_caplet_volatility(
        &self,
        index: &str,
        volatility: rate_options::CapletInput<'_>,
        kind: &str,
        shift: f64,
        day_count: &str,
        extrapolate: bool,
        whole_periods: bool,
    ) -> PyResult<Self> {
        let index = read_rate_index(index)?;
        let volatility = volatility.read()?;
        let model = volatility.sabr_models().first().map(|m| m.1);
        let kind = rate_options::kind_with(kind, shift, model)?;
        let mut volatility = (volatility.with_kind(kind))
            .and_then(|v| v.with_day_count(day_count.parse()?))
            .map_err(raise)?;
        if extrapolate {
            volatility = volatility.with_extrapolation();
        }
        if whole_periods {
            volatility = volatility.with_whole_periods();
        }
        let market = self.0.with_caplet_volatility(index, volatility);
        market.map(Self).map_err(raise)
    }

    /// Add or replace the volatilities of the rates of an index, from quotes for whole caps.
    ///
    /// Markets quote one volatility for all periods of a cap. Those of single periods, which a
    /// `CapFloor` needs, are solved from them on first use, and again after a change of a curve.
    ///
    /// `quotes` is a dictionary by length, such as `{"1Y": 0.0062, "2Y": 0.0071}` for volatilities
    /// at the money, or of dictionaries by strike, where "ATM" can stand for the strike at the
    /// money. The periods that a cap has beyond the next shorter one share one volatility.
    ///
    /// `kind`, `shift`, `day_count`, `extrapolate` and `whole_periods` work as in
    /// `with_caplet_volatility`. For averages of overnight rates, quotes themselves hold until the
    /// last fixing of each period, unless `falling_quotes` is true. Whether that is right in every
    /// currency is not certain: see "Please check by hand" on the page of sources.
    ///
    /// Other arguments describe the quoted caps, which start on the usual spot date, and work as
    /// in `CapFloor.from_tenor`.
    #[pyo3(signature = (index, quotes, *, kind="normal", shift=0.0, day_count="ACT/365F",
        extrapolate=false, whole_periods=false, falling_quotes=false, first_period=None,
        discount_curve=None, step=None, payment_lag=0, averaging="compounded", lookback=0,
        lockout=0, observation_shift=false))]
    #[allow(clippy::too_many_arguments)]
    fn with_cap_quotes(
        &self,
        index: &str,
        quotes: &Bound<'_, PyDict>,
        kind: &str,
        shift: f64,
        day_count: &str,
        extrapolate: bool,
        whole_periods: bool,
        falling_quotes: bool,
        first_period: Option<bool>,
        discount_curve: Option<String>,
        step: Option<&str>,
        payment_lag: i32,
        averaging: &str,
        lookback: i32,
        lockout: i32,
        observation_shift: bool,
    ) -> PyResult<Self> {
        let index = read_rate_index(index)?;
        let accrual = read_accrual(averaging, lookback, lockout, observation_shift)?;
        let mut quotes = rate_options::read_cap_quotes(index, quotes)?
            .with_kind(rate_options::read_kind(kind, shift)?)
            .and_then(|q| q.with_day_count(day_count.parse()?))
            .map_err(raise)?;
        if extrapolate {
            quotes = quotes.with_extrapolation();
        }
        if whole_periods {
            quotes = quotes.with_whole_periods();
        }
        if falling_quotes {
            quotes = quotes.with_falling_quotes();
        }
        if let Some(included) = first_period {
            quotes = quotes.with_first_period(included);
        }
        if let Some(name) = discount_curve {
            quotes = quotes.with_discount_curve(name);
        }
        if let Some(step) = step {
            quotes = quotes.with_step(read(step)?);
        }
        if payment_lag != 0 {
            quotes = quotes.with_payment_lag(payment_lag);
        }
        if accrual != oxi_ito::OvernightAccrual::default() {
            quotes = quotes.with_accrual(accrual);
        }
        self.0.with_cap_quotes(quotes).map(Self).map_err(raise)
    }

    /// Quotes for whole caps that differ so much from those of the next lengths that they may be
    /// mistaken. All of them are used nevertheless.
    ///
    /// Each comes with a reason: "falling variance" if its square times the length of the cap is
    /// less than for the next shorter one, or "jump" if the periods that the cap adds have over
    /// 1.5 times the volatility of both those before and those after, or less than both divided
    /// by 1.5. Volatility can truly differ that much, such as around a meeting of a central bank.
    fn unusual_cap_quotes(&self, py: Python<'_>, index: &str) -> PyResult<Vec<(String, &str)>> {
        let index = read_rate_index(index)?;
        let found = py.detach(|| self.0.unusual_cap_quotes(index));
        let name = |why: &oxi_ito::UnusualQuote| match why {
            oxi_ito::UnusualQuote::FallingVariance => "falling variance",
            oxi_ito::UnusualQuote::Jump => "jump",
            _ => "other",
        };
        let found = found.map_err(raise)?.iter();
        Ok(found
            .map(|(label, why)| (label.clone(), name(why)))
            .collect())
    }

    /// Volatilities of single periods, by date and strike: those given to
    /// `with_caplet_volatility`, or those solved from the quotes of `with_cap_quotes`.
    fn caplet_volatilities<'py>(
        &self,
        py: Python<'py>,
        index: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let index = read_rate_index(index)?;
        let surface = py.detach(|| self.0.caplet_volatility_surface(index));
        labelled(py, surface.map_err(raise)?.quotes())
    }

    /// The caplet volatility of an index on a date, at a strike. If it comes from a `Sabr` model, give
    /// the `forward` rate too.
    #[pyo3(signature = (index, date, strike, forward=None))]
    fn caplet_volatility(
        &self,
        index: &str,
        date: &Bound<'_, PyDate>,
        strike: f64,
        forward: Option<f64>,
    ) -> PyResult<f64> {
        let index = read_rate_index(index)?;
        let forward = forward.unwrap_or(f64::NAN);
        let found = (self.0).caplet_volatility(index, read_date(date)?, strike, forward);
        found.map_err(raise)
    }

    /// The volatilities given for an index, by label, in the order they were given.
    ///
    /// Labels are "VOL" for a single volatility, or the date, followed by the strike if there are
    /// any. For quotes of whole caps, they are the length and the strike, such as "5Y ATM". For `Sabr`
    /// models, they are the date and "ALPHA", "NU" or "RHO", and a last one, "SHIFT", which is added
    /// to every volatility.
    fn caplet_volatility_quotes<'py>(
        &self,
        py: Python<'py>,
        index: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let index = read_rate_index(index)?;
        let quotes = self.0.caplet_volatility_quotes(index).map_err(raise)?;
        labelled(py, quotes)
    }

    /// Change every volatility given for an index. Values follow the order of
    /// `caplet_volatility_quotes(index)`.
    fn with_caplet_volatility_quotes(&self, index: &str, values: Vec<f64>) -> PyResult<Self> {
        let index = read_rate_index(index)?;
        let market = self.0.with_caplet_volatility_quotes(index, &values);
        market.map(Self).map_err(raise)
    }

    /// Add the same amount to every volatility given for an index.
    fn with_caplet_volatility_shift(&self, index: &str, shift: f64) -> PyResult<Self> {
        let index = read_rate_index(index)?;
        let market = self.0.with_caplet_volatility_shift(index, shift);
        market.map(Self).map_err(raise)
    }

    /// Add or replace the volatilities of swaps on an index, for `Swaption`.
    ///
    /// `volatility` is one number, or a dictionary by expiry of dictionaries by length of the swap:
    /// `{"1Y": {"5Y": 0.0078, "10Y": 0.0075}}`. An expiry is a date, or a time from the market date.
    /// Instead of one number, a swap can have a dictionary by strike. Strikes are rates, or
    /// distances from the forward rate in basis points, such as "ATM" and "ATM-50".
    ///
    /// `smiles` is for volatilities given at the money. It has the same form, for fewer swaps if
    /// you like, and says how far volatilities at other strikes lie above the one at the money:
    /// `{"1Y": {"10Y": {"ATM-50": 0.0003, "ATM+50": 0.0002}}}`.
    ///
    /// Instead of volatilities, every swap can have a `Sabr` model. Their parameters then follow
    /// straight lines, for which the models need the same `beta`, `shift` and `grid`.
    ///
    /// Between expiries, lengths and strikes, volatility follows straight lines. It stays the same
    /// before the first expiry, below the shortest length and beyond the outer strikes, and if
    /// `extrapolate` is true also for later expiries and longer swaps. Volatilities given by
    /// distance from the forward rate move with that rate.
    ///
    /// `kind` is "normal", for absolute moves, where 0.008 is 80 basis points in a year; or
    /// "lognormal", for relative moves, where 0.2 is 20%. `shift` is added to rates and strikes of
    /// lognormal volatilities, so that rates down to `-shift` are possible.
    #[pyo3(signature = (index, volatility, *, smiles=None, kind="normal", shift=0.0,
        day_count="ACT/365F", extrapolate=false))]
    #[allow(clippy::too_many_arguments)]
    fn with_swaption_volatility(
        &self,
        index: &str,
        volatility: swaptions::SwaptionInput<'_>,
        smiles: Option<&Bound<'_, PyDict>>,
        kind: &str,
        shift: f64,
        day_count: &str,
        extrapolate: bool,
    ) -> PyResult<Self> {
        let index = read_rate_index(index)?;
        let mut volatility = volatility.read(smiles, kind, shift, day_count)?;
        if extrapolate {
            volatility = volatility.with_extrapolation();
        }
        let market = self.0.with_swaption_volatility(index, volatility);
        market.map(Self).map_err(raise)
    }

    /// The volatility of a swap rate up to an expiry date, at a strike. `length` is that of the
    /// swap, such as "10Y", and `forward` its forward rate, which matters if strikes were given as
    /// distances from it.
    fn swaption_volatility(
        &self,
        index: &str,
        expiry: &Bound<'_, PyDate>,
        length: &str,
        strike: f64,
        forward: f64,
    ) -> PyResult<f64> {
        let index = read_rate_index(index)?;
        let (expiry, length) = (read_date(expiry)?, read(length)?);
        let found = (self.0).swaption_volatility(index, expiry, length, strike, forward);
        found.map_err(raise)
    }

    /// The volatilities given for swaps on an index, by label, in the order they were given.
    ///
    /// Labels are "VOL" for a single volatility, or expiry, length and strike, such as
    /// "5Y 10Y ATM". Those of `smiles` come last and end in "SMILE". For `Sabr` models, they are such
    /// as "5Y 10Y ALPHA", and a last one, "SHIFT", is added to every volatility.
    fn swaption_volatility_quotes<'py>(
        &self,
        py: Python<'py>,
        index: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let index = read_rate_index(index)?;
        let surface = self.0.swaption_volatility_surface(index).map_err(raise)?;
        labelled(py, surface.quotes())
    }

    /// Change every volatility given for swaps on an index. Values follow the order of
    /// `swaption_volatility_quotes(index)`.
    fn with_swaption_volatility_quotes(&self, index: &str, values: Vec<f64>) -> PyResult<Self> {
        let index = read_rate_index(index)?;
        let market = self.0.with_swaption_volatility_quotes(index, &values);
        market.map(Self).map_err(raise)
    }

    /// Add the same amount to every volatility given for swaps on an index. Those of `smiles`,
    /// which are differences, stay as they are.
    fn with_swaption_volatility_shift(&self, index: &str, shift: f64) -> PyResult<Self> {
        let index = read_rate_index(index)?;
        let market = self.0.with_swaption_volatility_shift(index, shift);
        market.map(Self).map_err(raise)
    }

    /// Fit a `Sabr` model for each date to the smiles of single periods that the market holds for an
    /// index.
    ///
    /// They come from `with_caplet_volatility` or from quotes for whole caps. Models replace those
    /// quotes and no longer follow them. `beta` and `grid` work as in `Sabr`, and `weights` and
    /// `exact_at_the_money` as in `fit_sabr`, with a list of weights for all smiles together.
    /// `shift` is that of lognormal volatilities, or zero, unless given. On overnight rates, forward
    /// rates are those of periods of three months, unless `period` is another length.
    ///
    /// The result holds the market with the models, and a report for each smile.
    #[pyo3(signature = (index, *, beta=0.5, shift=None, exact_at_the_money=false, weights=None,
        grid=false, period=None))]
    #[allow(clippy::too_many_arguments)]
    fn fit_sabr_caps(
        &self,
        py: Python<'_>,
        index: &str,
        beta: f64,
        shift: Option<f64>,
        exact_at_the_money: bool,
        weights: Option<&Bound<'_, PyAny>>,
        grid: bool,
        period: Option<&str>,
    ) -> PyResult<sabr::SabrMarketFit> {
        let terms = sabr::Terms {
            beta,
            shift,
            exact: exact_at_the_money,
            weights,
            grid,
        };
        sabr::fit_caps(self, py, index, &terms, period)
    }

    /// Fit a `Sabr` model to the smile of each swap that the market holds volatilities for.
    ///
    /// If volatilities were given at the money and as `smiles`, models are fitted to the swaps that
    /// have a smile, and return their quote at the money exactly. For all others, `nu` and `rho`
    /// follow straight lines between those, and `alpha` comes from the quote at the money.
    ///
    /// Arguments work as in `fit_sabr_caps`. Forward swap rates discount on the index's own curve
    /// unless `discount_curve` names another.
    #[pyo3(signature = (index, *, beta=0.5, shift=None, exact_at_the_money=false, weights=None,
        grid=false, discount_curve=None))]
    #[allow(clippy::too_many_arguments)]
    fn fit_sabr_swaptions(
        &self,
        py: Python<'_>,
        index: &str,
        beta: f64,
        shift: Option<f64>,
        exact_at_the_money: bool,
        weights: Option<&Bound<'_, PyAny>>,
        grid: bool,
        discount_curve: Option<&str>,
    ) -> PyResult<sabr::SabrMarketFit> {
        let terms = sabr::Terms {
            beta,
            shift,
            exact: exact_at_the_money,
            weights,
            grid,
        };
        sabr::fit_swaptions(self, py, index, &terms, discount_curve)
    }

    /// Change one volatility quote. `volatility_quotes` lists the labels.
    fn with_volatility_quote(&self, underlying: &str, label: &str, value: f64) -> PyResult<Self> {
        let market = self.0.with_volatility_quote(underlying, label, value);
        market.map(Self).map_err(raise)
    }

    /// Change every volatility quote. Values follow the order of
    /// `volatility_quotes(underlying)`.
    fn with_volatility_quotes(&self, underlying: &str, values: Vec<f64>) -> PyResult<Self> {
        let market = self.0.with_volatility_quotes(underlying, &values);
        market.map(Self).map_err(raise)
    }

    /// Volatility quotes of an underlying, by label, in the order they were given.
    ///
    /// Labels are "VOL" for a single volatility, or the expiry date, followed by the
    /// strike or by "ATM", "25RR" or "25BF". Those of a `Heston` model are the names of its
    /// parameters, such as "MEAN REVERSION". A function has no quotes.
    fn volatility_quotes<'py>(
        &self,
        py: Python<'py>,
        underlying: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let surface = self.0.volatility_surface(underlying).map_err(raise)?;
        labelled(py, surface.quotes())
    }

    /// Check the volatility of an underlying for arbitrage, at the expiries and
    /// strikes for which it was given.
    ///
    /// Returns what was found, so an empty list is good news. Volatilities between
    /// the strikes are not checked. Local volatility needs a surface that passes.
    fn volatility_arbitrage(
        &self,
        py: Python<'_>,
        underlying: &str,
    ) -> PyResult<Vec<volatility::Arbitrage>> {
        let found = py.detach(|| self.0.volatility_arbitrage(underlying));
        let found = found.map_err(raise)?.into_iter();
        Ok(found.map(volatility::Arbitrage).collect())
    }

    /// Change the volatility quotes of an underlying as little as possible, so that
    /// `volatility_arbitrage` finds nothing.
    ///
    /// "Little" is measured by the sum of squared changes. Quotes without arbitrage stay
    /// exactly as they are. Compare `volatility_quotes` before and after to see what
    /// moved: a large change often means that a quote is old or wrong.
    fn with_arbitrage_removed(&self, py: Python<'_>, underlying: &str) -> PyResult<Self> {
        let market = py.detach(|| self.0.with_arbitrage_removed(underlying));
        market.map(Self).map_err(raise)
    }

    /// The strike at which a "call" or "put" has a delta of a given size, such as
    /// 0.25, at the volatility of that strike.
    ///
    /// `convention` works as in `EuropeanOption.quoted_delta`.
    #[pyo3(signature = (underlying, kind, delta, expiry, *, convention=None))]
    fn strike_for_delta(
        &self,
        py: Python<'_>,
        underlying: &str,
        kind: &str,
        delta: f64,
        expiry: &Bound<'_, PyDate>,
        convention: Option<&str>,
    ) -> PyResult<f64> {
        let (kind, expiry) = (options::read_kind(kind)?, read_date(expiry)?);
        let convention = volatility::read_convention(self, underlying, expiry, convention)?;
        py.detach(|| {
            self.0
                .strike_for_delta(underlying, kind, delta, expiry, convention)
        })
        .map_err(raise)
    }

    /// Names of the underlyings, in alphabetical order.
    #[getter]
    fn underlying_names(&self) -> Vec<String> {
        self.0.underlying_names().map(str::to_owned).collect()
    }

    /// The spot price of an underlying.
    fn spot(&self, underlying: &str) -> PyResult<f64> {
        Ok(self.0.underlying(underlying).map_err(raise)?.spot())
    }

    /// The `Heston` model of an underlying, or None if its volatility is no model.
    fn heston(&self, underlying: &str) -> PyResult<Option<volatility::Heston>> {
        let surface = self.0.volatility_surface(underlying).map_err(raise)?;
        Ok(surface.heston_model().map(volatility::Heston))
    }

    /// Find the `Heston` model that fits the volatility of an underlying best.
    ///
    /// Quotes by strike or by delta are fitted where they were given. For any other
    /// volatility, or to choose yourself, give `strikes` by expiry date. With `jumps`, the
    /// model also has `Jumps`.
    ///
    /// `weights` says how much each quote counts: "equal", "vega" for errors that count
    /// about as they change prices, or a function of expiry and strike that returns a
    /// number, where zero leaves a quote out.
    ///
    /// `limits` keeps parameters in a range, or fixes them: `{"correlation": (-0.9, 0),
    /// "mean_reversion": 2.0}`. Names are those of `Heston` or of its quotes. The search
    /// begins with several guesses unless you give a `start`, such as the model of
    /// yesterday, which is faster.
    ///
    /// The result holds the model, the market with it, and a report of the fit.
    #[pyo3(signature = (underlying, *, jumps=false, weights=None, limits=None, start=None,
        strikes=None))]
    #[allow(clippy::too_many_arguments)]
    fn fit_heston(
        &self,
        py: Python<'_>,
        underlying: &str,
        jumps: bool,
        weights: Option<&Bound<'_, PyAny>>,
        limits: Option<&Bound<'_, PyDict>>,
        start: Option<&volatility::Heston>,
        strikes: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<calibration::HestonFit> {
        calibration::fit(self, py, underlying, jumps, weights, limits, start, strikes)
    }

    /// The volatility of an underlying up to an expiry date, at a strike or, without
    /// one, at the forward price.
    #[pyo3(signature = (underlying, expiry, strike=None))]
    fn volatility(
        &self,
        py: Python<'_>,
        underlying: &str,
        expiry: &Bound<'_, PyDate>,
        strike: Option<f64>,
    ) -> PyResult<f64> {
        let expiry = read_date(expiry)?;
        py.detach(|| self.0.volatility(underlying, expiry, strike))
            .map_err(raise)
    }

    /// The price agreed today for an underlying to be delivered on a date. For a
    /// currency option, that is the spot date of its expiry.
    fn forward(&self, py: Python<'_>, underlying: &str, date: &Bound<'_, PyDate>) -> PyResult<f64> {
        let date = read_date(date)?;
        py.detach(|| self.0.forward(underlying, date))
            .map_err(raise)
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
        let underlyings: Vec<&str> = self.0.underlying_names().collect();
        let underlyings = if underlyings.is_empty() {
            String::new()
        } else {
            format!(", underlyings={underlyings:?}")
        };
        format!(
            "Market(as_of={}, curves={names:?}{underlyings})",
            self.0.as_of()
        )
    }
}

impl Market {
    fn set_volatility(
        &self,
        underlying: &str,
        volatility: oxi_ito::Volatility,
        day_count: &str,
        extrapolate: bool,
    ) -> PyResult<Self> {
        let volatility = volatility.with_day_count(read(day_count)?).map_err(raise)?;
        let volatility = if extrapolate {
            volatility.with_extrapolation()
        } else {
            volatility
        };
        let market = self.0.with_volatility(underlying, volatility);
        market.map(Self).map_err(raise)
    }
}

fn labelled(py: Python<'_>, items: Vec<(String, f64)>) -> PyResult<Bound<'_, PyDict>> {
    let dict = PyDict::new(py);
    for (label, value) in items {
        dict.set_item(label, value)?;
    }
    Ok(dict)
}

/// Pairs derivatives with the labels of a curve's quotes.
fn label_slopes<'py>(
    py: Python<'py>,
    market: &Market,
    curve: &str,
    slopes: Vec<f64>,
) -> PyResult<Bound<'py, PyDict>> {
    let labels = market.0.quotes(curve).map_err(raise)?.into_iter();
    let items = labels.zip(slopes);
    labelled(
        py,
        items.map(|((label, _), slope)| (label, slope)).collect(),
    )
}

/// An overnight indexed swap: a fixed rate against an averaged overnight rate.
///
/// Both legs pay on the same dates. The swap holds no market data, so one swap can be
/// priced against any number of markets.
#[pyclass(frozen, module = "oxi_ito")]
struct OvernightSwap(oxi_ito::OvernightSwap);

#[pymethods]
impl OvernightSwap {
    /// Create a swap from its length.
    ///
    /// Give either `trade_date`, for the index's usual start zero to two
    /// business days later, or an explicit `start`. The holder pays the fixed rate unless
    /// `receive_fixed` is true. `spread` is added to the overnight rate, and
    /// `payment_lag` is in business days. Cash flows are discounted on the
    /// index's own curve unless `discount_curve` names another.
    ///
    /// Payments are `step` apart. Overnight rates are "compounded", or averaged
    /// if `averaging` is "simple". `lookback` uses rates from that many business
    /// days earlier, and `observation_shift` also takes their day weights from
    /// those dates. `lockout` repeats one rate for the last business days of
    /// each period.
    #[staticmethod]
    #[pyo3(signature = (tenor, *, index="ESTR", trade_date=None, start=None, fixed_rate=0.0,
        notional=1.0, receive_fixed=false, spread=0.0, payment_lag=0, discount_curve=None,
        step="1Y", averaging="compounded", lookback=0, lockout=0,
        observation_shift=false))]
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
        step: &str,
        averaging: &str,
        lookback: i32,
        lockout: i32,
        observation_shift: bool,
    ) -> PyResult<Self> {
        let step = read(step)?;
        let accrual = read_accrual(averaging, lookback, lockout, observation_shift)?;
        let index = read_index(index)?;
        let tenor: Tenor = read(tenor)?;
        let swap = match (trade_date, start) {
            (Some(date), None) => oxi_ito::OvernightSwap::new(index, read_date(date)?, tenor),
            (None, Some(date)) => oxi_ito::OvernightSwap::starting(index, read_date(date)?, tenor),
            _ => return Err(invalid("give either trade_date or start".to_owned())),
        };
        let side = read_side(receive_fixed);
        let swap = swap
            .and_then(|s| s.with_step(step))
            .and_then(|s| {
                s.with_side(side)
                    .with_accrual(accrual)
                    .with_notional(notional)
            })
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
        write_dates(py, self.0.schedule().dates().iter().copied())
    }

    /// Value the swap in a market.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<SwapValue> {
        let value = py.detach(|| self.0.price(&market.0)).map_err(raise)?;
        Ok(SwapValue(value))
    }

    /// Exact derivative of the NPV with respect to each quote of a curve.
    ///
    /// Values are per unit of quote; multiply by 1e-4 for one basis point of rate.
    /// `curve` can be any curve the swap depends on, including one that only
    /// affects it by discounting the quotes of another curve.
    fn quote_sensitivities<'py>(
        &self,
        py: Python<'py>,
        market: &Market,
        curve: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let slopes = py.detach(|| self.0.quote_sensitivities(&market.0, curve));
        label_slopes(py, market, curve, slopes.map_err(raise)?)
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

/// A swap of a fixed rate against a term rate such as EURIBOR.
///
/// The swap holds no market data, so one swap can be priced against any number of
/// markets.
#[pyclass(frozen, module = "oxi_ito")]
struct TermSwap(oxi_ito::TermSwap);

#[pymethods]
impl TermSwap {
    /// Create a swap from its length.
    ///
    /// Give either `trade_date`, for a start two business days later, or an
    /// explicit `start`. The holder pays the fixed rate unless `receive_fixed` is
    /// true. The floating leg pays the index, plus `spread`, each time it matures.
    /// Fixed payments are `fixed_step` apart and accrue on `fixed_day_count`. Cash
    /// flows are discounted on the index's own curve unless `discount_curve`
    /// names another.
    #[staticmethod]
    #[pyo3(signature = (tenor, *, index, trade_date=None, start=None, fixed_rate=0.0,
        notional=1.0, receive_fixed=false, spread=0.0, discount_curve=None,
        fixed_step="1Y", fixed_day_count="30/360"))]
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
        discount_curve: Option<String>,
        fixed_step: &str,
        fixed_day_count: &str,
    ) -> PyResult<Self> {
        let index: TermIndex = index.parse().map_err(raise)?;
        let tenor: Tenor = read(tenor)?;
        let (step, day_count) = (read(fixed_step)?, read(fixed_day_count)?);
        let swap = match (trade_date, start) {
            (Some(date), None) => oxi_ito::TermSwap::new(index, read_date(date)?, tenor),
            (None, Some(date)) => oxi_ito::TermSwap::starting(index, read_date(date)?, tenor),
            _ => return Err(invalid("give either trade_date or start".to_owned())),
        };
        let swap = swap
            .and_then(|s| {
                s.with_side(read_side(receive_fixed))
                    .with_notional(notional)
            })
            .and_then(|s| s.with_fixed_rate(fixed_rate))
            .and_then(|s| s.with_spread(spread))
            .and_then(|s| s.with_fixed_step(step))
            .and_then(|s| s.with_fixed_day_count(day_count))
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

    /// Accrual dates of the fixed leg, first to last.
    #[getter]
    fn fixed_dates<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDate>>> {
        write_dates(py, self.0.fixed_schedule().dates().iter().copied())
    }

    /// Accrual dates of the floating leg, first to last.
    #[getter]
    fn floating_dates<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDate>>> {
        write_dates(py, self.0.floating_schedule().dates().iter().copied())
    }

    /// Value the swap in a market.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<TermSwapValue> {
        let value = py.detach(|| self.0.price(&market.0)).map_err(raise)?;
        Ok(TermSwapValue(value))
    }

    /// Exact derivative of the NPV with respect to each quote of a curve.
    ///
    /// Values are per unit of quote; multiply by 1e-4 for one basis point of rate.
    /// `curve` can be any curve the swap depends on. For the discount curve, the
    /// result includes its effect on the forecast curve, if that curve's quotes
    /// are discounted on it.
    fn quote_sensitivities<'py>(
        &self,
        py: Python<'py>,
        market: &Market,
        curve: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let slopes = py.detach(|| self.0.quote_sensitivities(&market.0, curve));
        label_slopes(py, market, curve, slopes.map_err(raise)?)
    }

    fn __repr__(&self) -> String {
        let s = &self.0;
        let dates = s.fixed_schedule().dates();
        let (Some(start), Some(end)) = (dates.first(), dates.last()) else {
            return "TermSwap()".to_owned();
        };
        format!(
            "TermSwap({} {start} to {end}, {}, fixed_rate={}, notional={})",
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

/// The value of a term-rate swap and its legs.
///
/// Leg values carry the holder's sign: a paid leg is negative for positive
/// rates.
#[pyclass(frozen, module = "oxi_ito")]
struct TermSwapValue(oxi_ito::TermSwapValue);

#[pymethods]
impl TermSwapValue {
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

    /// Floating spread that makes the swap worth zero, or None if it has ended.
    #[getter]
    fn fair_spread(&self) -> Option<f64> {
        self.0.fair_spread
    }

    /// Value of the fixed leg.
    #[getter]
    fn fixed_leg_npv(&self) -> f64 {
        self.0.fixed_leg_npv
    }

    /// Value of the floating leg, including the spread.
    #[getter]
    fn floating_leg_npv(&self) -> f64 {
        self.0.floating_leg_npv
    }

    /// Change in the fixed leg for one more basis point of fixed rate.
    #[getter]
    fn fixed_leg_bps(&self) -> f64 {
        self.0.fixed_leg_bps
    }

    /// Change in the floating leg for one more basis point of spread.
    #[getter]
    fn floating_leg_bps(&self) -> f64 {
        self.0.floating_leg_bps
    }

    fn __repr__(&self) -> String {
        let rate = self
            .0
            .fair_rate
            .map_or_else(|| "None".to_owned(), |r| r.to_string());
        format!("TermSwapValue(npv={}, fair_rate={rate})", self.0.npv)
    }
}

/// Anything that can be priced.
#[derive(FromPyObject)]
enum AnyInstrument<'py> {
    OvernightSwap(Bound<'py, OvernightSwap>),
    TermSwap(Bound<'py, TermSwap>),
    Bond(Bound<'py, instruments::Bond>),
    FloatingRateBond(Bound<'py, instruments::FloatingRateBond>),
    Deposit(Bound<'py, instruments::Deposit>),
    Fra(Bound<'py, instruments::Fra>),
    RateFuture(Bound<'py, instruments::RateFuture>),
    CapFloor(Bound<'py, rate_options::CapFloor>),
    Swaption(Bound<'py, swaptions::Swaption>),
    EuropeanOption(Bound<'py, options::EuropeanOption>),
    AmericanOption(Bound<'py, options::AmericanOption>),
    DigitalOption(Bound<'py, options::DigitalOption>),
    BarrierOption(Bound<'py, options::BarrierOption>),
    TouchOption(Bound<'py, options::TouchOption>),
    BermudanOption(Bound<'py, options::BermudanOption>),
    PayoffOption(Bound<'py, options::PayoffOption>),
    AsianOption(Bound<'py, options::AsianOption>),
    LookbackOption(Bound<'py, options::LookbackOption>),
    VarianceSwap(Bound<'py, options::VarianceSwap>),
    RainbowOption(Bound<'py, baskets::RainbowOption>),
    SpreadOption(Bound<'py, baskets::SpreadOption>),
    BasketOption(Bound<'py, baskets::BasketOption>),
}

/// Anything that can be priced, here, by simulation or under a model.
#[derive(FromPyObject)]
enum AnyValued<'py> {
    Instrument(AnyInstrument<'py>),
    PathOption(Bound<'py, simulation::PathOption>),
    BermudanSwaption(Bound<'py, early_rates::BermudanSwaption>),
    CallableBond(Bound<'py, early_rates::CallableBond>),
}

type SimulateFn<'a> =
    Box<dyn Fn(&oxi_ito::Market) -> oxi_ito::Result<oxi_ito::SimulatedValue> + Send + Sync + 'a>;

impl AnyValued<'_> {
    /// How to price it without simulation.
    fn instrument(&self) -> PyResult<&AnyInstrument<'_>> {
        match self {
            Self::Instrument(x) => Ok(x),
            Self::PathOption(_) => Err(raise(Error::Unsupported(
                "a PathOption needs simulation=MonteCarlo()".to_owned(),
            ))),
            Self::BermudanSwaption(_) | Self::CallableBond(_) => Err(raise(Error::Unsupported(
                "this needs a model: give model=HullWhite(...), or a function that fits one"
                    .to_owned(),
            ))),
        }
    }

    /// As something that a Hull-White model values, if it is.
    fn modelled(&self) -> Option<AnyOption<'_>> {
        Some(match self {
            Self::Instrument(AnyInstrument::CapFloor(x)) => AnyOption::CapFloor(x.clone()),
            Self::Instrument(AnyInstrument::Swaption(x)) => AnyOption::Swaption(x.clone()),
            Self::BermudanSwaption(x) => AnyOption::Bermudan(x.clone()),
            Self::CallableBond(x) => AnyOption::Callable(x.clone()),
            _ => return None,
        })
    }

    fn simulated(&self, engine: oxi_ito::MonteCarloEngine) -> PyResult<SimulateFn<'_>> {
        macro_rules! simulated {
            ($($kind:ident)*) => {
                match self {
                    Self::PathOption(x) => {
                        let option = &x.get().0;
                        Box::new(move |m| engine.price(option, m))
                    }
                    $(Self::Instrument(AnyInstrument::$kind(x)) => {
                        let option = &x.get().0;
                        Box::new(move |m| engine.price(option, m))
                    })*
                    _ => {
                        return Err(raise(Error::Unsupported(
                            "MonteCarlo values options on prices only".to_owned(),
                        )));
                    }
                }
            };
        }
        Ok(
            simulated!(EuropeanOption AmericanOption BermudanOption DigitalOption PayoffOption
            AsianOption LookbackOption BarrierOption TouchOption RainbowOption SpreadOption
            BasketOption),
        )
    }
}

impl AnyInstrument<'_> {
    fn get(&self) -> &dyn oxi_ito::Instrument {
        match self {
            Self::OvernightSwap(x) => &x.get().0,
            Self::TermSwap(x) => &x.get().0,
            Self::Bond(x) => &x.get().0,
            Self::FloatingRateBond(x) => &x.get().0,
            Self::Deposit(x) => &x.get().0,
            Self::Fra(x) => &x.get().0,
            Self::RateFuture(x) => &x.get().0,
            Self::CapFloor(x) => &x.get().0,
            Self::Swaption(x) => &x.get().0,
            Self::EuropeanOption(x) => &x.get().0,
            Self::AmericanOption(x) => &x.get().0,
            Self::DigitalOption(x) => &x.get().0,
            Self::BarrierOption(x) => &x.get().0,
            Self::TouchOption(x) => &x.get().0,
            Self::BermudanOption(x) => &x.get().0,
            Self::PayoffOption(x) => &x.get().0,
            Self::AsianOption(x) => &x.get().0,
            Self::LookbackOption(x) => &x.get().0,
            Self::VarianceSwap(x) => &x.get().0,
            Self::RainbowOption(x) => &x.get().0,
            Self::SpreadOption(x) => &x.get().0,
            Self::BasketOption(x) => &x.get().0,
        }
    }

    fn priced(&self) -> Priced<'_> {
        macro_rules! single {
            ($x:ident) => {{
                let option = &$x.get().0;
                Priced::Single(Box::new(move |m| option.price(m)))
            }};
        }
        macro_rules! several {
            ($x:ident) => {{
                let option = &$x.get().0;
                Priced::Several(Box::new(move |m| option.price(m)))
            }};
        }
        match self {
            Self::EuropeanOption(x) => single!(x),
            Self::AmericanOption(x) => single!(x),
            Self::DigitalOption(x) => single!(x),
            Self::BarrierOption(x) => single!(x),
            Self::TouchOption(x) => single!(x),
            Self::BermudanOption(x) => single!(x),
            Self::PayoffOption(x) => single!(x),
            Self::AsianOption(x) => single!(x),
            Self::LookbackOption(x) => single!(x),
            Self::VarianceSwap(x) => single!(x),
            Self::RainbowOption(x) => several!(x),
            Self::SpreadOption(x) => several!(x),
            Self::BasketOption(x) => several!(x),
            _ => Priced::Other(self.get()),
        }
    }
}

/// Value many instruments in one market, on all available threads.
///
/// The list can mix swaps, bonds, deposits, forward rate agreements, futures, caps, options
/// and variance swaps.
/// Returns their NPVs in order.
#[pyfunction]
fn price_many<'py>(
    py: Python<'py>,
    instruments: Vec<AnyInstrument<'py>>,
    market: &Market,
) -> PyResult<Bound<'py, PyArray1<f64>>> {
    let book: Vec<_> = instruments.iter().map(AnyInstrument::get).collect();
    let values = py.detach(|| oxi_ito::price_many(&book, &market.0));
    Ok(values.map_err(raise)?.into_pyarray(py))
}

/// Value one instrument under many scenarios, on all available threads.
///
/// Each row of `quotes` is one scenario, with columns in the order of
/// `market.quotes(curve)`. Returns one NPV per scenario.
///
/// To move several curves together, give one dictionary of such arrays, by curve
/// name, in place of `curve` and `quotes`.
///
/// Options can also move with these dictionaries, alone or together with curves:
///
/// - `spots`: spot prices by underlying, one per scenario.
/// - `volatility_shifts`: amounts added to every volatility of an underlying, one per
///   scenario.
/// - `volatility_quotes`: rows of quotes by underlying, in the order of
///   `market.volatility_quotes(underlying)`. Shifts are added after these.
/// - `correlations`: correlations by pair of names, one per scenario.
///
/// And for rates:
///
/// - `curve_shifts`: moves of all quotes of a curve, one per scenario. Futures, which are quoted
///   as prices, fall if rates rise.
/// - `caplet_volatility_shifts` and `swaption_volatility_shifts`: amounts added to every volatility
///   of an index, one per scenario.
/// - `caplet_volatility_quotes` and `swaption_volatility_quotes`: rows of quotes by index, in the
///   order of `market.caplet_volatility_quotes(index)` and
///   `market.swaption_volatility_quotes(index)`.
///
/// Shifts are added after quotes. Scenario `i` takes entry `i` of everything that moves, so all need the same number.
/// Moving a spot price leaves the volatility at each strike as it is, or at each delta
/// for smiles by delta. Moving a curve likewise leaves volatilities at each strike, and quotes for
/// whole caps, as they are.
///
/// Give `model` to value swaptions, caps, floors, `BermudanSwaption` and `CallableBond` under a
/// `HullWhite` model. It is a model that stays the same in every scenario, or a function that gets
/// the market and returns a model or the result of `fit_hull_white`. Volatilities can only move
/// with a function, because the model takes the place of the market's.
///
/// Give `simulation=MonteCarlo(...)` to value options by simulation. Every scenario takes the
/// same random numbers, so differences between scenarios are more exact than the values.
#[pyfunction]
#[pyo3(signature = (instrument, market, curve=None, quotes=None, *, spots=None,
    volatility_shifts=None, volatility_quotes=None, correlations=None, curve_shifts=None,
    caplet_volatility_shifts=None, caplet_volatility_quotes=None, swaption_volatility_shifts=None,
    swaption_volatility_quotes=None, model=None, simulation=None))]
#[allow(clippy::too_many_arguments)]
fn scenarios<'py>(
    py: Python<'py>,
    instrument: AnyValued<'py>,
    market: &Market,
    curve: Option<&Bound<'py, PyAny>>,
    quotes: Option<PyArrayLike2<'py, f64>>,
    spots: Option<&Bound<'py, PyDict>>,
    volatility_shifts: Option<&Bound<'py, PyDict>>,
    volatility_quotes: Option<&Bound<'py, PyDict>>,
    correlations: Option<&Bound<'py, PyDict>>,
    curve_shifts: Option<&Bound<'py, PyDict>>,
    caplet_volatility_shifts: Option<&Bound<'py, PyDict>>,
    caplet_volatility_quotes: Option<&Bound<'py, PyDict>>,
    swaption_volatility_shifts: Option<&Bound<'py, PyDict>>,
    swaption_volatility_quotes: Option<&Bound<'py, PyDict>>,
    model: Option<ModelInput<'py>>,
    simulation: Option<&simulation::MonteCarlo>,
) -> PyResult<Bound<'py, PyArray1<f64>>> {
    let width = |name: &str| market.0.quotes(name).map(|q| q.len()).map_err(raise);
    let mut curves: Vec<(String, Vec<f64>)> = Vec::new();
    match (curve.map(|c| (c, c.cast::<PyMapping>())), quotes) {
        (None, None) => {}
        (Some((_, Ok(given))), None) => {
            for item in given.items()?.iter() {
                let (name, quotes): (String, PyArrayLike2<'_, f64>) = item.extract()?;
                let rows = read_rows(width(&name)?, &name, &quotes)?;
                curves.push((name, rows));
            }
        }
        (Some((name, Err(_))), Some(quotes)) => {
            let name: String = name.extract()?;
            let rows = read_rows(width(&name)?, &name, &quotes)?;
            curves.push((name, rows));
        }
        (Some((_, Ok(_))), Some(_)) => {
            return Err(invalid(
                "a dictionary of curves already holds the quotes".to_owned(),
            ));
        }
        (Some((_, Err(_))), None) => return Err(invalid("quotes are missing".to_owned())),
        (None, Some(_)) => return Err(invalid("quotes need the name of a curve".to_owned())),
    }
    let spots = read_columns::<String>(spots)?;
    let shifts = read_columns::<String>(volatility_shifts)?;
    let correlations = read_columns::<(String, String)>(correlations)?;
    let mut surfaces: Vec<(String, Vec<f64>)> = Vec::new();
    for (name, rows) in volatility_quotes.into_iter().flat_map(|d| d.iter()) {
        let (name, rows): (String, PyArrayLike2<'_, f64>) = (name.extract()?, rows.extract()?);
        let surface = market.0.volatility_surface(&name).map_err(raise)?;
        let rows = read_rows(surface.quotes().len(), &name, &rows)?;
        surfaces.push((name, rows));
    }
    let curve_shifts = read_columns::<String>(curve_shifts)?;
    let cap_shifts = read_indexes(read_columns(caplet_volatility_shifts)?)?;
    let swaption_shifts = read_indexes(read_columns(swaption_volatility_shifts)?)?;
    let cap_quotes = read_index_rows(caplet_volatility_quotes, |index| {
        Ok(market.0.caplet_volatility_quotes(index)?.len())
    })?;
    let swaption_quotes = read_index_rows(swaption_volatility_quotes, |index| {
        Ok(market.0.swaption_volatility_surface(index)?.quotes().len())
    })?;

    let mut moves = oxi_ito::Scenarios::new();
    for (name, values) in &curve_shifts {
        moves = moves.with_curve_shifts(name, values);
    }
    for (index, values) in &cap_shifts {
        moves = moves.with_caplet_volatility_shifts(*index, values);
    }
    for (index, values) in &swaption_shifts {
        moves = moves.with_swaption_volatility_shifts(*index, values);
    }
    for (index, rows) in &cap_quotes {
        moves = moves.with_caplet_volatility_quotes(*index, rows);
    }
    for (index, rows) in &swaption_quotes {
        moves = moves.with_swaption_volatility_quotes(*index, rows);
    }
    for (name, rows) in &curves {
        moves = moves.with_curve(name, rows);
    }
    for (name, rows) in &surfaces {
        moves = moves.with_volatility_quotes(name, rows);
    }
    for (name, values) in &spots {
        moves = moves.with_spots(name, values);
    }
    for (name, values) in &shifts {
        moves = moves.with_volatility_shifts(name, values);
    }
    for ((first, second), values) in &correlations {
        moves = moves.with_correlations(first, second, values);
    }
    let values = match (model, simulation) {
        (Some(_), Some(_)) => {
            return Err(invalid("give a model or a simulation, not both".to_owned()));
        }
        (Some(model), None) => {
            let model = model.read()?;
            let volatility = [
                caplet_volatility_shifts,
                caplet_volatility_quotes,
                swaption_volatility_shifts,
                swaption_volatility_quotes,
            ];
            if model.is_fixed() && volatility.iter().any(Option::is_some) {
                return Err(invalid(FIXED_MODEL.to_owned()));
            }
            let option = instrument.modelled().ok_or_else(no_model)?;
            let price = option.under(model);
            py.detach(|| moves.values(&market.0, |m| Ok(price(m)?.npv)))
        }
        (None, Some(engine)) => {
            let price = instrument.simulated(engine.0)?;
            py.detach(|| moves.values(&market.0, |m| Ok(price(m)?.npv)))
        }
        (None, None) => {
            let instrument = instrument.instrument()?.get();
            py.detach(|| moves.npvs(instrument, &market.0))
        }
    };
    Ok(values.map_err(raise)?.into_pyarray(py))
}

fn no_model() -> PyErr {
    raise(Error::Unsupported(
        "a HullWhite model values swaptions, caps, floors, Bermudan swaptions and callable bonds"
            .to_owned(),
    ))
}

const FIXED_MODEL: &str = "a model that stays the same does not use the market's volatilities: \
                           give a function that fits one, such as \
                           model=lambda m: fit_hull_white(options, m)";

fn read_indexes(columns: Vec<(String, Vec<f64>)>) -> PyResult<Vec<(RateIndex, Vec<f64>)>> {
    let read = |(name, values): (String, _)| Ok((read_rate_index(&name)?, values));
    columns.into_iter().map(read).collect()
}

/// Reads scenarios of quotes by index, checking the number of columns.
fn read_index_rows(
    table: Option<&Bound<'_, PyDict>>,
    width: impl Fn(RateIndex) -> oxi_ito::Result<usize>,
) -> PyResult<Vec<(RateIndex, Vec<f64>)>> {
    let items = table.into_iter().flat_map(|d| d.iter());
    let read = items.map(|(name, rows)| {
        let (name, rows): (String, PyArrayLike2<'_, f64>) = (name.extract()?, rows.extract()?);
        let index = read_rate_index(&name)?;
        let rows = read_rows(width(index).map_err(raise)?, &name, &rows)?;
        Ok((index, rows))
    });
    read.collect()
}

/// Reads one number per scenario for each key.
fn read_columns<'py, K: FromPyObjectOwned<'py>>(
    table: Option<&Bound<'py, PyDict>>,
) -> PyResult<Vec<(K, Vec<f64>)>> {
    let items = table.into_iter().flat_map(|d| d.iter());
    let read = items.map(|(key, values)| {
        let values: PyArrayLike1<'_, f64> = values.extract()?;
        let key = key.extract().map_err(Into::into)?;
        Ok((key, values.as_array().iter().copied().collect()))
    });
    read.collect()
}

/// Value an instrument over a range of spot prices and volatilities of one underlying,
/// on all available threads.
///
/// Returns an array with one row for each spot price and one column for each entry of
/// `volatility_shifts`, the amounts added to every volatility. Without shifts, it has
/// one value for each spot price.
///
/// `measure` is "npv", or for options and variance swaps "delta", "gamma", "vega" or
/// "theta". Delta, gamma and vega are those of the option's own underlying, or of the one
/// that moves if it has several.
///
/// Moving the spot price leaves the volatility at each strike as it is, or at each delta
/// for smiles by delta.
///
/// Give `simulation=MonteCarlo(...)` to value options by simulation, with the same random
/// numbers at every point. Greeks other than theta are then found as with `greeks=True`.
#[pyfunction]
#[pyo3(signature = (instrument, market, underlying, spots, volatility_shifts=None, *,
    measure="npv", simulation=None))]
#[allow(clippy::too_many_arguments)]
fn ladder<'py>(
    py: Python<'py>,
    instrument: AnyValued<'py>,
    market: &Market,
    underlying: &str,
    spots: PyArrayLike1<'py, f64>,
    volatility_shifts: Option<PyArrayLike1<'py, f64>>,
    measure: &str,
    simulation: Option<&simulation::MonteCarlo>,
) -> PyResult<Bound<'py, PyArrayDyn<f64>>> {
    let measure: Measure = measure.parse()?;
    let list = |x: &PyArrayLike1<'_, f64>| x.as_array().iter().copied().collect::<Vec<f64>>();
    let spots = list(&spots);
    let shifts = volatility_shifts.as_ref().map(list);
    let shape = match &shifts {
        Some(shifts) => vec![spots.len(), shifts.len()],
        None => vec![spots.len()],
    };
    let shifts = shifts.unwrap_or_else(|| vec![0.0]);
    let priced = match simulation {
        Some(engine) => {
            let engine = engine.0;
            Priced::Simulated(instrument.simulated(match measure {
                Measure::Npv => engine,
                Measure::Theta => {
                    return Err(raise(Error::Unsupported(
                        "simulation finds no theta".to_owned(),
                    )));
                }
                _ => engine.with_greeks(),
            })?)
        }
        None => instrument.instrument()?.priced(),
    };
    let values = py.detach(|| {
        oxi_ito::ladder(&market.0, underlying, &spots, &shifts, |m| {
            priced.measure(m, underlying, measure)
        })
    });
    values.map_err(raise)?.into_pyarray(py).reshape(shape)
}

/// Value an instrument over a range of moves of rates and of their volatilities, on all available
/// threads.
///
/// Returns an array with one row for each entry of `rate_shifts`, which move every quote of the
/// curves, and one column for each entry of `volatility_shifts`, the amounts added to every
/// volatility. Without shifts of volatility, it has one value for each move of rates.
///
/// `curves` names the curves that move together. All curves of the market do if it is omitted.
/// Volatilities are those of the instrument's index, or of `index` for a callable bond.
///
/// `measure` is "npv", or for swaptions, caps, floors and anything under a model "delta", "gamma"
/// or "vega", as in the value that `price` returns.
///
/// `model` works as in `scenarios`, which also says what happens to volatilities if rates move. A
/// Bermudan swaption needs it:
///
/// ```python
/// fit = lambda m: oi.fit_hull_white(bermudan.europeans, m, reversion=0.03, volatility="by_expiry")
/// oi.rate_ladder(bermudan, market, [-0.01, 0.0, 0.01], [0.0, 0.001], model=fit)
/// ```
#[pyfunction]
#[pyo3(signature = (instrument, market, rate_shifts, volatility_shifts=None, *, curves=None,
    index=None, measure="npv", model=None))]
#[allow(clippy::too_many_arguments)]
fn rate_ladder<'py>(
    py: Python<'py>,
    instrument: AnyValued<'py>,
    market: &Market,
    rate_shifts: PyArrayLike1<'py, f64>,
    volatility_shifts: Option<PyArrayLike1<'py, f64>>,
    curves: Option<Vec<String>>,
    index: Option<&str>,
    measure: &str,
    model: Option<ModelInput<'py>>,
) -> PyResult<Bound<'py, PyArrayDyn<f64>>> {
    let measure: Measure = measure.parse()?;
    if measure == Measure::Theta {
        return Err(raise(Error::Unsupported(
            "a ladder of rates shows no theta".to_owned(),
        )));
    }
    let list = |x: &PyArrayLike1<'_, f64>| x.as_array().iter().copied().collect::<Vec<f64>>();
    let rates = list(&rate_shifts);
    let shifts = volatility_shifts.as_ref().map(list);
    let shape = match &shifts {
        Some(shifts) => vec![rates.len(), shifts.len()],
        None => vec![rates.len()],
    };
    let shifts = shifts.unwrap_or_else(|| vec![0.0]);
    let moves = shifts.iter().any(|s| *s != 0.0);

    let option = instrument.modelled();
    let index = match (index, option.as_ref().and_then(AnyOption::index)) {
        (Some(name), _) => read_rate_index(name)?,
        (None, Some(index)) => index,
        (None, None) if moves => {
            return Err(invalid(
                "give the index whose volatilities move, such as index=\"SOFR\"".to_owned(),
            ));
        }
        // No volatility moves, so any index will do.
        (None, None) => oxi_ito::OvernightIndex::Estr.into(),
    };
    let price: ShowFn<'_> = match (model, &instrument) {
        (Some(model), _) => {
            let model = model.read()?;
            if model.is_fixed() && moves {
                return Err(invalid(FIXED_MODEL.to_owned()));
            }
            option.as_ref().ok_or_else(no_model)?.under(model)
        }
        (None, AnyValued::Instrument(AnyInstrument::CapFloor(x))) => {
            let x = &x.get().0;
            Box::new(move |m| shown!(x.price(m)?))
        }
        (None, AnyValued::Instrument(AnyInstrument::Swaption(x))) => {
            let x = &x.get().0;
            Box::new(move |m| shown!(x.price(m)?))
        }
        (None, _) => {
            let x = instrument.instrument()?.get();
            if measure != Measure::Npv {
                return Err(raise(Error::Unsupported(
                    "only swaptions, caps, floors and what a model values have ladders of rates \
                     with other measures than \"npv\""
                        .to_owned(),
                )));
            }
            Box::new(move |m| {
                Ok(Shown {
                    npv: x.npv(m)?,
                    delta: f64::NAN,
                    gamma: f64::NAN,
                    vega: f64::NAN,
                })
            })
        }
    };
    let curves = curves.unwrap_or_else(|| market.0.curve_names().map(str::to_owned).collect());
    let curves: Vec<&str> = curves.iter().map(String::as_str).collect();
    let values = py.detach(|| {
        oxi_ito::rate_ladder(&market.0, &curves, index, &rates, &shifts, |m| {
            let shown = price(m)?;
            Ok(match measure {
                Measure::Delta => shown.delta,
                Measure::Gamma => shown.gamma,
                Measure::Vega => shown.vega,
                Measure::Npv | Measure::Theta => shown.npv,
            })
        })
    });
    values.map_err(raise)?.into_pyarray(py).reshape(shape)
}

/// What a ladder shows.
#[derive(Clone, Copy, PartialEq)]
enum Measure {
    Npv,
    Delta,
    Gamma,
    Vega,
    Theta,
}

impl FromStr for Measure {
    type Err = PyErr;

    fn from_str(text: &str) -> PyResult<Self> {
        Ok(match text.to_ascii_lowercase().as_str() {
            "npv" => Self::Npv,
            "delta" => Self::Delta,
            "gamma" => Self::Gamma,
            "vega" => Self::Vega,
            "theta" => Self::Theta,
            _ => {
                return Err(invalid(format!(
                    "unknown measure {text:?}: use \"npv\", \"delta\", \"gamma\", \"vega\" or \"theta\""
                )));
            }
        })
    }
}

type PriceFn<'a, T> = Box<dyn Fn(&oxi_ito::Market) -> oxi_ito::Result<T> + Send + Sync + 'a>;

/// How an instrument is priced, with the risks it reports.
enum Priced<'a> {
    Single(PriceFn<'a, oxi_ito::OptionValue>),
    Several(PriceFn<'a, oxi_ito::BasketValue>),
    Simulated(SimulateFn<'a>),
    Other(&'a dyn oxi_ito::Instrument),
}

impl Priced<'_> {
    fn measure(&self, market: &oxi_ito::Market, name: &str, what: Measure) -> oxi_ito::Result<f64> {
        match self {
            Self::Single(price) => {
                let value = price(market)?;
                Ok(match what {
                    Measure::Npv => value.npv,
                    Measure::Delta => value.delta,
                    Measure::Gamma => value.gamma,
                    Measure::Vega => value.vega,
                    Measure::Theta => value.theta,
                })
            }
            Self::Several(price) => {
                let value = price(market)?;
                let risk = value.underlyings.iter().find(|u| u.name == name);
                let risk = |get: fn(&oxi_ito::UnderlyingRisk) -> f64| risk.map_or(0.0, get);
                Ok(match what {
                    Measure::Npv => value.npv,
                    Measure::Delta => risk(|r| r.delta),
                    Measure::Gamma => risk(|r| r.gamma),
                    Measure::Vega => risk(|r| r.vega),
                    Measure::Theta => value.theta,
                })
            }
            Self::Simulated(price) => {
                let value = price(market)?;
                let greeks = value.greeks.unwrap_or_default();
                let risk = match &greeks.underlyings[..] {
                    [only] => Some(only),
                    all => all.iter().find(|u| u.name == name),
                };
                let risk = |get: fn(&oxi_ito::UnderlyingRisk) -> f64| risk.map_or(0.0, get);
                Ok(match what {
                    Measure::Npv => value.npv,
                    Measure::Delta => risk(|r| r.delta),
                    Measure::Gamma => risk(|r| r.gamma),
                    Measure::Vega => risk(|r| r.vega),
                    Measure::Theta => f64::NAN,
                })
            }
            Self::Other(instrument) if what == Measure::Npv => instrument.npv(market),
            Self::Other(_) => Err(Error::Unsupported(
                "only options and variance swaps have ladders of other measures than \"npv\""
                    .to_owned(),
            )),
        }
    }
}

/// Reads scenarios of one curve or surface, checking the number of columns.
fn read_rows(width: usize, name: &str, quotes: &PyArrayLike2<'_, f64>) -> PyResult<Vec<f64>> {
    let view = quotes.as_array();
    if view.ncols() != width {
        return Err(invalid(format!(
            "quotes needs {width} columns, one per quote of {name:?}, got {}",
            view.ncols()
        )));
    }
    Ok(view.iter().copied().collect())
}
