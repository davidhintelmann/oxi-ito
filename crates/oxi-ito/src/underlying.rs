// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use oxi_ito_time::{Date, DayCount};

use crate::error::finite;
use crate::{Error, FxPair, Market, Result};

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
    pair: Option<FxPair>,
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
            pair: None,
        })
    }

    /// The base currency of a pair, at its spot rate, with a discount curve for
    /// each currency.
    ///
    /// The spot rate is for exchange on the pair's
    /// [spot date](FxPair::spot_date), not today. Options on it settle on the spot
    /// date that belongs to their expiry.
    ///
    /// ```
    /// use oxi_ito::{Date, DayCount, DiscountCurve, FxPair, Market, Underlying};
    ///
    /// let today = Date::new(2026, 3, 16)?;
    /// let flat = |rate| DiscountCurve::flat(today, rate, DayCount::Actual365Fixed);
    /// let pair: FxPair = "EURUSD".parse()?;
    /// let market = Market::new(today)
    ///     .with_curve("EUR", flat(0.021)?)
    ///     .with_curve("USD", flat(0.036)?)
    ///     .with_underlying("EURUSD", Underlying::fx(pair, 1.17, "EUR", "USD")?);
    /// assert_eq!(market.forward("EURUSD", pair.spot_date(today)?)?, 1.17);
    /// assert!(market.forward("EURUSD", Date::new(2027, 3, 18)?)? > 1.187);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn fx(
        pair: FxPair,
        spot: f64,
        base_curve: impl Into<String>,
        quote_curve: impl Into<String>,
    ) -> Result<Self> {
        let mut underlying = Self::new(spot, quote_curve)?.with_dividend_curve(base_curve);
        underlying.pair = Some(pair);
        Ok(underlying)
    }

    /// Changes the spot price.
    pub fn with_spot(mut self, spot: f64) -> Result<Self> {
        self.spot = check_spot(spot)?;
        Ok(self)
    }

    /// Pays dividends at a continuously compounded rate, in ACT/365F.
    pub fn with_dividend_yield(mut self, rate: f64) -> Result<Self> {
        if self.pair.is_some() {
            return Err(Error::invalid(
                "a currency earns interest on its curve, not a dividend yield",
            ));
        }
        self.dividends = Dividends::Yield(finite("dividend yield", rate)?);
        Ok(self)
    }

    /// Pays dividends at the rates of a named curve. For a currency, this is a
    /// discount curve in that currency.
    pub fn with_dividend_curve(mut self, name: impl Into<String>) -> Self {
        self.dividends = Dividends::Curve(name.into());
        self
    }

    /// The currency pair, if it is one.
    pub fn pair(&self) -> Option<FxPair> {
        self.pair
    }

    /// Day on which the spot price is paid: today, except for currencies.
    pub(crate) fn spot_date(&self, market: &Market) -> Result<Date> {
        self.settlement(market.as_of())
    }

    /// Day on which an option that expires on a date is settled.
    pub(crate) fn settlement(&self, expiry: Date) -> Result<Date> {
        self.pair.map_or(Ok(expiry), |p| p.spot_date(expiry))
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

    /// Years of dividends from the spot date up to a date.
    pub(crate) fn dividend_years(&self, market: &Market, date: Date) -> Result<f64> {
        match &self.dividends {
            Dividends::Yield(_) => Ok(DayCount::Actual365Fixed.year_fraction(market.as_of(), date)),
            Dividends::Curve(name) => self.years_from_spot(market, name, date),
        }
    }

    /// Years on a curve from the spot date up to a date.
    pub(crate) fn years_from_spot(&self, market: &Market, curve: &str, date: Date) -> Result<f64> {
        let curve = market.curve(curve)?;
        Ok(match self.pair {
            None => curve.time(date),
            Some(_) => curve.time(date) - curve.time(self.spot_date(market)?),
        })
    }

    /// Discount factor on a curve from the spot date up to a date.
    pub(crate) fn discount_from_spot(
        &self,
        market: &Market,
        curve: &str,
        date: Date,
    ) -> Result<f64> {
        let curve = market.curve(curve)?;
        Ok(match self.pair {
            None => curve.discount(date)?,
            Some(_) => curve.discount(date)? / curve.discount(self.spot_date(market)?)?,
        })
    }

    /// The share of today's price that is not paid out by a date.
    pub(crate) fn dividend_discount(&self, market: &Market, date: Date) -> Result<f64> {
        match &self.dividends {
            Dividends::Yield(rate) => Ok((-rate * self.dividend_years(market, date)?).exp()),
            Dividends::Curve(name) => self.discount_from_spot(market, name, date),
        }
    }
}
