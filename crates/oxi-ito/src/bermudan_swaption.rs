// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. Behaviour follows QuantLib's Swaption with a BermudanExercise.

use oxi_ito_time::Date;

use crate::bermudan::check_dates;
use crate::swap::check_days;
use crate::{Error, RateSwap, Result, Swaption};

/// An option to enter a swap on one of several dates.
///
/// Whoever exercises it enters the rest of the swap: all periods that start on that date or later.
/// The dates are usually some days before each period starts.
///
/// It is valued by a model such as [`HullWhite`](crate::HullWhite), because volatilities of single
/// swaptions do not say how swap rates move together. Fit the model to the
/// [`europeans`](Self::europeans), the options that can be exercised on only one of the dates.
///
/// ```
/// use oxi_ito::{BermudanSwaption, Date, HullWhite, HullWhiteCalibration, Market};
/// use oxi_ito::{OvernightIndex::Estr, OvernightSwap, SwaptionVolatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_ois_curve(Estr, &[("1Y", 0.0201), ("20Y", 0.0262)])?
///     .with_swaption_volatility(Estr, SwaptionVolatility::flat(0.0075)?)?;
///
/// // The right to pay 2.5% until 2036, from March 2027 or any year after that.
/// let swap = OvernightSwap::starting(Estr, Date::new(2027, 3, 18)?, "9Y".parse()?)?
///     .with_fixed_rate(0.025)?
///     .with_notional(1e6)?;
/// let bermudan = BermudanSwaption::before_each_period(swap, 2)?;
///
/// let fit = HullWhiteCalibration::new(bermudan.europeans().iter().cloned())
///     .with_reversion(0.03)?
///     .with_volatility_by_expiry()
///     .fit(&market)?;
/// let value = fit.model().price(&bermudan, &market)?;
/// for european in bermudan.europeans() {
///     assert!(value.npv > european.price(&market)?.npv);
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct BermudanSwaption {
    swap: RateSwap,
    /// One option for each date, in order.
    europeans: Vec<Swaption>,
}

impl BermudanSwaption {
    /// An option on `swap` that can be exercised on any of the dates, whose order does not matter.
    ///
    /// Each date needs a later period that starts on both legs. The swap's notional is that of the
    /// option. A negative one means that the option was sold; it does not exchange the legs.
    pub fn new(swap: impl Into<RateSwap>, exercise_dates: &[Date]) -> Result<Self> {
        let swap = swap.into();
        let (dates, _) = check_dates(exercise_dates)?;
        let starts = swap.starts();
        let one = |date: Date| {
            let after = starts.partition_point(|start| *start < date);
            let start = starts.get(after).ok_or_else(|| {
                Error::invalid(format!(
                    "no period of the swap starts on {date} or later, so the option cannot be \
                     exercised then"
                ))
            })?;
            Swaption::new(swap.clone().from(*start)?, date)
        };
        let europeans = dates.into_iter().map(one).collect::<Result<_>>()?;
        Ok(Self { swap, europeans })
    }

    /// An option that can be exercised some business days before each period starts, on the
    /// calendar of the index.
    ///
    /// If one leg pays more often than the other, these are the dates on which both start a
    /// period.
    pub fn before_each_period(swap: impl Into<RateSwap>, days: i32) -> Result<Self> {
        let swap = swap.into();
        let (calendar, days) = (swap.index().calendar(), check_days("notice", days)?);
        let starts = swap.starts().into_iter();
        let dates: Vec<Date> = starts
            .map(|start| calendar.add_business_days(start, -days))
            .collect::<std::result::Result<_, _>>()?;
        Self::new(swap, &dates)
    }

    /// The whole swap, as if it were entered on the first date.
    pub fn swap(&self) -> &RateSwap {
        &self.swap
    }

    /// Dates on which it can be exercised, in order.
    pub fn exercise_dates(&self) -> Vec<Date> {
        self.europeans.iter().map(Swaption::expiry).collect()
    }

    /// The options that can be exercised on only one of the dates, in order. Each is on the rest of
    /// the swap from then on, so all end on the same day.
    pub fn europeans(&self) -> &[Swaption] {
        &self.europeans
    }
}
