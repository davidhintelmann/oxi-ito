// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Bonds, deposits, forward rate agreements and futures.

use oxi_ito::{Compounding, CurveInput, Date, DayCount, Error, RateIndex, Tenor, TermIndex};
use pyo3::prelude::*;
use pyo3::types::{PyDate, PyDict};

use super::{
    Market, Schedule, invalid, label_slopes, raise, read, read_accrual, read_date, read_side,
    write_date,
};

/// A class holding results, with one property for each field.
macro_rules! value_class {
    ($(#[$doc:meta])* $name:ident {
        $($(#[$field_doc:meta])* $field:ident: $kind:ty,)*
    } shows $first:ident, $second:ident) => {
        $(#[$doc])*
        #[pyclass(frozen, module = "oxi_ito")]
        pub(crate) struct $name(oxi_ito::$name);

        #[pymethods]
        impl $name {
            $($(#[$field_doc])*
            #[getter]
            fn $field(&self) -> $kind {
                self.0.$field
            })*

            fn __repr__(&self) -> String {
                let show = |x: Option<f64>| x.map_or("None".to_owned(), |x| x.to_string());
                format!(
                    concat!(
                        stringify!($name), "(", stringify!($first), "={}, ",
                        stringify!($second), "={})"
                    ),
                    show(self.0.$first.into()),
                    show(self.0.$second.into()),
                )
            }
        }
    };
}

value_class! {
    /// The value of a deposit.
    DepositValue {
        /// Net present value.
        npv: f64,
        /// Rate that makes the deposit worth zero, or None once the money is lent.
        fair_rate: Option<f64>,
    } shows npv, fair_rate
}

value_class! {
    /// The value of a forward rate agreement.
    FraValue {
        /// Net present value.
        npv: f64,
        /// Agreed rate that makes the agreement worth zero, or None once settled.
        fair_rate: Option<f64>,
        /// Cash received at the start of the period, before discounting.
        settlement_amount: f64,
    } shows npv, fair_rate
}

value_class! {
    /// The value of an interest rate future.
    FutureValue {
        /// Gain since the trade, not discounted because exchanges pay it daily.
        npv: f64,
        /// Price of the future.
        price: f64,
        /// Forward rate behind the price, without the convexity adjustment.
        forward_rate: f64,
    } shows price, npv
}

value_class! {
    /// How a bond's price reacts to its yield.
    BondRisk {
        /// Relative fall in the dirty price per unit of yield.
        modified_duration: f64,
        /// Average time to payment in years, weighted by present value.
        macaulay_duration: f64,
        /// Second derivative of the dirty price by the yield, over the price.
        convexity: f64,
        /// Change in the value of the face held for a yield one basis point higher.
        basis_point_value: f64,
    } shows modified_duration, convexity
}

/// The value of a bond on a curve. Prices are per 100 of face value.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct BondValue(oxi_ito::BondValue);

#[pymethods]
impl BondValue {
    /// When a trade made on the market date settles. Prices are for that day.
    #[getter]
    fn settlement<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.settlement)
    }

    /// Value today of all payments to the bond's holder, for the face held.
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

    fn __repr__(&self) -> String {
        let v = &self.0;
        format!("BondValue(npv={}, clean_price={})", v.npv, v.clean_price)
    }
}

/// Makes an instrument from a trade date or a start date.
pub(crate) fn from_dates<T>(
    trade_date: Option<&Bound<'_, PyDate>>,
    start: Option<&Bound<'_, PyDate>>,
    trade: impl FnOnce(Date) -> oxi_ito::Result<T>,
    starting: impl FnOnce(Date) -> oxi_ito::Result<T>,
) -> PyResult<T> {
    match (trade_date, start) {
        (Some(date), None) => trade(read_date(date)?),
        (None, Some(date)) => starting(read_date(date)?),
        _ => return Err(invalid("give either trade_date or start".to_owned())),
    }
    .map_err(raise)
}

/// A loan with one interest payment, made with the repayment.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct Deposit(pub(crate) oxi_ito::Deposit);

#[pymethods]
impl Deposit {
    /// Create a deposit from its length.
    ///
    /// Give either `trade_date`, for a start on the usual spot date, or an explicit
    /// `start`. Dates and day count are those of the market of `index`. The holder
    /// lends the notional, or borrows it if `receive_fixed` is false. The index's
    /// own curve discounts the loan unless `discount_curve` names another.
    #[staticmethod]
    #[pyo3(signature = (tenor, *, index, trade_date=None, start=None, fixed_rate=0.0,
        notional=1.0, receive_fixed=true, discount_curve=None))]
    #[allow(clippy::too_many_arguments)]
    fn from_tenor(
        tenor: &str,
        index: &str,
        trade_date: Option<&Bound<'_, PyDate>>,
        start: Option<&Bound<'_, PyDate>>,
        fixed_rate: f64,
        notional: f64,
        receive_fixed: bool,
        discount_curve: Option<String>,
    ) -> PyResult<Self> {
        let index: RateIndex = index.parse().map_err(raise)?;
        let tenor: Tenor = read(tenor)?;
        let deposit = from_dates(
            trade_date,
            start,
            |date| oxi_ito::Deposit::new(index, date, tenor),
            |date| oxi_ito::Deposit::starting(index, date, tenor),
        )?;
        let deposit = deposit
            .with_side(read_side(receive_fixed))
            .with_notional(notional)
            .and_then(|d| d.with_fixed_rate(fixed_rate))
            .map_err(raise)?;
        Ok(Self(match discount_curve {
            Some(name) => deposit.with_discount_curve(name),
            None => deposit,
        }))
    }

    /// Day on which the money is lent.
    #[getter]
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.start())
    }

    /// Day on which it is repaid.
    #[getter]
    fn end<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.end())
    }

    /// Value the deposit in a market.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<DepositValue> {
        let value = py.detach(|| self.0.price(&market.0)).map_err(raise)?;
        Ok(DepositValue(value))
    }

    /// Exact derivative of the NPV with respect to each quote of a curve.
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
        let d = &self.0;
        format!(
            "Deposit({} {} to {}, fixed_rate={}, notional={})",
            d.index(),
            d.start(),
            d.end(),
            d.fixed_rate(),
            d.notional()
        )
    }
}

/// A forward rate agreement: one exchange of a fixed rate for a term rate.
///
/// It settles in cash at the start of the interest period, for the rate difference
/// discounted at the term rate itself.
///
/// Give either `trade_date` and `months`, for a period starting so many months
/// after the spot date, or an explicit `start`. The holder pays the fixed rate
/// unless `receive_fixed` is true. The index's own curve discounts the settlement
/// unless `discount_curve` names another.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct Fra(pub(crate) oxi_ito::Fra);

#[pymethods]
impl Fra {
    /// Create an agreement.
    #[new]
    #[pyo3(signature = (index, *, trade_date=None, months=None, start=None, fixed_rate=0.0,
        notional=1.0, receive_fixed=false, discount_curve=None))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        index: &str,
        trade_date: Option<&Bound<'_, PyDate>>,
        months: Option<u32>,
        start: Option<&Bound<'_, PyDate>>,
        fixed_rate: f64,
        notional: f64,
        receive_fixed: bool,
        discount_curve: Option<String>,
    ) -> PyResult<Self> {
        let index: TermIndex = index.parse().map_err(raise)?;
        if months.is_some() != trade_date.is_some() {
            return Err(invalid("trade_date and months go together".to_owned()));
        }
        let fra = from_dates(
            trade_date,
            start,
            |date| oxi_ito::Fra::new(index, date, months.unwrap_or(0)),
            |date| oxi_ito::Fra::starting(index, date),
        )?;
        let fra = fra
            .with_side(read_side(receive_fixed))
            .with_notional(notional)
            .and_then(|f| f.with_fixed_rate(fixed_rate))
            .map_err(raise)?;
        Ok(Self(match discount_curve {
            Some(name) => fra.with_discount_curve(name),
            None => fra,
        }))
    }

    /// Start of the interest period, when the agreement settles.
    #[getter]
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.start())
    }

    /// End of the interest period.
    #[getter]
    fn end<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.end())
    }

    /// Value the agreement in a market.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<FraValue> {
        let value = py.detach(|| self.0.price(&market.0)).map_err(raise)?;
        Ok(FraValue(value))
    }

    /// Exact derivative of the NPV with respect to each quote of a curve.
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
        let f = &self.0;
        format!(
            "Fra({} {} to {}, fixed_rate={}, notional={})",
            f.index(),
            f.start(),
            f.end(),
            f.fixed_rate(),
            f.notional()
        )
    }
}

/// A three-month interest rate future, quoted as 100 less a rate in percent.
///
/// `contract` is the month in which its three months start, such as "2026-06".
/// The index is an overnight rate, compounded daily between two third Wednesdays,
/// or "EURIBOR-3M".
///
/// `notional` is contracts times contract size, and negative for futures sold.
/// Gains count from `traded_price`. `convexity` is how far the future's rate lies
/// above the forward rate; 0.0001 is one basis point.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct RateFuture(pub(crate) oxi_ito::RateFuture);

#[pymethods]
impl RateFuture {
    /// Create a future.
    #[new]
    #[pyo3(signature = (index, contract, *, notional=1.0, traded_price=100.0, convexity=0.0))]
    fn new(
        index: &str,
        contract: &str,
        notional: f64,
        traded_price: f64,
        convexity: f64,
    ) -> PyResult<Self> {
        let index: RateIndex = index.parse().map_err(raise)?;
        let Ok(CurveInput::Future { year, month }) = format!("FUT-{contract}").parse() else {
            return Err(invalid(format!(
                "write the contract month as in \"2026-06\", not {contract:?}"
            )));
        };
        oxi_ito::RateFuture::new(index, year, month)
            .and_then(|f| f.with_notional(notional))
            .and_then(|f| f.with_traded_price(traded_price))
            .and_then(|f| f.with_convexity(convexity))
            .map(Self)
            .map_err(raise)
    }

    /// Start of the three months.
    #[getter]
    fn start<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.start())
    }

    /// End of the three months.
    #[getter]
    fn end<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.end())
    }

    /// Value the future in a market.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<FutureValue> {
        let value = py.detach(|| self.0.price(&market.0)).map_err(raise)?;
        Ok(FutureValue(value))
    }

    /// Exact derivative of the gain with respect to each quote of a curve.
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
        let f = &self.0;
        let (year, month) = f.contract_month();
        format!(
            "RateFuture({} {year}-{month:02}, traded_price={}, notional={})",
            f.index(),
            f.traded_price(),
            f.notional()
        )
    }
}

/// Applies the settings that all bonds share.
macro_rules! with_terms {
    ($bond:expr, $face:ident, $redemption:ident, $calendar:ident, $convention:ident,
     $settlement_days:ident, $issue_date:ident, $discount_curve:ident) => {{
        let mut bond = $bond
            .with_face($face)
            .and_then(|b| b.with_redemption($redemption))
            .and_then(|b| b.with_settlement_days($settlement_days))
            .map_err(raise)?
            .with_calendar(read($calendar)?, read($convention)?);
        if let Some(date) = $issue_date {
            bond = bond.with_issue_date(read_date(date)?);
        }
        if let Some(name) = $discount_curve {
            bond = bond.with_discount_curve(name);
        }
        bond
    }};
}

fn read_compounding(name: &str, frequency: Option<u32>) -> PyResult<Compounding> {
    let periods = || {
        let missing = "coupon periods are not a regular part of a year; give the frequency";
        frequency.ok_or_else(|| invalid(missing.to_owned()))
    };
    Ok(match name {
        "compounded" => Compounding::Periodic(periods()?),
        "simple" => Compounding::Simple,
        "continuous" => Compounding::Continuous,
        "simple_then_compounded" => Compounding::SimpleThenPeriodic(periods()?),
        "compounded_then_simple" => Compounding::PeriodicThenSimple(periods()?),
        _ => {
            return Err(invalid(format!(
                "compounding must be \"compounded\", \"simple\", \"continuous\", \
                 \"simple_then_compounded\" or \"compounded_then_simple\", got {name:?}"
            )));
        }
    })
}

/// Sets how the yields of a bond compound.
fn with_yield(
    bond: oxi_ito::Bond,
    compounding: &str,
    frequency: Option<u32>,
) -> PyResult<oxi_ito::Bond> {
    let periods = frequency.or(bond.frequency());
    // Only yields need a frequency, so a bond without one can still be priced.
    if compounding == "compounded" && periods.is_none() {
        return Ok(bond);
    }
    let compounding = read_compounding(compounding, periods)?;
    bond.with_compounding(compounding).map_err(raise)
}

/// One coupon rate, or one for each period.
#[derive(FromPyObject)]
enum Coupons {
    Same(f64),
    Each(Vec<f64>),
}

/// A bond with fixed coupons, or none. Prices are per 100 of face value.
///
/// Methods ending in `_at` convert between clean price and yield for a settlement
/// date, and need no market. `price` discounts on a curve.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct Bond(pub(crate) oxi_ito::Bond);

#[pymethods]
impl Bond {
    /// Create a bond that pays a fixed rate over the periods of a schedule.
    ///
    /// `coupon` is one rate, or a list with a rate for each period, whose last one
    /// repeats. Under the default day count every full period pays the same.
    ///
    /// Trades settle `settlement_days` business days of `calendar` after the trade,
    /// though not before `issue_date`. Payments due on a holiday move by
    /// `convention`, without changing the interest. Trades that settle within
    /// `ex_coupon_days` business days before a payment do not include the coupon.
    /// Use 6 for UK gilts. They count in `ex_coupon_calendar`, or in `calendar` if
    /// omitted; "NONE" counts calendar days. `redemption` is repaid per 100 of
    /// `face`.
    ///
    /// `compounding` of yields is "compounded", "simple", "continuous",
    /// "simple_then_compounded" (simple up to the next coupon) or
    /// "compounded_then_simple" (simple in the last period), with `frequency`
    /// periods a year, by default one per coupon. Yields use `yield_day_count`, by
    /// default the bond's own, and count time to the scheduled dates even if they
    /// are holidays, unless `yield_to_payment_dates` is true.
    #[staticmethod]
    #[pyo3(signature = (coupon, schedule, *, day_count="ACT/ACT ISMA", face=100.0,
        redemption=100.0, calendar="NONE", convention="following", settlement_days=1,
        issue_date=None, ex_coupon_days=0, ex_coupon_calendar=None, discount_curve=None,
        compounding="compounded", frequency=None, yield_day_count=None,
        yield_to_payment_dates=false))]
    #[allow(clippy::too_many_arguments)]
    fn fixed_rate(
        coupon: Coupons,
        schedule: &Schedule,
        day_count: &str,
        face: f64,
        redemption: f64,
        calendar: &str,
        convention: &str,
        settlement_days: i32,
        issue_date: Option<&Bound<'_, PyDate>>,
        ex_coupon_days: i32,
        ex_coupon_calendar: Option<&str>,
        discount_curve: Option<String>,
        compounding: &str,
        frequency: Option<u32>,
        yield_day_count: Option<&str>,
        yield_to_payment_dates: bool,
    ) -> PyResult<Self> {
        let rates = match coupon {
            Coupons::Same(rate) => vec![rate],
            Coupons::Each(rates) => rates,
        };
        let bond = oxi_ito::Bond::step_up(rates, schedule.0.clone()).map_err(raise)?;
        let mut bond = with_terms!(
            bond.with_day_count(read(day_count)?),
            face,
            redemption,
            calendar,
            convention,
            settlement_days,
            issue_date,
            discount_curve
        )
        .with_ex_coupon(
            ex_coupon_days,
            read(ex_coupon_calendar.unwrap_or(calendar))?,
        )
        .map_err(raise)?;
        if let Some(name) = yield_day_count {
            bond = bond.with_yield_day_count(read(name)?);
        }
        if yield_to_payment_dates {
            bond = bond.with_yield_to_payment_dates();
        }
        with_yield(bond, compounding, frequency).map(Self)
    }

    /// Create a bond that pays only at maturity.
    ///
    /// Arguments mean the same as in `fixed_rate`. Yields compound once a year by
    /// default; use `frequency=2` for US and UK strips.
    #[staticmethod]
    #[pyo3(signature = (maturity, *, face=100.0, redemption=100.0, calendar="NONE",
        convention="following", settlement_days=1, issue_date=None, discount_curve=None,
        compounding="compounded", frequency=None, yield_day_count="ACT/ACT ISMA",
        yield_to_payment_dates=false))]
    #[allow(clippy::too_many_arguments)]
    fn zero_coupon(
        maturity: &Bound<'_, PyDate>,
        face: f64,
        redemption: f64,
        calendar: &str,
        convention: &str,
        settlement_days: i32,
        issue_date: Option<&Bound<'_, PyDate>>,
        discount_curve: Option<String>,
        compounding: &str,
        frequency: Option<u32>,
        yield_day_count: &str,
        yield_to_payment_dates: bool,
    ) -> PyResult<Self> {
        let bond = oxi_ito::Bond::zero_coupon(read_date(maturity)?);
        let mut bond = with_terms!(
            bond.with_yield_day_count(read(yield_day_count)?),
            face,
            redemption,
            calendar,
            convention,
            settlement_days,
            issue_date,
            discount_curve
        );
        if yield_to_payment_dates {
            bond = bond.with_yield_to_payment_dates();
        }
        with_yield(bond, compounding, frequency).map(Self)
    }

    /// Scheduled date of the last payment.
    #[getter]
    fn maturity<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDate>> {
        write_date(py, self.0.maturity())
    }

    /// The face value held.
    #[getter]
    fn face(&self) -> f64 {
        self.0.face()
    }

    /// Date on which a trade settles.
    fn settlement_date<'py>(
        &self,
        trade_date: &Bound<'py, PyDate>,
    ) -> PyResult<Bound<'py, PyDate>> {
        let date = self.0.settlement_date(read_date(trade_date)?);
        write_date(trade_date.py(), date.map_err(raise)?)
    }

    /// Interest accrued on a settlement date. The buyer pays it on top of the clean
    /// price. It is negative if the seller keeps the next coupon, and zero after
    /// maturity.
    fn accrued(&self, settlement: &Bound<'_, PyDate>) -> PyResult<f64> {
        self.0.accrued(read_date(settlement)?).map_err(raise)
    }

    /// Clean price at a yield.
    fn clean_price_at(&self, bond_yield: f64, settlement: &Bound<'_, PyDate>) -> PyResult<f64> {
        let price = self.0.clean_price_at(bond_yield, read_date(settlement)?);
        price.map_err(raise)
    }

    /// Yield at a clean price.
    fn yield_at(&self, clean_price: f64, settlement: &Bound<'_, PyDate>) -> PyResult<f64> {
        let found = self.0.yield_at(clean_price, read_date(settlement)?);
        found.map_err(raise)
    }

    /// Durations and convexity at a yield.
    fn risk_at(&self, bond_yield: f64, settlement: &Bound<'_, PyDate>) -> PyResult<BondRisk> {
        let risk = self.0.risk_at(bond_yield, read_date(settlement)?);
        risk.map(BondRisk).map_err(raise)
    }

    /// Value the bond on its discount curve.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<BondValue> {
        let value = py.detach(|| self.0.price(&market.0)).map_err(raise)?;
        Ok(BondValue(value))
    }

    /// Constant to add to the discount curve's zero rates to reach a clean price.
    ///
    /// The rates are compounded `frequency` times a year, or continuously if
    /// omitted.
    #[pyo3(signature = (market, clean_price, *, frequency=None))]
    fn z_spread(
        &self,
        py: Python<'_>,
        market: &Market,
        clean_price: f64,
        frequency: Option<u32>,
    ) -> PyResult<f64> {
        let spread = py.detach(|| self.0.z_spread(&market.0, clean_price, frequency));
        spread.map_err(raise)
    }

    /// Return the same bond, priced with a constant added to the discount curve's
    /// zero rates.
    #[pyo3(signature = (spread, *, frequency=None))]
    fn with_z_spread(&self, spread: f64, frequency: Option<u32>) -> PyResult<Self> {
        let bond = self.0.clone().with_z_spread(spread, frequency);
        bond.map(Self).map_err(raise)
    }

    /// Exact derivative of the NPV with respect to each quote of a curve.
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
        let b = &self.0;
        let rates: Vec<String> = b.rates().iter().map(f64::to_string).collect();
        let coupon = match (b.schedule(), &rates[..]) {
            (None, _) => "zero coupon".to_owned(),
            (_, [rate]) => format!("coupon={rate}"),
            _ => format!("coupon=[{}]", rates.join(", ")),
        };
        format!("Bond({} {coupon}, face={})", b.maturity(), b.face())
    }
}

/// A bond whose coupons follow a published rate, plus a spread.
///
/// Term rates are fixed before each period. Overnight rates are averaged over it;
/// `averaging`, `lookback`, `lockout` and `observation_shift` mean the same as in
/// `OvernightSwap.from_tenor`. Coupons have no floor, so they can be negative.
///
/// The index's own curve discounts the bond unless `discount_curve` names another,
/// and its day count applies unless `day_count` gives another. Other arguments mean
/// the same as in `Bond.fixed_rate`.
#[pyclass(frozen, module = "oxi_ito")]
pub(crate) struct FloatingRateBond(pub(crate) oxi_ito::FloatingRateBond);

#[pymethods]
impl FloatingRateBond {
    /// Create a bond.
    #[new]
    #[pyo3(signature = (index, schedule, *, spread=0.0, day_count=None, face=100.0,
        redemption=100.0, calendar="NONE", convention="following", settlement_days=1,
        issue_date=None, ex_coupon_days=0, ex_coupon_calendar=None, discount_curve=None,
        averaging="compounded", lookback=0, lockout=0, observation_shift=false))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        index: &str,
        schedule: &Schedule,
        spread: f64,
        day_count: Option<&str>,
        face: f64,
        redemption: f64,
        calendar: &str,
        convention: &str,
        settlement_days: i32,
        issue_date: Option<&Bound<'_, PyDate>>,
        ex_coupon_days: i32,
        ex_coupon_calendar: Option<&str>,
        discount_curve: Option<String>,
        averaging: &str,
        lookback: i32,
        lockout: i32,
        observation_shift: bool,
    ) -> PyResult<Self> {
        let index: RateIndex = index.parse().map_err(raise)?;
        let bond = oxi_ito::FloatingRateBond::new(index, schedule.0.clone())
            .and_then(|b| b.with_spread(spread))
            .map_err(raise)?;
        let mut bond = with_terms!(
            bond,
            face,
            redemption,
            calendar,
            convention,
            settlement_days,
            issue_date,
            discount_curve
        )
        .with_ex_coupon(
            ex_coupon_days,
            read(ex_coupon_calendar.unwrap_or(calendar))?,
        )
        .map_err(raise)?;
        if let Some(name) = day_count {
            bond = bond.with_day_count(read::<DayCount>(name)?);
        }
        let rules = read_accrual(averaging, lookback, lockout, observation_shift)?;
        if rules != oxi_ito::OvernightAccrual::default() {
            bond = bond.with_accrual(rules).map_err(raise)?;
        }
        Ok(Self(bond))
    }

    /// The face value held.
    #[getter]
    fn face(&self) -> f64 {
        self.0.face()
    }

    /// Date on which a trade settles.
    fn settlement_date<'py>(
        &self,
        trade_date: &Bound<'py, PyDate>,
    ) -> PyResult<Bound<'py, PyDate>> {
        let date = self.0.settlement_date(read_date(trade_date)?);
        write_date(trade_date.py(), date.map_err(raise)?)
    }

    /// Value the bond on its discount curve.
    fn price(&self, py: Python<'_>, market: &Market) -> PyResult<BondValue> {
        let value = py.detach(|| self.0.price(&market.0)).map_err(raise)?;
        Ok(BondValue(value))
    }

    /// Constant to add to the discount curve's zero rates to reach a clean price.
    ///
    /// The rates are compounded `frequency` times a year, or continuously if
    /// omitted. The rates that set the coupons do not move.
    #[pyo3(signature = (market, clean_price, *, frequency=None))]
    fn z_spread(
        &self,
        py: Python<'_>,
        market: &Market,
        clean_price: f64,
        frequency: Option<u32>,
    ) -> PyResult<f64> {
        let spread = py.detach(|| self.0.z_spread(&market.0, clean_price, frequency));
        spread.map_err(raise)
    }

    /// Return the same bond, priced with a constant added to the discount curve's
    /// zero rates.
    #[pyo3(signature = (spread, *, frequency=None))]
    fn with_z_spread(&self, spread: f64, frequency: Option<u32>) -> PyResult<Self> {
        let bond = self.0.clone().with_z_spread(spread, frequency);
        bond.map(Self).map_err(raise)
    }

    /// Exact derivative of the NPV with respect to each quote of a curve.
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
        let b = &self.0;
        let end = b.schedule().dates().last();
        format!(
            "FloatingRateBond({} {}, spread={}, face={})",
            b.index(),
            end.map(Date::to_string).unwrap_or_default(),
            b.spread(),
            b.face()
        )
    }
}

/// Builds a schedule from given dates.
pub(crate) fn given_dates(
    dates: &[Bound<'_, PyDate>],
    step: Option<&str>,
    regular: Option<Vec<bool>>,
) -> PyResult<oxi_ito::Schedule> {
    let failed = |e: oxi_ito::DateError| raise(Error::from(e));
    let dates = dates.iter().map(read_date).collect::<PyResult<Vec<_>>>()?;
    let schedule = oxi_ito::Schedule::from_dates(dates).map_err(failed)?;
    match (step, regular) {
        (None, None) => Ok(schedule),
        (None, Some(_)) => Err(invalid("regular needs a step".to_owned())),
        (Some(step), regular) => {
            let regular = regular.unwrap_or_else(|| schedule.regular().to_vec());
            schedule.with_step(read(step)?, regular).map_err(failed)
        }
    }
}
