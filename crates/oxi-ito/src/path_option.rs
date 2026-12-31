// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use std::fmt;
use std::sync::Arc;

use oxi_ito_time::Date;

use crate::basket::Terms;
use crate::claim::{Payoff, Seen, Simulated};
use crate::contract::Contract;
use crate::error::finite;
use crate::{Error, Market, Result};

/// Prices on many simulated paths.
#[derive(Debug, Clone, Copy)]
pub struct Paths<'a> {
    prices: &'a [f64],
    dates: usize,
    underlyings: usize,
}

impl Paths<'_> {
    /// Number of paths.
    pub fn count(&self) -> usize {
        self.prices.len() / (self.dates * self.underlyings)
    }

    /// Number of dates.
    pub fn dates(&self) -> usize {
        self.dates
    }

    /// Number of underlyings.
    pub fn underlyings(&self) -> usize {
        self.underlyings
    }

    /// All prices of one path: those of all underlyings on one date after another.
    ///
    /// # Panics
    ///
    /// If there is no such path.
    pub fn path(&self, path: usize) -> &[f64] {
        let size = self.dates * self.underlyings;
        &self.prices[path * size..(path + 1) * size]
    }

    /// One price.
    ///
    /// # Panics
    ///
    /// If there is no such path, date or underlying.
    pub fn price(&self, path: usize, date: usize, underlying: usize) -> f64 {
        self.path(path)[date * self.underlyings + underlying]
    }

    /// The prices of all paths, one path after another.
    pub fn prices(&self) -> &[f64] {
        self.prices
    }
}

/// What an option pays by the whole path of prices.
pub trait PathPayoff: fmt::Debug + Send + Sync {
    /// What one unit pays at expiry on each path.
    ///
    /// It is called with many paths at once, from several threads, and must always give the
    /// same amounts for the same prices.
    fn values(&self, paths: &Paths<'_>) -> Result<Vec<f64>>;
}

/// An option with a payoff of your own on the prices of one or more underlyings on dates of
/// your choice.
///
/// It is paid at expiry and valued by the [`MonteCarloEngine`](crate::MonteCarloEngine). Prices
/// on dates before the market date come from
/// [`with_past_prices`](crate::Market::with_past_prices). Today's price is the spot price,
/// unless it is among them. If volatility depends on the strike, local volatility is used.
///
/// ```
/// use std::sync::Arc;
/// use oxi_ito::{Date, DayCount, DiscountCurve, Market, MonteCarloEngine, PathOption};
/// use oxi_ito::{PathPayoff, Paths, PricingEngine, Result, Underlying, Volatility};
///
/// /// Pays each rise from one date to the next, but not more than 5.
/// #[derive(Debug)]
/// struct Cliquet;
///
/// impl PathPayoff for Cliquet {
///     fn values(&self, paths: &Paths<'_>) -> Result<Vec<f64>> {
///         let one = |i| {
///             let rises = paths.path(i).windows(2).map(|p| (p[1] - p[0]).clamp(0.0, 5.0));
///             rises.sum()
///         };
///         Ok((0..paths.count()).map(one).collect())
///     }
/// }
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
/// let dates = [today, Date::new(2026, 9, 16)?, Date::new(2027, 3, 16)?];
/// let option = PathOption::new(&["ACME"], Arc::new(Cliquet), &dates, dates[2])?;
/// let value = MonteCarloEngine::default().price(&option, &market)?;
/// assert!(value.npv > 4.0 && value.npv < 10.0);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct PathOption {
    terms: Terms,
    payoff: Arc<dyn PathPayoff>,
    dates: Vec<Date>,
}

impl PathOption {
    /// One option bought. Dates can be in any order, and the payoff gets them sorted.
    pub fn new(
        underlyings: &[&str],
        payoff: Arc<dyn PathPayoff>,
        dates: &[Date],
        expiry: Date,
    ) -> Result<Self> {
        if underlyings.is_empty() {
            return Err(Error::invalid("a payoff needs at least one underlying"));
        }
        let names = underlyings.iter().map(|&name| name.to_owned()).collect();
        // Checks and sorts the dates.
        let mut contract = Contract::new(underlyings[0], expiry);
        contract.watch(dates)?;
        Ok(Self {
            terms: Terms::new(names, expiry)?,
            payoff,
            dates: contract.watched.unwrap_or_default(),
        })
    }

    /// Sets the number of units, negative for options sold.
    pub fn with_quantity(mut self, quantity: f64) -> Result<Self> {
        self.terms.quantity = finite("quantity", quantity)?;
        Ok(self)
    }

    /// Discounts on a named curve, such as that of the collateral, instead of the curve on
    /// which all underlyings grow.
    pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
        self.terms.discount_curve = Some(name.into());
        self
    }

    /// Names of the underlyings.
    pub fn underlyings(&self) -> &[String] {
        &self.terms.names
    }

    /// The dates whose prices the payoff gets, in order.
    pub fn dates(&self) -> &[Date] {
        &self.dates
    }

    /// The expiry date.
    pub fn expiry(&self) -> Date {
        self.terms.expiry
    }

    /// Number of units.
    pub fn quantity(&self) -> f64 {
        self.terms.quantity
    }

    /// Name of the curve used for discounting, if not that of the underlyings.
    pub fn discount_curve(&self) -> Option<&str> {
        self.terms.discount_curve.as_deref()
    }
}

/// Where a price comes from: it is known, or is on one of the days to look at.
enum Origin {
    Known(f64),
    Day(usize),
}

struct OnPath<'a> {
    payoff: &'a dyn PathPayoff,
    /// By date and underlying.
    origins: Vec<Vec<Origin>>,
}

impl Payoff for OnPath<'_> {
    fn jumps(&self) -> bool {
        // It may, and nobody says.
        true
    }

    fn pay(&self, seen: &Seen, paid: &mut [f64]) -> Result<()> {
        let (dates, underlyings) = (self.origins.len(), seen.prices.len());
        let size = dates * underlyings;
        let mut prices = vec![0.0; size * seen.width];
        for (date, origins) in self.origins.iter().enumerate() {
            for (underlying, origin) in origins.iter().enumerate() {
                let places = prices[date * underlyings + underlying..]
                    .iter_mut()
                    .step_by(size);
                match *origin {
                    Origin::Known(price) => places.for_each(|x| *x = price),
                    Origin::Day(day) => {
                        for (x, price) in places.zip(seen.on(underlying, day)) {
                            *x = *price;
                        }
                    }
                }
            }
        }
        let found = self.payoff.values(&Paths {
            prices: &prices,
            dates,
            underlyings,
        })?;
        if found.len() != paid.len() {
            return Err(Error::invalid(format!(
                "the payoff gave {} amounts for {} paths",
                found.len(),
                paid.len()
            )));
        }
        if let Some(x) = found.iter().find(|x| !x.is_finite()) {
            return Err(Error::invalid(format!(
                "the payoff must be finite, but is {x}"
            )));
        }
        paid.copy_from_slice(&found);
        Ok(())
    }
}

impl Simulated for PathOption {
    fn contracts(&self, _: &Market) -> Result<Vec<Contract>> {
        self.terms.contracts()
    }

    fn strike(&self, _: usize, _: &Market) -> Result<Option<f64>> {
        Ok(None)
    }

    fn correlations(&self, market: &Market) -> Result<Vec<f64>> {
        self.terms.correlations(market)
    }

    fn payment(&self, market: &Market, exercised: Date) -> Result<Option<(String, Date)>> {
        self.terms.payment(market, exercised)
    }

    fn payoff<'a>(&'a self, market: &'a Market) -> Result<(Vec<i32>, Box<dyn Payoff + 'a>)> {
        let as_of = market.as_of();
        let days: Vec<i32> = (self.dates.iter().filter(|&&d| d >= as_of))
            .map(|d| d.unix_days() - as_of.unix_days())
            .collect();
        let past = self.dates.len() - days.len();
        let mut origins = Vec::with_capacity(self.dates.len());
        for (i, &date) in self.dates.iter().enumerate() {
            let one = |name: &String| {
                let known = if date <= as_of {
                    market.past_price(name, date)?
                } else {
                    None
                };
                Ok(known.map_or_else(|| Origin::Day(i.saturating_sub(past)), Origin::Known))
            };
            origins.push(self.terms.names.iter().map(one).collect::<Result<_>>()?);
        }
        let payoff = self.payoff.as_ref();
        Ok((days, Box::new(OnPath { payoff, origins })))
    }
}
