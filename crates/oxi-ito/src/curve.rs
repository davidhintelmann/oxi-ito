// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. Behaviour follows QuantLib's FlatForward and
// InterpolatedDiscountCurve<LogLinear>.

use oxi_ito_math::{exp, ln};
use std::fmt;
use std::sync::Arc;

use oxi_ito_math::{Interpolation, Nodes, Real};
use oxi_ito_time::{Date, DayCount};

use crate::error::finite;
use crate::{Error, Result};

/// A discount curve supplied by the user.
pub trait CustomCurve: Send + Sync + fmt::Debug {
    /// Discount factor `time` years after the reference date.
    fn discount(&self, time: f64) -> Result<f64>;
}

#[derive(Debug, Clone)]
enum Shape {
    Flat(f64),
    Nodes(Arc<Nodes<f64>>),
    Custom(Arc<dyn CustomCurve>),
}

/// Rejects day counts whose times do not add up from one date to the next.
pub(crate) fn additive(day_count: DayCount) -> Result<DayCount> {
    match day_count {
        DayCount::ActualActualIsma => Err(Error::invalid(format!(
            "{day_count} needs coupon periods, so it cannot measure time on a curve"
        ))),
        _ => Ok(day_count),
    }
}

/// Discount factors as a function of date.
///
/// ```
/// use oxi_ito::{Date, DayCount, DiscountCurve};
///
/// let start = Date::new(2026, 1, 5)?;
/// let curve = DiscountCurve::flat(start, 0.03, DayCount::Actual365Fixed)?;
/// let one_year = curve.discount(start.add_days(365)?)?;
/// assert!((one_year - (-0.03f64).exp()).abs() < 1e-15);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct DiscountCurve {
    reference: Date,
    day_count: DayCount,
    shape: Shape,
    extrapolate: bool,
}

impl DiscountCurve {
    fn build(reference: Date, day_count: DayCount, shape: Shape) -> Self {
        Self {
            reference,
            day_count,
            shape,
            extrapolate: false,
        }
    }

    /// One continuously compounded rate for every maturity.
    pub fn flat(reference: Date, rate: f64, day_count: DayCount) -> Result<Self> {
        let day_count = additive(day_count)?;
        let shape = Shape::Flat(finite("rate", rate)?);
        Ok(Self::build(reference, day_count, shape))
    }

    /// Discount factors on given dates, with constant forward rates in between.
    /// The first node sets the reference date and must have a discount factor
    /// of 1.
    pub fn from_nodes(nodes: &[(Date, f64)], day_count: DayCount) -> Result<Self> {
        let Some(&(reference, first)) = nodes.first() else {
            return Err(Error::invalid("a curve needs nodes"));
        };
        if first != 1.0 {
            return Err(Error::invalid("the first discount factor must be 1"));
        }
        let day_count = additive(day_count)?;
        let time = |d: Date| day_count.year_fraction(reference, d);
        let times = nodes.iter().map(|&(d, _)| time(d)).collect();
        let values: Vec<f64> = nodes.iter().map(|n| n.1).collect();
        let curve =
            Nodes::new(Interpolation::FlatForward, times, &values).map_err(Error::invalid)?;
        Ok(Self::from_interpolation(reference, day_count, curve))
    }

    /// Changes how a curve made by [`from_nodes`](Self::from_nodes) fills in
    /// discount factors between nodes.
    pub fn with_interpolation(mut self, interpolation: Interpolation) -> Result<Self> {
        let Shape::Nodes(old) = &self.shape else {
            return Err(Error::invalid("only curves with nodes can be interpolated"));
        };
        let (times, logs) = (old.times().to_vec(), old.logs().to_vec());
        let new = Nodes::from_logs(interpolation, times, logs).map_err(Error::invalid)?;
        self.shape = Shape::Nodes(Arc::new(new));
        Ok(self)
    }

    pub(crate) fn from_interpolation(
        reference: Date,
        day_count: DayCount,
        curve: Nodes<f64>,
    ) -> Self {
        Self::build(reference, day_count, Shape::Nodes(Arc::new(curve)))
    }

    /// A curve computed by user code.
    pub fn custom(reference: Date, day_count: DayCount, curve: Arc<dyn CustomCurve>) -> Self {
        Self::build(reference, day_count, Shape::Custom(curve))
    }

    /// Allows dates after the last node, continuing the forward rate there.
    pub fn with_extrapolation(mut self) -> Self {
        self.extrapolate = true;
        self
    }

    /// Date on which the discount factor is 1.
    pub fn reference(&self) -> Date {
        self.reference
    }

    /// The nodes of a solved curve.
    pub(crate) fn nodes(&self) -> Option<&Nodes<f64>> {
        match &self.shape {
            Shape::Nodes(nodes) => Some(nodes),
            _ => None,
        }
    }

    /// Day count that turns dates into curve times.
    pub fn day_count(&self) -> DayCount {
        self.day_count
    }

    /// Years from the reference date.
    pub fn time(&self, date: Date) -> f64 {
        self.day_count.year_fraction(self.reference, date)
    }

    /// Discount factor for a date.
    pub fn discount(&self, date: Date) -> Result<f64> {
        self.discount_at(self.time(date))
    }

    /// Discount factor for a time in years.
    pub fn discount_at(&self, time: f64) -> Result<f64> {
        match &self.shape {
            Shape::Flat(rate) => {
                check_time(time, f64::INFINITY)?;
                Ok(exp(-rate * time))
            }
            Shape::Nodes(curve) => {
                check_time(time, last_time(curve, self.extrapolate))?;
                Ok(curve.value(time))
            }
            Shape::Custom(curve) => {
                check_time(time, f64::INFINITY)?;
                let df = curve.discount(time)?;
                if df > 0.0 && df.is_finite() {
                    Ok(df)
                } else {
                    Err(Error::invalid(format!(
                        "custom curve returned {df} at time {time}; discount factors must be positive"
                    )))
                }
            }
        }
    }

    /// Continuously compounded zero rate for a date after the reference date.
    pub fn zero_rate(&self, date: Date) -> Result<f64> {
        let t = self.time(date);
        if t <= 0.0 {
            return Err(Error::OutOfRange(format!(
                "zero rate needs a date after {}, got {date}",
                self.reference
            )));
        }
        Ok(-ln(self.discount_at(t)?) / t)
    }
}

fn last_time<T: Real>(curve: &Nodes<T>, extrapolate: bool) -> f64 {
    if extrapolate {
        f64::INFINITY
    } else {
        curve.times().last().copied().unwrap_or(0.0)
    }
}

#[inline]
fn check_time(time: f64, last: f64) -> Result<()> {
    if time >= 0.0 && time <= last {
        return Ok(());
    }
    Err(Error::OutOfRange(format!(
        "time {time} is outside the curve's range 0 to {last}"
    )))
}

/// A curve as pricing code sees it, in whichever number type is needed.
pub(crate) enum View<'a, T> {
    /// A curve treated as constant.
    Constant(&'a DiscountCurve),
    /// Nodes that may carry derivatives.
    Nodes(&'a Nodes<T>),
}

impl<T: Real> View<'_, T> {
    #[inline(always)]
    pub(crate) fn discount(&self, time: f64) -> Result<T> {
        match self {
            Self::Constant(curve) => curve.discount_at(time).map(T::from),
            Self::Nodes(curve) => {
                check_time(time, last_time(curve, false))?;
                Ok(curve.value(time))
            }
        }
    }
}
