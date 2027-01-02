// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/instruments/makeois.cpp,
// ql/instruments/overnightindexedswap.cpp
// Copyright (C) 2009, 2014, 2015 Ferdinando Ametrano
// Copyright (C) 2009 Roland Lichters
// Copyright (C) 2015 Paolo Mazzocchi
// Copyright (C) 2017 Joseph Jeisman
// Copyright (C) 2017 Fabrice Lecuyer
// Copyright (C) 2026 Sergio Araujo

use oxi_ito_time::{Convention, Date, Schedule, Tenor, TimeUnit};

use crate::engine::{DiscountingEngine, PricingEngine, SwapValue};
use crate::error::finite;
use crate::{Error, Market, OvernightAccrual, OvernightIndex, Result};

/// Which leg the holder pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// Pay the fixed rate, receive the overnight rate.
    PayFixed,
    /// Receive the fixed rate, pay the overnight rate.
    ReceiveFixed,
}

/// An overnight indexed swap: a fixed rate against an averaged overnight rate,
/// both paid on the same dates.
///
/// The swap is plain data. It holds no market, so one value can be priced
/// against any number of [`Market`] snapshots.
#[derive(Debug, Clone, PartialEq)]
pub struct OvernightSwap {
    index: OvernightIndex,
    start: Date,
    tenor: Tenor,
    schedule: Schedule,
    accrual: OvernightAccrual,
    side: Side,
    notional: f64,
    fixed_rate: f64,
    spread: f64,
    payment_lag: i32,
    discount_curve: Option<String>,
}

impl OvernightSwap {
    /// A swap starting on the index's usual spot date for `trade_date`.
    ///
    /// Defaults: pay fixed at 0%, notional 1, no spread, no payment lag,
    /// yearly payments of the compounded rate. Markets differ on the last three,
    /// so set them to match the trade.
    pub fn new(index: OvernightIndex, trade_date: Date, tenor: Tenor) -> Result<Self> {
        let spot = index
            .calendar()
            .add_business_days(trade_date, index.spot_days())?;
        Self::starting(index, spot, tenor)
    }

    /// A swap with an explicit start date.
    pub fn starting(index: OvernightIndex, start: Date, tenor: Tenor) -> Result<Self> {
        let yearly = Tenor::new(1, TimeUnit::Years);
        Ok(Self {
            index,
            start,
            tenor,
            schedule: schedule(index, start, tenor, yearly)?,
            accrual: OvernightAccrual::default(),
            side: Side::PayFixed,
            notional: 1.0,
            fixed_rate: 0.0,
            spread: 0.0,
            payment_lag: 0,
            discount_curve: None,
        })
    }

    /// Sets which leg is paid.
    pub fn with_side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    /// Sets the notional.
    pub fn with_notional(mut self, notional: f64) -> Result<Self> {
        self.notional = finite("notional", notional)?;
        Ok(self)
    }

    /// Sets the fixed rate, as a decimal: 0.03 is 3%.
    pub fn with_fixed_rate(mut self, rate: f64) -> Result<Self> {
        self.fixed_rate = finite("fixed_rate", rate)?;
        Ok(self)
    }

    /// Adds a spread to the averaged overnight rate.
    pub fn with_spread(mut self, spread: f64) -> Result<Self> {
        self.spread = finite("spread", spread)?;
        Ok(self)
    }

    /// Sets how many business days after each period its payment falls.
    pub fn with_payment_lag(mut self, days: i32) -> Result<Self> {
        self.payment_lag = check_days("payment lag", days)?;
        Ok(self)
    }

    /// Sets the time between payments on both legs, such as `6M`.
    pub fn with_step(mut self, step: Tenor) -> Result<Self> {
        let whole = schedule(self.index, self.start, self.tenor, step)?;
        self.schedule = whole.starting_on(self.schedule.dates()[0])?;
        Ok(self)
    }

    /// Sets how overnight rates are observed and averaged.
    pub fn with_accrual(mut self, accrual: OvernightAccrual) -> Self {
        self.accrual = accrual;
        self
    }

    /// Discounts on a named curve instead of the index's own.
    pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
        self.discount_curve = Some(name.into());
        self
    }

    /// The overnight index.
    pub fn index(&self) -> OvernightIndex {
        self.index
    }

    /// Accrual dates, shared by both legs.
    pub fn schedule(&self) -> &Schedule {
        &self.schedule
    }

    /// How overnight rates are observed and averaged.
    pub fn accrual(&self) -> OvernightAccrual {
        self.accrual
    }

    /// Which leg is paid.
    pub fn side(&self) -> Side {
        self.side
    }

    /// The notional.
    pub fn notional(&self) -> f64 {
        self.notional
    }

    /// The fixed rate.
    pub fn fixed_rate(&self) -> f64 {
        self.fixed_rate
    }

    /// The spread over the overnight rate.
    pub fn spread(&self) -> f64 {
        self.spread
    }

    /// Payment lag in business days.
    pub fn payment_lag(&self) -> i32 {
        self.payment_lag
    }

    /// Name of the curve used for discounting.
    pub fn discount_curve(&self) -> &str {
        self.discount_curve.as_deref().unwrap_or(self.index.name())
    }

    /// The same swap without the periods that start before a date, on which one must start.
    pub(crate) fn from(mut self, date: Date) -> Result<Self> {
        self.schedule = self.schedule.starting_on(date)?;
        Ok(self)
    }

    /// Values the swap with the [`DiscountingEngine`].
    pub fn price(&self, market: &Market) -> Result<SwapValue> {
        DiscountingEngine.price(self, market)
    }
}

/// Accrual dates counted back from the end of the swap.
pub(crate) fn schedule(
    index: OvernightIndex,
    start: Date,
    tenor: Tenor,
    step: Tenor,
) -> Result<Schedule> {
    let calendar = index.calendar();
    let end_of_month = calendar.is_end_of_month(start)?;
    let mut end = start.add_tenor(tenor)?;
    if end_of_month && matches!(tenor.unit(), TimeUnit::Months | TimeUnit::Years) {
        end = calendar.end_of_month(end)?;
    }
    Ok(Schedule::builder(start, end, step)
        .with_calendar(calendar, Convention::ModifiedFollowing)
        .with_end_of_month(end_of_month)
        .build()?)
}

pub(crate) fn check_days(name: &str, days: i32) -> Result<i32> {
    if (0..=30).contains(&days) {
        Ok(days)
    } else {
        Err(Error::invalid(format!(
            "{name} must be between 0 and 30 business days, got {days}"
        )))
    }
}
