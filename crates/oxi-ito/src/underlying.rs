// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use oxi_ito_time::{Date, DayCount};

use crate::error::finite;
use crate::{Error, Market, Result};

/// Income from holding an underlying.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Dividends {
    /// Continuously compounded rate, in ACT/365F.
    Yield(f64),
    /// Curve whose discount factors give the income.
    Curve(String),
}

/// Something options are written on: a share, an index or a currency.
///
/// Its price is expected to grow at the rates of a discount curve in the
/// currency of the price, less any dividends.
#[derive(Debug, Clone, PartialEq)]
pub struct Underlying {
    spot: f64,
    discount_curve: String,
    dividends: Dividends,
}

fn check_spot(spot: f64) -> Result<f64> {
    if spot > 0.0 && spot.is_finite() {
        Ok(spot)
    } else {
        Err(Error::invalid(format!(
            "spot price must be above zero, got {spot}"
        )))
    }
}

impl Underlying {
    /// An underlying without dividends, at a spot price for today.
    pub fn new(spot: f64, discount_curve: impl Into<String>) -> Result<Self> {
        Ok(Self {
            spot: check_spot(spot)?,
            discount_curve: discount_curve.into(),
            dividends: Dividends::Yield(0.0),
        })
    }

    /// Changes the spot price.
    pub fn with_spot(mut self, spot: f64) -> Result<Self> {
        self.spot = check_spot(spot)?;
        Ok(self)
    }

    /// Pays dividends at a continuously compounded rate, in ACT/365F.
    pub fn with_dividend_yield(mut self, rate: f64) -> Result<Self> {
        self.dividends = Dividends::Yield(finite("dividend yield", rate)?);
        Ok(self)
    }

    /// Pays dividends at the rates of a named curve. For a currency, this is a
    /// discount curve in that currency.
    pub fn with_dividend_curve(mut self, name: impl Into<String>) -> Self {
        self.dividends = Dividends::Curve(name.into());
        self
    }

    /// The spot price.
    pub fn spot(&self) -> f64 {
        self.spot
    }

    /// Name of the curve on which the price grows.
    pub fn discount_curve(&self) -> &str {
        &self.discount_curve
    }

    /// The dividend yield, unless dividends come from a curve.
    pub fn dividend_yield(&self) -> Option<f64> {
        match self.dividends {
            Dividends::Yield(rate) => Some(rate),
            Dividends::Curve(_) => None,
        }
    }

    /// Name of the dividend curve, if there is one.
    pub fn dividend_curve(&self) -> Option<&str> {
        match &self.dividends {
            Dividends::Yield(_) => None,
            Dividends::Curve(name) => Some(name),
        }
    }

    pub(crate) fn dividends(&self) -> &Dividends {
        &self.dividends
    }

    /// Years of dividends up to a date.
    pub(crate) fn dividend_years(&self, market: &Market, date: Date) -> Result<f64> {
        match &self.dividends {
            Dividends::Yield(_) => Ok(DayCount::Actual365Fixed.year_fraction(market.as_of(), date)),
            Dividends::Curve(name) => Ok(market.curve(name)?.time(date)),
        }
    }

    /// The share of today's price that is not paid out by a date.
    pub(crate) fn dividend_discount(&self, market: &Market, date: Date) -> Result<f64> {
        match &self.dividends {
            Dividends::Yield(rate) => Ok((-rate * self.dividend_years(market, date)?).exp()),
            Dividends::Curve(name) => market.curve(name)?.discount(date),
        }
    }
}
