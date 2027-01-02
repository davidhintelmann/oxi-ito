// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/instruments/forwardrateagreement.cpp,
// ql/instruments/overnightindexfuture.cpp
// Copyright (C) 2006 Allen Kuo
// Copyright (C) 2018 Roy Zywina
// Copyright (C) 2019 Eisuke Tani
// Deposits are original to oxi-ito.

//! Instruments with a single interest period.

use oxi_ito_math::Real;
use oxi_ito_time::{Date, Tenor, TimeUnit};

use crate::bootstrap::{future_end, third_wednesday};
use crate::curve::View;
use crate::engine::{DiscountingEngine, PricingEngine, clock, gradient};
use crate::error::finite;
use crate::plan::{FloatingRate, Interest};
use crate::spec::check_input;
use crate::{CurveInput, Error, Market, OvernightAccrual, RateIndex, Result, Side, TermIndex};

/// A loan with one interest payment, made with the repayment.
///
/// The dates and day count are those of an index's market, and the index's
/// curve discounts the loan unless another is named.
///
/// ```
/// use oxi_ito::{Date, Deposit, Market, OvernightIndex::Estr};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today).with_ois_curve(Estr, &[("1Y", 0.0201)])?;
/// let deposit = Deposit::new(Estr, today, "3M".parse()?)?.with_fixed_rate(0.021)?;
/// let value = deposit.price(&market)?;
/// assert!(value.npv > 0.0); // lent above the market rate
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Deposit {
    index: RateIndex,
    start: Date,
    end: Date,
    years: f64,
    side: Side,
    notional: f64,
    fixed_rate: f64,
    discount_curve: Option<String>,
}

impl Deposit {
    /// A deposit starting on the usual spot date for `trade_date`.
    ///
    /// Defaults: lend a notional of 1 at 0%.
    pub fn new(index: impl Into<RateIndex>, trade_date: Date, tenor: Tenor) -> Result<Self> {
        let index = index.into();
        let calendar = index.calendar();
        let spot = calendar.add_business_days(trade_date, index.spot_days())?;
        Self::starting(index, spot, tenor)
    }

    /// A deposit with an explicit start date.
    pub fn starting(index: impl Into<RateIndex>, start: Date, tenor: Tenor) -> Result<Self> {
        let index = index.into();
        if tenor.count() <= 0 {
            return Err(Error::invalid(format!("a deposit cannot last {tenor}")));
        }
        let end = index.loan_date(start, tenor)?;
        Ok(Self {
            index,
            start,
            end,
            years: index.day_count().year_fraction(start, end),
            side: Side::ReceiveFixed,
            notional: 1.0,
            fixed_rate: 0.0,
            discount_curve: None,
        })
    }

    /// Sets the side: [`Side::ReceiveFixed`] lends and [`Side::PayFixed`]
    /// borrows.
    pub fn with_side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    /// Sets the amount lent.
    pub fn with_notional(mut self, notional: f64) -> Result<Self> {
        self.notional = finite("notional", notional)?;
        Ok(self)
    }

    /// Sets the interest rate, as a decimal: 0.03 is 3%.
    pub fn with_fixed_rate(mut self, rate: f64) -> Result<Self> {
        self.fixed_rate = finite("fixed_rate", rate)?;
        Ok(self)
    }

    /// Discounts on a named curve instead of the index's own.
    pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
        self.discount_curve = Some(name.into());
        self
    }

    /// The index whose market conventions apply.
    pub fn index(&self) -> RateIndex {
        self.index
    }

    /// Day on which the money is lent.
    pub fn start(&self) -> Date {
        self.start
    }

    /// Day on which it is repaid.
    pub fn end(&self) -> Date {
        self.end
    }

    /// Whether the holder lends or borrows.
    pub fn side(&self) -> Side {
        self.side
    }

    /// The amount lent.
    pub fn notional(&self) -> f64 {
        self.notional
    }

    /// The interest rate.
    pub fn fixed_rate(&self) -> f64 {
        self.fixed_rate
    }

    /// Name of the curve used for discounting.
    pub fn discount_curve(&self) -> &str {
        self.discount_curve.as_deref().unwrap_or(self.index.name())
    }

    /// Values the deposit with the [`DiscountingEngine`].
    pub fn price(&self, market: &Market) -> Result<DepositValue> {
        DiscountingEngine.price(self, market)
    }

    /// Exact derivatives of the NPV with respect to each quote of a curve, per
    /// unit of quote and in quote order.
    pub fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
        let name = self.discount_curve();
        let clock = clock(market.curve(name)?);
        gradient(market, curve, [name, name], |[_, discount]| {
            self.npv(discount, clock.reference, |d| clock.time(d))
        })
    }

    fn npv<T: Real>(
        &self,
        discount: &View<T>,
        reference: Date,
        time: impl Fn(Date) -> f64,
    ) -> Result<T> {
        let mut npv = T::from(0.0);
        if self.end > reference {
            npv += discount.discount(time(self.end))? * (1.0 + self.fixed_rate * self.years);
        }
        // Money lent today still counts: a loan just agreed at the market rate is
        // worth nothing.
        if self.start >= reference {
            npv += -discount.discount(time(self.start))?;
        }
        let sign = match self.side {
            Side::ReceiveFixed => 1.0,
            Side::PayFixed => -1.0,
        };
        Ok(npv * (sign * self.notional))
    }
}

/// The value of a [`Deposit`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct DepositValue {
    /// Net present value.
    pub npv: f64,
    /// Rate at which the deposit is worth zero. `None` once the money is lent.
    pub fair_rate: Option<f64>,
}

/// Discounts what is still to be paid. The amount lent counts up to and
/// including its payment date.
impl PricingEngine<Deposit> for DiscountingEngine {
    type Output = DepositValue;

    fn price(&self, deposit: &Deposit, market: &Market) -> Result<DepositValue> {
        let curve = market.curve(deposit.discount_curve())?;
        let view = View::<f64>::Constant(curve);
        let reference = curve.reference();
        let fair_rate = if deposit.start >= reference {
            let growth = curve.discount(deposit.start)? / curve.discount(deposit.end)?;
            Some((growth - 1.0) / deposit.years)
        } else {
            None
        };
        Ok(DepositValue {
            npv: deposit.npv(&view, reference, |d| curve.time(d))?,
            fair_rate,
        })
    }
}

/// A forward rate agreement: one exchange of a fixed rate for a term rate.
///
/// It settles in cash at the start of the interest period, for the rate
/// difference discounted at the term rate itself.
///
/// ```
/// use oxi_ito::{Date, Fra, Market, TermIndex::Euribor6M};
///
/// let today = Date::new(2026, 3, 16)?;
/// let quotes = [("DEP-6M", 0.0213), ("FRA-1X7", 0.0214)];
/// let market = Market::new(today).with_term_curve(Euribor6M, "EURIBOR-6M", &quotes)?;
///
/// let fra = Fra::new(Euribor6M, today, 1)?.with_fixed_rate(0.02)?.with_notional(1e6)?;
/// let value = fra.price(&market)?;
/// assert!((value.fair_rate.unwrap() - 0.0214).abs() < 1e-12);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Fra {
    index: TermIndex,
    start: Date,
    end: Date,
    side: Side,
    notional: f64,
    fixed_rate: f64,
    discount_curve: Option<String>,
}

impl Fra {
    /// An agreement whose period starts `months` after the spot date: 1 for a
    /// "1x4" on a three-month rate.
    ///
    /// Defaults: pay fixed at 0% on a notional of 1.
    pub fn new(index: TermIndex, trade_date: Date, months: u32) -> Result<Self> {
        let rate = RateIndex::from(index);
        let calendar = rate.calendar();
        let spot = calendar.add_business_days(trade_date, rate.spot_days())?;
        if months > 600 {
            return Err(Error::invalid(format!("{months} months is too far ahead")));
        }
        if months == 0 {
            return Self::starting(index, spot);
        }
        let wait = Tenor::new(months as i32, TimeUnit::Months);
        Self::starting(index, rate.loan_date(spot, wait)?)
    }

    /// An agreement whose period starts on a given business day.
    pub fn starting(index: TermIndex, start: Date) -> Result<Self> {
        let rate = RateIndex::from(index);
        rate.check_open(start)?;
        Ok(Self {
            index,
            start,
            end: rate.maturity_date(start)?,
            side: Side::PayFixed,
            notional: 1.0,
            fixed_rate: 0.0,
            discount_curve: None,
        })
    }

    /// Sets the side: [`Side::PayFixed`] gains when rates rise.
    pub fn with_side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    /// Sets the notional.
    pub fn with_notional(mut self, notional: f64) -> Result<Self> {
        self.notional = finite("notional", notional)?;
        Ok(self)
    }

    /// Sets the agreed rate, as a decimal: 0.03 is 3%.
    pub fn with_fixed_rate(mut self, rate: f64) -> Result<Self> {
        self.fixed_rate = finite("fixed_rate", rate)?;
        Ok(self)
    }

    /// Discounts on a named curve instead of the index's own.
    pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
        self.discount_curve = Some(name.into());
        self
    }

    /// The floating index.
    pub fn index(&self) -> TermIndex {
        self.index
    }

    /// Start of the interest period, when the agreement settles.
    pub fn start(&self) -> Date {
        self.start
    }

    /// End of the interest period.
    pub fn end(&self) -> Date {
        self.end
    }

    /// Which rate is paid.
    pub fn side(&self) -> Side {
        self.side
    }

    /// The notional.
    pub fn notional(&self) -> f64 {
        self.notional
    }

    /// The agreed rate.
    pub fn fixed_rate(&self) -> f64 {
        self.fixed_rate
    }

    /// Name of the curve used for discounting.
    pub fn discount_curve(&self) -> &str {
        self.discount_curve.as_deref().unwrap_or(self.index.name())
    }

    /// Values the agreement with the [`DiscountingEngine`].
    pub fn price(&self, market: &Market) -> Result<FraValue> {
        DiscountingEngine.price(self, market)
    }

    /// Exact derivatives of the NPV with respect to each quote of a curve, per
    /// unit of quote and in quote order. The curve can be the index's, the
    /// discount curve, or one that either was built on.
    pub fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
        let plan = self.plan(market)?;
        let names = [self.index.name(), self.discount_curve()];
        gradient(market, curve, names, |[forecast, discount]| match &plan {
            Some((rate, pay)) => {
                let amount = self.amount(rate.value(forecast)?);
                Ok(amount * discount.discount(*pay)?)
            }
            None => Ok(0.0.into()),
        })
    }

    /// The floating rate and the time of payment, unless already settled.
    fn plan(&self, market: &Market) -> Result<Option<(FloatingRate, f64)>> {
        let forecast = clock(market.curve(self.index.name())?);
        let discount = clock(market.curve(self.discount_curve())?);
        if self.start <= discount.reference {
            return Ok(None);
        }
        let index = RateIndex::from(self.index);
        let fixings = market.fixings(index);
        let rate = FloatingRate::new(index, self.start, market.as_of(), fixings, forecast)?;
        Ok(Some((rate, discount.time(self.start))))
    }

    /// Cash received at the start of the period.
    fn amount<T: Real>(&self, rate: T) -> T {
        let day_count = RateIndex::from(self.index).day_count();
        let years = day_count.year_fraction(self.start, self.end);
        let sign = match self.side {
            Side::PayFixed => 1.0,
            Side::ReceiveFixed => -1.0,
        };
        let difference = (rate - self.fixed_rate) * (sign * self.notional * years);
        difference / (rate * years + 1.0)
    }
}

/// The value of a [`Fra`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct FraValue {
    /// Net present value.
    pub npv: f64,
    /// Agreed rate at which the agreement is worth zero, which is the term rate
    /// itself. `None` once settled.
    pub fair_rate: Option<f64>,
    /// Cash received at the start of the period, before discounting.
    pub settlement_amount: f64,
}

/// QuantLib counterpart: `ForwardRateAgreement`.
impl PricingEngine<Fra> for DiscountingEngine {
    type Output = FraValue;

    fn price(&self, fra: &Fra, market: &Market) -> Result<FraValue> {
        let Some((rate, pay)) = fra.plan(market)? else {
            return Ok(FraValue {
                npv: 0.0,
                fair_rate: None,
                settlement_amount: 0.0,
            });
        };
        let forecast = View::Constant(market.curve(fra.index.name())?);
        let rate: f64 = rate.value(&forecast)?;
        let amount = fra.amount(rate);
        let discount = market.curve(fra.discount_curve())?;
        Ok(FraValue {
            npv: amount * discount.discount_at(pay)?,
            fair_rate: Some(rate),
            settlement_amount: amount,
        })
    }
}

/// Share of a year covered by a three-month future, by contract.
const FUTURE_YEARS: f64 = 0.25;

/// A three-month interest rate future.
///
/// Quoted as 100 less a rate in percent. Futures exist here on overnight rates,
/// compounded daily between two third Wednesdays, and on three-month EURIBOR.
///
/// ```
/// use oxi_ito::{Date, Market, OvernightIndex::Sofr, RateFuture};
///
/// let today = Date::new(2026, 3, 16)?;
/// let quotes = [("1M", 0.0365), ("FUT-2026-06", 96.42)];
/// let market = Market::new(today).with_ois_curve(Sofr, &quotes)?;
///
/// // Ten contracts of a million dollars, bought at 96.40
/// let future = RateFuture::new(Sofr, 2026, 6)?.with_notional(1e7)?.with_traded_price(96.40)?;
/// let value = future.price(&market)?;
/// assert!((value.price - 96.42).abs() < 1e-9);
/// assert!((value.npv - 500.0).abs() < 1e-4); // 25 dollars per basis point and contract
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct RateFuture {
    index: RateIndex,
    year: i32,
    month: u32,
    start: Date,
    end: Date,
    notional: f64,
    traded_price: f64,
    convexity: f64,
}

impl RateFuture {
    /// The future whose three months start on the third Wednesday of a month.
    ///
    /// Defaults: a notional of 1 bought at a price of 100, no convexity
    /// adjustment.
    pub fn new(index: impl Into<RateIndex>, year: i32, month: u32) -> Result<Self> {
        let index = index.into();
        check_input(index, CurveInput::Future { year, month })?;
        let start = third_wednesday(year, month)?;
        let end = match index {
            RateIndex::Overnight(_) => future_end(year, month)?,
            RateIndex::Term(_) => index.maturity_date(start)?,
        };
        Ok(Self {
            index,
            year,
            month,
            start,
            end,
            notional: 1.0,
            traded_price: 100.0,
            convexity: 0.0,
        })
    }

    /// Sets the notional: contracts times contract size. Negative for futures
    /// sold.
    pub fn with_notional(mut self, notional: f64) -> Result<Self> {
        self.notional = finite("notional", notional)?;
        Ok(self)
    }

    /// Sets the price from which gains are counted.
    pub fn with_traded_price(mut self, price: f64) -> Result<Self> {
        self.traded_price = finite("traded_price", price)?;
        Ok(self)
    }

    /// Sets how far the future's rate lies above the forward rate. 0.0001 is one
    /// basis point.
    pub fn with_convexity(mut self, adjustment: f64) -> Result<Self> {
        self.convexity = finite("convexity", adjustment)?;
        Ok(self)
    }

    /// The index behind the future.
    pub fn index(&self) -> RateIndex {
        self.index
    }

    /// Year and month in which the three months start.
    pub fn contract_month(&self) -> (i32, u32) {
        (self.year, self.month)
    }

    /// Start of the three months.
    pub fn start(&self) -> Date {
        self.start
    }

    /// End of the three months.
    pub fn end(&self) -> Date {
        self.end
    }

    /// The notional.
    pub fn notional(&self) -> f64 {
        self.notional
    }

    /// The price from which gains are counted.
    pub fn traded_price(&self) -> f64 {
        self.traded_price
    }

    /// How far the future's rate lies above the forward rate.
    pub fn convexity(&self) -> f64 {
        self.convexity
    }

    /// Values the future with the [`DiscountingEngine`].
    pub fn price(&self, market: &Market) -> Result<FutureValue> {
        DiscountingEngine.price(self, market)
    }

    /// Exact derivatives of the gain with respect to each quote of a curve, per
    /// unit of quote and in quote order.
    pub fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
        let rate = self.rate(market)?;
        let name = self.index.name();
        gradient(market, curve, [name, name], |[forecast, _]| {
            let price = self.quoted(rate.value(forecast)?);
            Ok(self.gain(price))
        })
    }

    pub(crate) fn rate(&self, market: &Market) -> Result<FutureRate> {
        let forecast = clock(market.curve(self.index.name())?);
        let (as_of, fixings) = (market.as_of(), market.fixings(self.index));
        Ok(match self.index {
            RateIndex::Term(_) => FutureRate::Term(FloatingRate::new(
                self.index, self.start, as_of, fixings, forecast,
            )?),
            RateIndex::Overnight(index) => {
                let dates = (self.start, self.end, self.end);
                let rules = OvernightAccrual::default();
                let (interest, years) =
                    Interest::single(index, dates, rules, as_of, fixings, forecast)?;
                FutureRate::Overnight(interest, years)
            }
        })
    }

    fn quoted<T: Real>(&self, rate: T) -> T {
        (-rate - self.convexity + 1.0) * 100.0
    }

    fn gain<T: Real>(&self, price: T) -> T {
        (price - self.traded_price) * (self.notional * FUTURE_YEARS / 100.0)
    }
}

pub(crate) enum FutureRate {
    Term(FloatingRate),
    Overnight(Interest, f64),
}

impl FutureRate {
    pub(crate) fn value<T: Real>(&self, forecast: &View<T>) -> Result<T> {
        match self {
            Self::Term(rate) => rate.value(forecast),
            Self::Overnight(interest, years) => Ok(interest.value(forecast)? / *years),
        }
    }
}

/// The value of a [`RateFuture`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct FutureValue {
    /// Gain since the trade. It is not discounted, because exchanges pay gains
    /// daily.
    pub npv: f64,
    /// Price of the future.
    pub price: f64,
    /// Forward rate behind the price, without the convexity adjustment.
    pub forward_rate: f64,
}

/// Prices are not rounded to the exchange's tick. Once the rate is fixed, the
/// price is the final settlement price.
///
/// QuantLib counterpart: `OvernightIndexFuture`, or for EURIBOR the implied
/// quote of `FuturesRateHelper`.
impl PricingEngine<RateFuture> for DiscountingEngine {
    type Output = FutureValue;

    fn price(&self, future: &RateFuture, market: &Market) -> Result<FutureValue> {
        let forecast = View::Constant(market.curve(future.index.name())?);
        let forward_rate: f64 = future.rate(market)?.value(&forecast)?;
        let price = future.quoted(forward_rate);
        Ok(FutureValue {
            npv: future.gain(price),
            price,
            forward_rate,
        })
    }
}
