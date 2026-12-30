// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use std::sync::Arc;

use oxi_ito_time::Date;

use crate::bermudan::check_dates;
use crate::contract::{Contract, check_level, contract_terms, option_values};
use crate::finite_difference::{CustomPayoff, Gridded, Part, Profile, Rights};
use crate::{FiniteDifferenceEngine, Market, OptionValue, Result};

/// An option with a payoff of your own, a function of the price when it is exercised.
///
/// It is European unless [`exercisable_at_any_time`](Self::exercisable_at_any_time) or
/// [`exercisable_on`](Self::exercisable_on) says otherwise. If volatility depends on
/// the strike, it is valued with local volatility, because it has no strike of its own.
///
/// ```
/// use std::sync::Arc;
/// use oxi_ito::{CustomPayoff, Date, DayCount, DiscountCurve, Market, PayoffOption};
/// use oxi_ito::{Result, Underlying, Volatility};
///
/// /// Pays most if the price ends at 100, and nothing beyond 90 or 110.
/// #[derive(Debug)]
/// struct Butterfly;
///
/// impl CustomPayoff for Butterfly {
///     fn values(&self, prices: &[f64]) -> Result<Vec<f64>> {
///         Ok(prices.iter().map(|s| (10.0 - (s - 100.0).abs()).max(0.0)).collect())
///     }
/// }
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
/// let option = PayoffOption::new("ACME", Arc::new(Butterfly), Date::new(2026, 12, 18)?)
///     .with_bends(&[90.0, 100.0, 110.0])?;
/// assert!((option.price(&market)?.npv - 1.7).abs() < 0.1);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct PayoffOption {
    contract: Contract,
    payoff: Arc<dyn CustomPayoff>,
    bends: Vec<f64>,
    rights: Rights,
}

impl PayoffOption {
    /// One option bought.
    pub fn new(underlying: impl Into<String>, payoff: Arc<dyn CustomPayoff>, expiry: Date) -> Self {
        Self {
            contract: Contract::new(underlying, expiry),
            payoff,
            bends: Vec::new(),
            rights: Rights::AtExpiry,
        }
    }

    /// Names the prices at which the payoff bends or jumps, such as strikes. Values are
    /// more accurate with them.
    pub fn with_bends(mut self, prices: &[f64]) -> Result<Self> {
        for &price in prices {
            check_level("a price at which the payoff bends", price)?;
        }
        self.bends = prices.to_vec();
        Ok(self)
    }

    /// Lets it be exercised on any day up to expiry.
    pub fn exercisable_at_any_time(mut self) -> Self {
        self.rights = Rights::Always;
        self
    }

    /// Lets it be exercised on these dates, as well as on its expiry date.
    pub fn exercisable_on(mut self, dates: &[Date]) -> Result<Self> {
        let expiry = self.contract.expiry;
        let (dates, last) = check_dates(dates)?;
        if last > expiry {
            return Err(crate::Error::invalid(format!(
                "exercise date {last} is after the expiry date {expiry}"
            )));
        }
        self.rights = Rights::On(dates);
        Ok(self)
    }

    /// The payoff.
    pub fn payoff(&self) -> &Arc<dyn CustomPayoff> {
        &self.payoff
    }

    /// Prices at which the payoff bends or jumps.
    pub fn bends(&self) -> &[f64] {
        &self.bends
    }

    /// Dates on which it can be exercised before expiry, or `None` for every day.
    pub fn exercise_dates(&self) -> Option<&[Date]> {
        match &self.rights {
            Rights::AtExpiry => Some(&[]),
            Rights::On(dates) => Some(dates),
            Rights::Always => None,
        }
    }

    fn grid(&self, _: &Market) -> Result<Option<FiniteDifferenceEngine>> {
        Ok(Some(self.contract.engine.unwrap_or_default()))
    }
}

contract_terms!(PayoffOption);
option_values!(PayoffOption, grid);

impl Gridded for PayoffOption {
    fn parts(&self) -> Vec<Part> {
        let mut bends = self.bends.clone();
        bends.sort_by(f64::total_cmp);
        bends.dedup();
        vec![Part::new(Profile::Custom(self.payoff.clone(), bends))]
    }

    fn rights(&self) -> Rights {
        self.rights.clone()
    }

    fn bends(&self) -> &[f64] {
        &self.bends
    }

    fn single_strike(&self) -> Option<f64> {
        None
    }
}
