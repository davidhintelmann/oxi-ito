// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. Behaviour follows QuantLib's BlackConstantVol and
// BlackVarianceCurve.

use std::sync::Arc;

use oxi_ito_time::{Date, DayCount};

use crate::curve::additive;
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq)]
enum Shape {
    Flat(f64),
    Term(Arc<[(Date, f64)]>),
}

/// How uncertain the price of an underlying is, up to each expiry.
///
/// Volatilities are per square root of a year: 0.2 is 20%. Time runs from the
/// market's date and is measured in ACT/365F unless
/// [`with_day_count`](Self::with_day_count) says otherwise.
///
/// ```
/// use oxi_ito::{Date, Market, Volatility};
///
/// let market = Market::new(Date::new(2026, 3, 16)?).with_volatility(
///     "ACME",
///     Volatility::by_expiry(&[(Date::new(2026, 6, 19)?, 0.31), (Date::new(2027, 3, 19)?, 0.27)])?,
/// )?;
/// let between = market.volatility("ACME", Date::new(2026, 12, 18)?)?;
/// assert!(between > 0.27 && between < 0.31);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Volatility {
    shape: Shape,
    day_count: DayCount,
    extrapolate: bool,
}

fn check(volatility: f64) -> Result<f64> {
    if volatility >= 0.0 && volatility.is_finite() {
        Ok(volatility)
    } else {
        Err(Error::invalid(format!(
            "a volatility must be zero or more, got {volatility}"
        )))
    }
}

impl Volatility {
    fn build(shape: Shape) -> Self {
        Self {
            shape,
            day_count: DayCount::Actual365Fixed,
            extrapolate: false,
        }
    }

    /// One volatility for every expiry.
    pub fn flat(volatility: f64) -> Result<Self> {
        Ok(Self::build(Shape::Flat(check(volatility)?)))
    }

    /// A volatility for each of several expiries.
    ///
    /// Total variance, $\sigma^2 T$, is linear in time between them. The first
    /// volatility also applies to earlier expiries.
    pub fn by_expiry(volatilities: &[(Date, f64)]) -> Result<Self> {
        if volatilities.is_empty() {
            return Err(Error::invalid("give a volatility for at least one expiry"));
        }
        for &(_, volatility) in volatilities {
            check(volatility)?;
        }
        if let Some(pair) = volatilities.windows(2).find(|w| w[0].0 >= w[1].0) {
            return Err(Error::invalid(format!(
                "expiries must increase, but {} comes before {}",
                pair[0].0, pair[1].0
            )));
        }
        Ok(Self::build(Shape::Term(volatilities.into())))
    }

    /// Measures time with another day count.
    pub fn with_day_count(mut self, day_count: DayCount) -> Result<Self> {
        self.day_count = additive(day_count)?;
        Ok(self)
    }

    /// Allows expiries after the last one given, at its volatility.
    pub fn with_extrapolation(mut self) -> Self {
        self.extrapolate = true;
        self
    }

    /// Day count that turns expiries into times.
    pub fn day_count(&self) -> DayCount {
        self.day_count
    }

    pub(crate) fn years(&self, as_of: Date, expiry: Date) -> f64 {
        self.day_count.year_fraction(as_of, expiry)
    }

    /// Rejects expiries in the past and variance that falls over time, which
    /// would allow a riskless profit.
    pub(crate) fn check_from(&self, as_of: Date) -> Result<()> {
        let Shape::Term(nodes) = &self.shape else {
            return Ok(());
        };
        if nodes[0].0 <= as_of {
            return Err(Error::invalid(format!(
                "volatilities need expiries after {as_of}, got {}",
                nodes[0].0
            )));
        }
        let variance = |&(date, v): &(Date, f64)| v * v * self.years(as_of, date);
        // Equal variances may differ by rounding.
        let falls = |w: &&[(Date, f64)]| variance(&w[1]) < variance(&w[0]) * (1.0 - 1e-12);
        if let Some(pair) = nodes.windows(2).find(falls) {
            return Err(Error::invalid(format!(
                "total variance falls between {} and {}, which allows arbitrage",
                pair[0].0, pair[1].0
            )));
        }
        Ok(())
    }

    /// Volatility up to an expiry on or after `as_of`.
    pub(crate) fn at(&self, as_of: Date, expiry: Date) -> Result<f64> {
        let nodes = match &self.shape {
            Shape::Flat(volatility) => return Ok(*volatility),
            Shape::Term(nodes) => nodes,
        };
        let after = nodes.partition_point(|n| n.0 < expiry);
        if after == nodes.len() {
            let (last, volatility) = nodes[after - 1];
            return if self.extrapolate {
                Ok(volatility)
            } else {
                Err(Error::OutOfRange(format!(
                    "expiry {expiry} is after the last volatility, on {last}"
                )))
            };
        }
        if after == 0 || nodes[after].0 == expiry {
            return Ok(nodes[after].1);
        }
        let [(t0, w0), (t1, w1)] = [nodes[after - 1], nodes[after]].map(|(date, v)| {
            let t = self.years(as_of, date);
            (t, v * v * t)
        });
        let t = self.years(as_of, expiry);
        // Some day counts give two dates the same time.
        if t1 <= t0 {
            return Ok(nodes[after].1);
        }
        Ok(((w0 + (w1 - w0) * (t - t0) / (t1 - t0)) / t).sqrt())
    }
}
