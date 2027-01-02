// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Bermudan swaptions and callable bonds.

use oxi_ito::Side;
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDict};

use crate::instruments::Bond;
use crate::swaptions::{AnySwap, Swaption};
use crate::{raise, read_date, write_date, write_dates};

/// An option to enter a swap on one of several dates.
///
/// Whoever exercises it enters the rest of the swap: all periods that start on that date or later.
/// A `HullWhite` model values it. Fit one to `europeans`, the options that can be exercised on only
/// one of the dates.
///
/// ```python
/// bermudan = oi.BermudanSwaption.before_each_period(swap, days=2)
/// fit = oi.fit_hull_white(bermudan.europeans, market, reversion=0.03, volatility="by_expiry")
/// fit.model.price(bermudan, market).npv
/// ```
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct BermudanSwaption(pub(crate) oxi_ito::BermudanSwaption);

#[pymethods]
impl BermudanSwaption {
    /// Create an option on an `OvernightSwap` or a `TermSwap` that can be exercised on any of the
    /// dates.
    ///
    /// Each date needs a later period that starts on both legs. The swap's notional is that of the
    /// option. A negative one means that the option was sold, and does not exchange the legs.
    #[new]
    #[pyo3(signature = (swap, *, exercise_dates))]
    fn new(swap: AnySwap<'_>, exercise_dates: Vec<Bound<'_, PyDate>>) -> PyResult<Self> {
        let dates: Vec<_> = exercise_dates
            .iter()
            .map(read_date)
            .collect::<PyResult<_>>()?;
        let option = oxi_ito::BermudanSwaption::new(swap.read(), &dates);
        option.map(Self).map_err(raise)
    }

    /// Create an option that can be exercised some business days before each period starts, on the
    /// calendar of the index.
    ///
    /// If one leg pays more often than the other, these are the dates on which both start a
    /// period.
    #[staticmethod]
    #[pyo3(signature = (swap, *, days))]
    fn before_each_period(swap: AnySwap<'_>, days: i32) -> PyResult<Self> {
        let option = oxi_ito::BermudanSwaption::before_each_period(swap.read(), days);
        option.map(Self).map_err(raise)
    }

    /// Dates on which it can be exercised, in order.
    #[getter]
    fn exercise_dates<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDate>>> {
        write_dates(py, self.0.exercise_dates())
    }

    /// The options that can be exercised on only one of the dates, in order. Each is on the rest of
    /// the swap from then on, so all end on the same day.
    #[getter]
    fn europeans(&self) -> Vec<Swaption> {
        self.0.europeans().iter().cloned().map(Swaption).collect()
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

    fn __repr__(&self) -> String {
        let swap = self.0.swap();
        let dates = swap.fixed_schedule().dates();
        let side = match swap.side() {
            Side::PayFixed => "pay",
            Side::ReceiveFixed => "receive",
        };
        let exercise = self.0.exercise_dates();
        format!(
            "BermudanSwaption({} dates from {}, {side} {} on {} until {}, notional={})",
            exercise.len(),
            exercise[0],
            swap.fixed_rate(),
            swap.index(),
            dates[dates.len() - 1],
            swap.notional(),
        )
    }
}

/// A bond that the issuer can buy back early, the holder can sell back early, or both.
///
/// A `HullWhite` model values it, and finds the spread that a price implies with
/// `option_adjusted_spread`.
///
/// ```python
/// callable = oi.CallableBond(bond, calls={date(2029, 9, 15): 100.0}, notice_days=30)
/// model.price(callable, market).clean_price
/// ```
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct CallableBond(pub(crate) oxi_ito::CallableBond);

fn read_rights(rights: Option<&Bound<'_, PyDict>>) -> PyResult<Vec<(oxi_ito::Date, f64)>> {
    let Some(rights) = rights else {
        return Ok(Vec::new());
    };
    let one = |(date, price): (Bound<'_, PyAny>, Bound<'_, PyAny>)| {
        Ok((read_date(date.cast::<PyDate>()?)?, price.extract()?))
    };
    rights.iter().map(one).collect()
}

#[pymethods]
impl CallableBond {
    /// Add early ends to a `Bond`.
    ///
    /// `calls` has the dates on which the issuer can buy the bond back, with the clean price per
    /// 100 of face value, and `puts` those on which the holder can sell it back. Accrued interest
    /// is added to the price. A coupon whose ex-dividend day has come still goes to the holder.
    /// Whoever has the right must decide `notice_days` calendar days before.
    #[new]
    #[pyo3(signature = (bond, *, calls=None, puts=None, notice_days=0))]
    fn new(
        bond: &Bond,
        calls: Option<&Bound<'_, PyDict>>,
        puts: Option<&Bound<'_, PyDict>>,
        notice_days: i32,
    ) -> PyResult<Self> {
        let (calls, puts) = (read_rights(calls)?, read_rights(puts)?);
        let bond = oxi_ito::CallableBond::new(bond.0.clone())
            .with_calls(&calls)
            .and_then(|b| b.with_puts(&puts))
            .and_then(|b| b.with_notice(notice_days));
        bond.map(Self).map_err(raise)
    }

    /// The bond as it would be without these rights.
    #[getter]
    fn bond(&self) -> Bond {
        Bond(self.0.bond().clone())
    }

    fn __repr__(&self) -> String {
        format!(
            "CallableBond({}, {} calls, {} puts)",
            self.0.bond().maturity(),
            self.0.calls().len(),
            self.0.puts().len()
        )
    }
}

/// The value of a `CallableBond` under a `HullWhite` model, and how it moves.
///
/// Prices are per 100 of face value and for the settlement date. The other numbers are for the
/// face held.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct CallableBondValue(pub(crate) oxi_ito::CallableBondValue);

#[pymethods]
impl CallableBondValue {
    /// When a trade made on the market date settles. Prices are for that day.
    #[getter]
    fn settlement<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.settlement)
    }

    /// Value today of all payments to the bond's holder.
    #[getter]
    fn npv(&self) -> f64 {
        self.0.npv
    }

    /// Price without accrued interest, as quoted.
    #[getter]
    fn clean_price(&self) -> f64 {
        self.0.clean_price
    }

    /// Price including accrued interest, as paid.
    #[getter]
    fn dirty_price(&self) -> f64 {
        self.0.dirty_price
    }

    /// Interest accrued on the settlement date.
    #[getter]
    fn accrued(&self) -> f64 {
        self.0.accrued
    }

    /// Clean price of the same bond without calls and puts.
    #[getter]
    fn plain_clean_price(&self) -> f64 {
        self.0.plain_clean_price
    }

    /// Derivative of the NPV by a move of all zero rates by the same amount, compounded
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

    /// Relative fall in the value if all zero rates rise, per unit of rate. Often called effective
    /// duration.
    #[getter]
    fn duration(&self) -> f64 {
        self.0.duration()
    }

    /// Second derivative of the value by all zero rates, over the value. Often called effective
    /// convexity. Calls make it negative when they are about to be used.
    #[getter]
    fn convexity(&self) -> f64 {
        self.0.convexity()
    }

    fn __repr__(&self) -> String {
        let v = &self.0;
        format!(
            "CallableBondValue(npv={}, clean_price={})",
            v.npv, v.clean_price
        )
    }
}
