// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use oxi_ito_math::exp;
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
    /// By ex-date.
    cash: Vec<(Date, f64)>,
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
            cash: Vec::new(),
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

    /// Pays amounts in cash, each on its ex-date, on top of any yield or curve.
    ///
    /// The price falls by the amount when trading starts on the ex-date. Dates up to
    /// the market's own are ignored, because the spot price already reflects them.
    /// Amounts count as paid on the ex-date: if payment is much later, give their
    /// value on that day.
    ///
    /// Most options on this underlying are then valued by the
    /// [`FiniteDifferenceEngine`](crate::FiniteDifferenceEngine), which says how it
    /// reads volatilities. Those on several underlyings need volatilities by strike.
    pub fn with_cash_dividends(mut self, dividends: &[(Date, f64)]) -> Result<Self> {
        if self.pair.is_some() {
            return Err(Error::invalid("a currency pays no cash dividends"));
        }
        for &(date, amount) in dividends {
            if !(amount >= 0.0 && amount.is_finite()) {
                return Err(Error::invalid(format!(
                    "a dividend must be zero or more, got {amount} on {date}"
                )));
            }
        }
        self.cash = dividends.to_vec();
        self.cash.sort_by_key(|d| d.0);
        if let Some(pair) = self.cash.windows(2).find(|w| w[0].0 == w[1].0) {
            return Err(Error::invalid(format!("two dividends on {}", pair[0].0)));
        }
        Ok(self)
    }

    /// Cash dividends by ex-date.
    pub fn cash_dividends(&self) -> &[(Date, f64)] {
        &self.cash
    }

    /// Dividends whose ex-date is after one date and not after another.
    pub(crate) fn cash_dividends_between(
        &self,
        from: Date,
        to: Date,
    ) -> impl Iterator<Item = (Date, f64)> {
        let inside = move |d: &&(Date, f64)| d.0 > from && d.0 <= to && d.1 > 0.0;
        self.cash.iter().filter(inside).copied()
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
            Dividends::Yield(rate) => Ok(exp(-rate * self.dividend_years(market, date)?)),
            Dividends::Curve(name) => self.discount_from_spot(market, name, date),
        }
    }
}
