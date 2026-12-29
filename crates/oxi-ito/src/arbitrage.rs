// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from P. Carr and D. B. Madan, "A note on sufficient
// conditions for no arbitrage" (2005): prices of calls must fall with the strike,
// no faster than the strike rises, and be convex; and total variance must not fall
// over time at a constant ratio of strike to forward.

use std::fmt;

use oxi_ito_math::Real;
use oxi_ito_time::Date;

use crate::black::black;
use crate::rest::rest_variance;
use crate::volatility::Slice;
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

/// One condition for a surface to be free of arbitrage.
pub(crate) struct Check<T> {
    pub(crate) place: Arbitrage,
    /// Must not be negative.
    pub(crate) gap: T,
    /// What it would be at a constant volatility.
    pub(crate) usual: f64,
    rounding: f64,
}

impl<T: Real> Check<T> {
    pub(crate) fn fails(&self) -> bool {
        self.gap.value() < -self.rounding
    }
}

/// Volatilities for one expiry, to compare with the next.
struct Smile<'a, T> {
    risky: f64,
    floor: f64,
    years: f64,
    strikes: Vec<f64>,
    slice: Slice<'a, T>,
}

impl Market {
    /// Checks the volatility of an underlying for arbitrage, at the expiries and
    /// strikes for which it was given. An empty list means that none was found.
    ///
    /// Local volatility needs a surface that passes; see
    /// [`with_arbitrage_removed`](Self::with_arbitrage_removed) for one that does not.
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
        let quotes = self.volatility_surface(underlying)?.values();
        let checks = self.arbitrage_checks(underlying, quotes, false)?;
        Ok(checks
            .iter()
            .filter(|c| c.fails())
            .map(|c| c.place)
            .collect())
    }

    /// Everything that must not be negative for a surface to be free of arbitrage.
    pub(crate) fn arbitrage_checks<T: Real>(
        &self,
        underlying: &str,
        quotes: &[T],
        lift: bool,
    ) -> Result<Vec<Check<T>>> {
        let surface = self.volatility_surface(underlying)?;
        if surface.is_custom() {
            return Err(Error::Unsupported(
                "a volatility surface from user code has no strikes to check".to_owned(),
            ));
        }
        let last = surface.expiries().last();
        let mut checks = Vec::new();
        let mut before: Option<Smile<T>> = None;
        for expiry in surface.expiries() {
            // Only quoted smiles are those of the price without its known part.
            let last = last.filter(|_| surface.has_smile()).unwrap_or(expiry);
            let (risky, floor) = self.split(underlying, expiry, last)?;
            let forward = risky + floor;
            let years = self.volatility_years(underlying, expiry);
            let at = || Ok(T::from(self.option_forward(underlying, expiry)?));
            let kept = |date| self.kept(underlying)(date).map(T::from);
            let slice = self.volatility_slice(underlying, expiry, quotes, lift, &at, &kept)?;
            let mut strikes = self.volatility_strikes(underlying, expiry)?;
            let variance = |strike: f64| slice.at(strike).map(|v| v * v * years);
            // Calls over the forward, and what they would be worth without a smile. At a
            // strike of zero, a call is worth the forward.
            let call = |strike: f64, deviation: T| {
                black(
                    OptionKind::Call,
                    T::from(1.0),
                    strike / forward,
                    deviation,
                    1.0.into(),
                )
            };
            let mut points = vec![(0.0, T::from(1.0))];
            for &strike in &strikes {
                points.push((strike, call(strike, variance(strike)?.sqrt())));
            }
            for (i, &(strike, value)) in points.iter().enumerate().skip(1) {
                let (last_strike, last_value) = points[i - 1];
                let plain = variance(strike)?.value().sqrt();
                let flat = |strike| {
                    if strike == 0.0 {
                        1.0
                    } else {
                        call(strike, plain.into()).value()
                    }
                };
                let (gap, usual) = if let Some(&(next_strike, next_value)) = points.get(i + 1) {
                    let share = (strike - last_strike) / (next_strike - last_strike);
                    let chord = last_value + (next_value - last_value) * share;
                    let line = flat(last_strike) + (flat(next_strike) - flat(last_strike)) * share;
                    (chord - value, line - flat(strike))
                } else {
                    (last_value - value, flat(last_strike) - flat(strike))
                };
                checks.push(Check {
                    place: Arbitrage {
                        kind: ArbitrageKind::Butterfly,
                        expiry,
                        strike,
                    },
                    gap,
                    usual,
                    rounding: ROUNDING,
                });
            }
            if strikes.is_empty() {
                strikes.push(forward);
            }
            if let Some(old) = &before {
                // The same place in the distribution of the price without its known part.
                let moved = |k: f64| (k - old.floor) / old.risky * risky + floor;
                let back = |k: f64| (k - floor) / risky * old.risky + old.floor;
                let mut all = strikes.clone();
                all.extend(old.strikes.iter().map(|&k| moved(k)).filter(|&k| k > 0.0));
                all.sort_by(f64::total_cmp);
                all.dedup_by(|a, b| (*a - *b).abs() <= ROUNDING * forward);
                for strike in all {
                    let same = back(strike);
                    if same <= 0.0 {
                        continue;
                    }
                    let deviation = old.slice.at(same)?;
                    let was = deviation * deviation * old.years;
                    let rest = [
                        rest_variance(risky.into(), floor.into(), strike.into(), variance(strike)?),
                        rest_variance(old.risky.into(), old.floor.into(), same.into(), was),
                    ];
                    // Too far from the forward to say anything.
                    let [Some(now), Some(was)] = rest else {
                        continue;
                    };
                    checks.push(Check {
                        place: Arbitrage {
                            kind: ArbitrageKind::Calendar,
                            expiry,
                            strike,
                        },
                        gap: now - was,
                        usual: was.value() * (years / old.years - 1.0),
                        rounding: ROUNDING * was.value(),
                    });
                }
            }
            before = Some(Smile {
                risky,
                floor,
                years,
                strikes,
                slice,
            });
        }
        Ok(checks)
    }
}
