// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use oxi_ito_time::Date;

use crate::contract::{Contract, check_level, contract_terms, option_values};
use crate::finite_difference::{self as grid, Gridded, Part, Profile, Rights};
use crate::{Error, FiniteDifferenceEngine, Market, OptionKind, OptionValue, Result};

/// An option that can be exercised on some dates, of which the last is its expiry.
///
/// Dates before the market date no longer count. On the market date itself the option
/// can still be exercised.
///
/// ```
/// use oxi_ito::{AmericanOption, BermudanOption, Date, DayCount, DiscountCurve, EuropeanOption};
/// use oxi_ito::{Market, OptionKind::Put, Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
///
/// let dates = [Date::new(2026, 6, 19)?, Date::new(2026, 9, 18)?, Date::new(2026, 12, 18)?];
/// let some = BermudanOption::new("ACME", Put, 105.0, &dates)?.price(&market)?.npv;
/// assert!(some > EuropeanOption::new("ACME", Put, 105.0, dates[2])?.price(&market)?.npv);
/// assert!(some < AmericanOption::new("ACME", Put, 105.0, dates[2])?.price(&market)?.npv);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct BermudanOption {
    contract: Contract,
    kind: OptionKind,
    strike: f64,
    dates: Vec<Date>,
}

/// Sorts exercise dates, of which there must be one.
pub(crate) fn check_dates(dates: &[Date]) -> Result<(Vec<Date>, Date)> {
    let mut dates = dates.to_vec();
    dates.sort_unstable();
    dates.dedup();
    match dates.last() {
        Some(&last) => Ok((dates, last)),
        None => Err(Error::invalid("give at least one exercise date")),
    }
}

impl BermudanOption {
    /// One option bought.
    pub fn new(
        underlying: impl Into<String>,
        kind: OptionKind,
        strike: f64,
        exercise_dates: &[Date],
    ) -> Result<Self> {
        let (dates, expiry) = check_dates(exercise_dates)?;
        Ok(Self {
            contract: Contract::new(underlying, expiry),
            kind,
            strike: check_level("strike", strike)?,
            dates,
        })
    }

    /// Whether this is a call or a put.
    pub fn kind(&self) -> OptionKind {
        self.kind
    }

    /// The strike.
    pub fn strike(&self) -> f64 {
        self.strike
    }

    /// Dates on which it can be exercised, in order.
    pub fn exercise_dates(&self) -> &[Date] {
        &self.dates
    }

    /// The volatility at which one option, bought, is worth `price`.
    ///
    /// Time to expiry is measured as the market's volatility for the underlying
    /// measures it, or in ACT/365F if it has none.
    pub fn implied_volatility(&self, market: &Market, price: f64) -> Result<f64> {
        let engine = self.contract.engine.unwrap_or_default();
        grid::implied_volatility(self, &self.contract, engine, market, price)
    }

    fn grid(&self, _: &Market) -> Result<Option<FiniteDifferenceEngine>> {
        Ok(Some(self.contract.engine.unwrap_or_default()))
    }
}

contract_terms!(BermudanOption);
option_values!(BermudanOption, grid);

impl Gridded for BermudanOption {
    fn parts(&self) -> Vec<Part> {
        vec![Part::new(Profile::vanilla(self.kind, self.strike))]
    }

    fn rights(&self) -> Rights {
        Rights::On(self.dates.clone())
    }

    fn single_strike(&self) -> Option<f64> {
        Some(self.strike)
    }
}
