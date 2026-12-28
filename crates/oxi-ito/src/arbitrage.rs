// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from P. Carr and D. B. Madan, "A note on sufficient
// conditions for no arbitrage" (2005): prices of calls must fall with the strike,
// no faster than the strike rises, and be convex; and total variance must not fall
// over time at a constant ratio of strike to forward.

use std::fmt;

use oxi_ito_time::Date;

use crate::black::black;
use crate::{Error, Market, OptionKind, Result};

/// A place where option prices from a volatility surface allow a riskless profit.
/// Found by [`Market::volatility_arbitrage`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Arbitrage {
    /// What is wrong.
    pub kind: ArbitrageKind,
    /// The expiry, or the later of the two expiries.
    pub expiry: Date,
    /// The strike, or the middle one of three strikes.
    pub strike: f64,
}

/// The two kinds of [`Arbitrage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArbitrageKind {
    /// Prices at one expiry imply a negative probability near the strike.
    Butterfly,
    /// Total variance falls from the expiry before.
    Calendar,
}

impl fmt::Display for ArbitrageKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Butterfly => "butterfly",
            Self::Calendar => "calendar",
        })
    }
}

/// Differences below this share of the forward, or of the variance, are rounding.
const ROUNDING: f64 = 1e-10;

impl Market {
    /// Checks the volatility of an underlying for arbitrage, at the expiries and
    /// strikes for which it was given. An empty list means that none was found.
    ///
    /// Interpolated volatilities between the strikes are not checked. A surface from
    /// user code has no strikes of its own, so checking one is an error.
    ///
    /// ```
    /// use oxi_ito::{ArbitrageKind, Date, DayCount, DiscountCurve, Market};
    /// use oxi_ito::{Underlying, Volatility};
    ///
    /// let today = Date::new(2026, 3, 16)?;
    /// let smile = vec![(90.0, 0.25), (100.0, 0.40), (110.0, 0.25)];
    /// let market = Market::new(today)
    ///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
    ///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
    ///     .with_volatility("ACME", Volatility::by_strike(&[(Date::new(2026, 6, 19)?, smile)])?)?;
    ///
    /// let found = market.volatility_arbitrage("ACME")?;
    /// assert_eq!((found[0].kind, found[0].strike), (ArbitrageKind::Butterfly, 100.0));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn volatility_arbitrage(&self, underlying: &str) -> Result<Vec<Arbitrage>> {
        let surface = self.volatility_surface(underlying)?;
        if surface.is_custom() {
            return Err(Error::Unsupported(
                "a volatility surface from user code has no strikes to check".to_owned(),
            ));
        }
        let mut found = Vec::new();
        let mut before: Option<(Date, f64, Vec<f64>)> = None;
        for expiry in surface.expiries() {
            let forward = self.option_forward(underlying, expiry)?;
            let years = self.volatility_years(underlying, expiry);
            let deviation = |strike: f64| -> Result<f64> {
                Ok(self.volatility(underlying, expiry, Some(strike))? * years.sqrt())
            };
            let mut strikes = self.volatility_strikes(underlying, expiry)?;
            // At a strike of zero, a call is worth the forward.
            let mut points = vec![(0.0, forward)];
            for &strike in &strikes {
                let deviation = deviation(strike)?;
                let value = black(OptionKind::Call, forward, strike, deviation, 1.0);
                points.push((strike, value));
            }
            let mut report = |kind, strike| {
                found.push(Arbitrage {
                    kind,
                    expiry,
                    strike,
                });
            };
            for (i, &(strike, value)) in points.iter().enumerate().skip(1) {
                let (last_strike, last_value) = points[i - 1];
                // A call above the last strike is worth something, but maybe little.
                let (next_strike, next_value) =
                    points.get(i + 1).copied().unwrap_or((2.0 * strike, 0.0));
                let is_last = i + 1 == points.len();
                let share = (strike - last_strike) / (next_strike - last_strike);
                let chord = last_value + (next_value - last_value) * share;
                let bent = !is_last && value > chord + ROUNDING * forward;
                let rising = is_last && value > last_value + ROUNDING * forward;
                if bent || rising {
                    report(ArbitrageKind::Butterfly, strike);
                }
            }
            if strikes.is_empty() {
                strikes.push(forward);
            }
            if let Some((old_expiry, old_forward, old_strikes)) = &before {
                let old_years = self.volatility_years(underlying, *old_expiry);
                let old_scaled = old_strikes.iter().map(|k| k / old_forward * forward);
                let mut all: Vec<f64> = strikes.iter().copied().chain(old_scaled).collect();
                all.sort_by(f64::total_cmp);
                all.dedup_by(|a, b| (*a - *b).abs() <= ROUNDING * forward);
                for strike in all {
                    let same = Some(strike / forward * old_forward);
                    let old = self.volatility(underlying, *old_expiry, same)?;
                    let variance = deviation(strike)?.powi(2);
                    if variance < old * old * old_years * (1.0 - ROUNDING) {
                        report(ArbitrageKind::Calendar, strike);
                    }
                }
            }
            before = Some((expiry, forward, strikes));
        }
        Ok(found)
    }
}
