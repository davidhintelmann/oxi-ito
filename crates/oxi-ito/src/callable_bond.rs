// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. Behaviour follows QuantLib's CallableFixedRateBond, except where
// docs/DIVERGENCES.md says otherwise.

use oxi_ito_time::Date;

use crate::bond::{check_price, matured, solve_decreasing};
use crate::error::finite;
use crate::{Bond, Error, HullWhite, Market, Result};

/// A bond that the issuer can buy back early, the holder can sell back early, or both.
///
/// A right of the issuer is a call, and makes the bond worth less. One of the holder is a put, and
/// makes it worth more. Each can be used on given dates at a clean price per 100 of face value,
/// to which accrued interest is added. A coupon whose ex-dividend day has come still goes to the
/// holder.
///
/// It is valued by a model such as [`HullWhite`](crate::HullWhite).
///
/// ```
/// use oxi_ito::{Bond, CallableBond, Date, HullWhite, Market, OvernightIndex::Sofr, Schedule};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today).with_ois_curve(Sofr, &[("1Y", 0.036), ("10Y", 0.038)])?;
/// let (start, end) = (Date::new(2025, 9, 15)?, Date::new(2033, 9, 15)?);
/// let schedule = Schedule::builder(start, end, "6M".parse()?).build()?;
/// let bond = Bond::fixed_rate(0.05, schedule)?.with_discount_curve("SOFR");
///
/// // The issuer can repay it at par from 2028 on, once a year.
/// let years = [2028, 2029, 2030, 2031, 2032];
/// let calls = years.map(|year| Ok((Date::new(year, 9, 15)?, 100.0)));
/// let calls = calls.into_iter().collect::<oxi_ito::Result<Vec<_>>>()?;
/// let callable = CallableBond::new(bond).with_calls(&calls)?.with_notice(30)?;
///
/// let model = HullWhite::new(0.03, 0.01)?;
/// let value = model.price(&callable, &market)?;
/// assert!(value.clean_price < value.plain_clean_price);
///
/// // The spread over the curve that a market price implies, apart from the value of the calls.
/// let spread = model.option_adjusted_spread(&callable, &market, 101.0, Some(2))?;
/// assert!(spread > 0.0);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct CallableBond {
    bond: Bond,
    calls: Vec<(Date, f64)>,
    puts: Vec<(Date, f64)>,
    notice: i32,
}

/// One right to end the bond early.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EarlyEnd {
    /// Last day to decide.
    pub(crate) decided: Date,
    /// The day on which the bond ends.
    pub(crate) date: Date,
    pub(crate) price: f64,
    pub(crate) by_holder: bool,
}

impl CallableBond {
    /// A bond without any rights yet.
    pub fn new(bond: Bond) -> Self {
        Self {
            bond,
            calls: Vec::new(),
            puts: Vec::new(),
            notice: 0,
        }
    }

    fn check(&self, rights: &[(Date, f64)]) -> Result<Vec<(Date, f64)>> {
        let maturity = self.bond.maturity();
        for &(date, price) in rights {
            finite("price", price)?;
            if date >= maturity {
                return Err(Error::invalid(format!(
                    "the bond ends on {maturity}, so it cannot end early on {date}"
                )));
            }
        }
        let mut rights = rights.to_vec();
        rights.sort_by_key(|r| r.0);
        if let Some(w) = rights.windows(2).find(|w| w[0].0 == w[1].0) {
            return Err(Error::invalid(format!(
                "there are two prices for {}",
                w[0].0
            )));
        }
        Ok(rights)
    }

    /// Sets when the issuer can buy the bond back, with the clean price on each date.
    pub fn with_calls(mut self, calls: &[(Date, f64)]) -> Result<Self> {
        self.calls = self.check(calls)?;
        Ok(self)
    }

    /// Sets when the holder can sell the bond back, with the clean price on each date.
    pub fn with_puts(mut self, puts: &[(Date, f64)]) -> Result<Self> {
        self.puts = self.check(puts)?;
        Ok(self)
    }

    /// Sets how many calendar days before each date the issuer or the holder must decide. None by
    /// default.
    ///
    /// A longer notice lowers the value of their right.
    pub fn with_notice(mut self, days: i32) -> Result<Self> {
        if !(0..=366).contains(&days) {
            return Err(Error::invalid(format!(
                "notice must be between 0 and 366 days, got {days}"
            )));
        }
        self.notice = days;
        Ok(self)
    }

    /// The bond as it would be without these rights.
    pub fn bond(&self) -> &Bond {
        &self.bond
    }

    /// When the issuer can buy the bond back, and for how much.
    pub fn calls(&self) -> &[(Date, f64)] {
        &self.calls
    }

    /// When the holder can sell the bond back, and for how much.
    pub fn puts(&self) -> &[(Date, f64)] {
        &self.puts
    }

    /// Calendar days before each date on which the decision must be made.
    pub fn notice(&self) -> i32 {
        self.notice
    }

    /// Rights that can still be used by whoever buys the bond in this market, in order.
    pub(crate) fn rights(&self, market: &Market) -> Result<Vec<EarlyEnd>> {
        let settlement = self.bond.settlement_date(market.as_of())?;
        let mut rights = Vec::with_capacity(self.calls.len() + self.puts.len());
        for (list, by_holder) in [(&self.calls, false), (&self.puts, true)] {
            for &(date, price) in list {
                let decided = date.add_days(-self.notice)?;
                if decided > settlement {
                    rights.push(EarlyEnd {
                        decided,
                        date,
                        price,
                        by_holder,
                    });
                }
            }
        }
        rights.sort_by_key(|r| r.date);
        Ok(rights)
    }
}

impl HullWhite {
    /// The spread to add to the discount curve's zero rates at which a callable bond has a clean
    /// price under the model (OAS).
    ///
    /// It is what the price offers beyond the curve, once the value of the calls and puts is taken
    /// into account. `frequency` is as in [`Bond::with_z_spread`]. A spread already set there is
    /// ignored.
    pub fn option_adjusted_spread(
        &self,
        bond: &CallableBond,
        market: &Market,
        clean_price: f64,
        frequency: Option<u32>,
    ) -> Result<f64> {
        let plain = bond.bond();
        let settlement = plain.settlement_date(market.as_of())?;
        check_price(clean_price + plain.accrued(settlement)?)?;
        if plain.held_on(settlement)?.is_empty() {
            return Err(matured(settlement));
        }
        let floor = plain.lowest_spread(market, frequency)?;
        let price = |spread: f64| {
            let moved = plain.clone().with_z_spread(spread, frequency)?;
            let moved = CallableBond {
                bond: moved,
                ..bond.clone()
            };
            Ok(self.callable(&moved, market, false)?.clean_price)
        };
        solve_decreasing("spread", price, clean_price, floor)
    }
}

/// The value of a [`CallableBond`] under a [`HullWhite`] model, and how it moves.
///
/// Prices are per 100 of face value and for the settlement date. The other numbers are for all of
/// the face value.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct CallableBondValue {
    /// The date on which a trade settles.
    pub settlement: Date,
    /// Value of all payments on the reference date of the curve.
    pub npv: f64,
    /// Price without accrued interest.
    pub clean_price: f64,
    /// Price with accrued interest.
    pub dirty_price: f64,
    /// Accrued interest.
    pub accrued: f64,
    /// Clean price of the same bond without calls and puts.
    pub plain_clean_price: f64,
    /// With respect to all zero rates at once, continuously compounded in ACT/365F. Multiply by
    /// 1e-4 for one basis point.
    pub delta: f64,
    /// Of delta, with respect to the same move.
    pub gamma: f64,
    /// With respect to all volatilities of the model at once. Multiply by 1e-4 for one basis
    /// point.
    pub vega: f64,
    /// With respect to the speed of reversion.
    pub by_reversion: f64,
}

impl CallableBondValue {
    /// Share of the value that is lost if all zero rates rise by one, for a small rise. Often called
    /// effective duration.
    pub fn duration(&self) -> f64 {
        -self.delta / self.npv
    }

    /// Second derivative of the value by all zero rates, over the value. Often called effective
    /// convexity. Calls make it negative when they are about to be used.
    pub fn convexity(&self) -> f64 {
        self.gamma / self.npv
    }
}
