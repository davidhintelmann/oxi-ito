// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! What a curve is built from, without the quotes themselves.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use oxi_ito_math::Interpolation;
use oxi_ito_time::{DayCount, Tenor, TimeUnit};

use crate::error::finite;
use crate::swap::check_days;
use crate::{Error, OvernightAccrual, OvernightIndex, RateIndex, Result, TermIndex};

/// An instrument whose quote helps define a curve.
///
/// | Written as | Instrument | Quoted as |
/// |---|---|---|
/// | `ON`, `TN` | Deposit for one business day, from today or the next one | Rate |
/// | `DEP-3M` | Deposit from the spot date | Rate |
/// | `FRA-1X4` | Forward rate agreement, starting and ending that many months after spot | Rate |
/// | `FUT-2026-06` | Three-month future starting on the third Wednesday of that month | Price, such as 97.95 |
/// | `10Y` | Swap from the spot date | Rate |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CurveInput {
    /// Deposit from today to the next business day.
    Overnight,
    /// Deposit from the next business day to the one after.
    TomorrowNext,
    /// Deposit starting spot.
    Deposit(Tenor),
    /// Forward rate agreement on a term rate.
    Fra {
        /// Months from spot to the start of the loan.
        start: u32,
        /// Months from spot to the end of the loan.
        end: u32,
    },
    /// Three-month interest rate future.
    Future {
        /// Year in which the three months start.
        year: i32,
        /// Month in which they start, from 1 to 12.
        month: u32,
    },
    /// Swap starting spot, on the curve's own index.
    Swap(Tenor),
}

impl fmt::Display for CurveInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overnight => f.write_str("ON"),
            Self::TomorrowNext => f.write_str("TN"),
            Self::Deposit(tenor) => write!(f, "DEP-{tenor}"),
            Self::Fra { start, end } => write!(f, "FRA-{start}X{end}"),
            Self::Future { year, month } => write!(f, "FUT-{year:04}-{month:02}"),
            Self::Swap(tenor) => write!(f, "{tenor}"),
        }
    }
}

impl FromStr for CurveInput {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let upper = text.to_ascii_uppercase();
        let bad = |hint: &str| Error::invalid(format!("cannot read quote {text:?}; {hint}"));
        if upper == "ON" {
            return Ok(Self::Overnight);
        }
        if upper == "TN" {
            return Ok(Self::TomorrowNext);
        }
        if let Some(tenor) = upper.strip_prefix("DEP-") {
            return Ok(Self::Deposit(tenor.parse()?));
        }
        if let Some(months) = upper.strip_prefix("FRA-") {
            let both = months.split_once('X');
            let read = both.and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
            let (start, end) = read.ok_or_else(|| bad("write months as in FRA-1X4"))?;
            return Ok(Self::Fra { start, end });
        }
        if let Some(date) = upper.strip_prefix("FUT-") {
            let both = date.split_once('-');
            let read = both.and_then(|(y, m)| Some((y.parse().ok()?, m.parse().ok()?)));
            let (year, month) = read.ok_or_else(|| bad("write the start as in FUT-2026-06"))?;
            return Ok(Self::Future { year, month });
        }
        Ok(Self::Swap(text.parse()?))
    }
}

/// Choices that every kind of curve has.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Common {
    pub(crate) inputs: Vec<CurveInput>,
    /// Convexity adjustment of each input.
    pub(crate) convexity: Vec<f64>,
    pub(crate) interpolation: Interpolation,
    pub(crate) discount_curve: Option<String>,
}

impl Common {
    fn new(index: RateIndex, inputs: Vec<CurveInput>) -> Result<Self> {
        if inputs.is_empty() {
            return Err(Error::invalid("a curve needs at least one quote"));
        }
        let mut seen = BTreeSet::new();
        for &input in &inputs {
            check_input(index, input)?;
            let label = input.to_string();
            if !seen.insert(label.clone()) {
                return Err(Error::invalid(format!("quote {label:?} appears twice")));
            }
        }
        Ok(Self {
            convexity: vec![0.0; inputs.len()],
            inputs,
            interpolation: Interpolation::default(),
            discount_curve: None,
        })
    }

    fn set_convexity(&mut self, input: CurveInput, adjustment: f64) -> Result<()> {
        finite("convexity adjustment", adjustment)?;
        if !matches!(input, CurveInput::Future { .. }) {
            return Err(Error::invalid(format!(
                "only futures take a convexity adjustment, not {input}"
            )));
        }
        let place = self.inputs.iter().position(|&i| i == input);
        let place =
            place.ok_or_else(|| Error::invalid(format!("the curve has no {input} quote")))?;
        self.convexity[place] = adjustment;
        Ok(())
    }
}

/// Refuses inputs that do not exist for an index.
pub(crate) fn check_input(index: RateIndex, input: CurveInput) -> Result<()> {
    let positive = |t: Tenor| t.count() > 0;
    match (input, index) {
        (CurveInput::Swap(t), _) if t.unit() == TimeUnit::Days || !positive(t) => {
            Err(Error::invalid(format!(
                "{t} is not a swap tenor; use weeks, months or years"
            )))
        }
        (CurveInput::Swap(t), RateIndex::Term(i)) if !holds_whole_periods(t, i) => Err(
            Error::invalid(format!("a {t} swap does not hold whole periods of {i}")),
        ),
        (CurveInput::Deposit(t), _) if !positive(t) => {
            Err(Error::invalid(format!("a deposit cannot last {t}")))
        }
        (CurveInput::Fra { .. }, RateIndex::Overnight(i)) => Err(Error::Unsupported(format!(
            "{input}: forward rate agreements need a term rate, not {i}"
        ))),
        (CurveInput::Fra { start, end }, RateIndex::Term(i)) => {
            let months = months(i.tenor());
            if months.is_some_and(|m| i64::from(end) - i64::from(start) == m) && end <= 600 {
                return Ok(());
            }
            Err(Error::invalid(format!(
                "{input} does not last {}, the tenor of {i}",
                i.tenor()
            )))
        }
        (CurveInput::Future { .. }, RateIndex::Term(i)) if i != TermIndex::Euribor3M => {
            Err(Error::Unsupported(format!(
                "{input}: futures on {i} are not supported, only on EURIBOR-3M and overnight rates"
            )))
        }
        (CurveInput::Future { month, .. }, _) if !(1..=12).contains(&month) => Err(Error::invalid(
            format!("{input}: the month must be from 1 to 12"),
        )),
        _ => Ok(()),
    }
}

/// A tenor in months, if it is a whole number of them.
fn months(tenor: Tenor) -> Option<i64> {
    match tenor.unit() {
        TimeUnit::Months => Some(tenor.count().into()),
        TimeUnit::Years => Some(i64::from(tenor.count()) * 12),
        _ => None,
    }
}

fn holds_whole_periods(swap: Tenor, index: TermIndex) -> bool {
    match (months(swap), months(index.tenor())) {
        (Some(length), Some(step)) => length % step == 0,
        // Weekly steps never divide months evenly, so they are left to the user.
        (_, None) => true,
        (None, Some(_)) => false,
    }
}

/// Builder methods shared by the two kinds of curve.
macro_rules! common_settings {
    () => {
        /// Sets how discount factors are filled in between quoted dates.
        pub fn with_interpolation(mut self, interpolation: Interpolation) -> Self {
            self.common.interpolation = interpolation;
            self
        }

        /// Discounts the quoted swaps on another curve of the market. By default
        /// the curve discounts its own swaps.
        pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
            self.common.discount_curve = Some(name.into());
            self
        }

        /// Sets the convexity adjustment of a future: how far its rate, which is
        /// 100 less the price, lies above the forward rate. 0.0001 is one basis
        /// point. Zero by default.
        pub fn with_convexity(mut self, input: CurveInput, adjustment: f64) -> Result<Self> {
            self.common.set_convexity(input, adjustment)?;
            Ok(self)
        }

        /// The instruments, in quote order.
        pub fn inputs(&self) -> &[CurveInput] {
            &self.common.inputs
        }
    };
}

/// Describes the curve of an overnight index.
#[derive(Debug, Clone, PartialEq)]
pub struct OisCurve {
    index: OvernightIndex,
    pub(crate) common: Common,
    pub(crate) payment_lag: i32,
    pub(crate) step: Tenor,
    pub(crate) accrual: OvernightAccrual,
}

impl OisCurve {
    /// A curve for `index` from the given instruments, in any order.
    pub fn new(index: OvernightIndex, inputs: Vec<CurveInput>) -> Result<Self> {
        Ok(Self {
            index,
            common: Common::new(index.into(), inputs)?,
            payment_lag: 0,
            step: Tenor::new(1, TimeUnit::Years),
            accrual: OvernightAccrual::default(),
        })
    }

    /// Sets the payment lag of the quoted swaps, in business days.
    pub fn with_payment_lag(mut self, days: i32) -> Result<Self> {
        self.payment_lag = check_days("payment lag", days)?;
        Ok(self)
    }

    /// Sets the time between payments of the quoted swaps; yearly by default.
    pub fn with_step(mut self, step: Tenor) -> Self {
        self.step = step;
        self
    }

    /// Sets how the quoted swaps observe and average overnight rates.
    pub fn with_accrual(mut self, accrual: OvernightAccrual) -> Self {
        self.accrual = accrual;
        self
    }

    common_settings!();

    /// The index the curve forecasts.
    pub fn index(&self) -> OvernightIndex {
        self.index
    }
}

/// Describes the curve of a term index such as EURIBOR.
///
/// ```
/// use oxi_ito::{Date, Market, OvernightIndex, TermCurve, TermIndex};
///
/// let today = Date::new(2026, 3, 16)?;
/// let inputs = ["DEP-6M", "FRA-1X7", "2Y", "10Y"];
/// let inputs = inputs.iter().map(|i| i.parse()).collect::<Result<_, _>>()?;
/// let spec = TermCurve::new(TermIndex::Euribor6M, inputs)?.with_discount_curve("ESTR");
///
/// let market = Market::new(today)
///     .with_ois_curve(OvernightIndex::Estr, &[("1Y", 0.0201), ("10Y", 0.0256)])?
///     .with_quoted_curve("EURIBOR-6M", spec, vec![0.0213, 0.0214, 0.0223, 0.0271])?;
/// assert!(market.curve("EURIBOR-6M")?.discount(Date::new(2030, 1, 2)?)? < 1.0);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct TermCurve {
    index: TermIndex,
    pub(crate) common: Common,
    pub(crate) fixed_step: Tenor,
    pub(crate) fixed_day_count: DayCount,
}

impl TermCurve {
    /// A curve for `index` from the given instruments, in any order.
    pub fn new(index: TermIndex, inputs: Vec<CurveInput>) -> Result<Self> {
        Ok(Self {
            index,
            common: Common::new(index.into(), inputs)?,
            fixed_step: Tenor::new(1, TimeUnit::Years),
            fixed_day_count: DayCount::Thirty360,
        })
    }

    /// Sets the time between fixed payments of the quoted swaps; yearly by
    /// default.
    pub fn with_fixed_step(mut self, step: Tenor) -> Self {
        self.fixed_step = step;
        self
    }

    /// Sets the day count of the quoted swaps' fixed legs; 30/360 by default.
    pub fn with_fixed_day_count(mut self, day_count: DayCount) -> Self {
        self.fixed_day_count = day_count;
        self
    }

    common_settings!();

    /// The index the curve forecasts.
    pub fn index(&self) -> TermIndex {
        self.index
    }
}

/// Describes any curve built from quotes.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum CurveSpec {
    /// The curve of an overnight index.
    Ois(OisCurve),
    /// The curve of a term index.
    Term(TermCurve),
}

impl CurveSpec {
    pub(crate) fn common(&self) -> &Common {
        match self {
            Self::Ois(c) => &c.common,
            Self::Term(c) => &c.common,
        }
    }

    pub(crate) fn index(&self) -> RateIndex {
        match self {
            Self::Ois(c) => c.index.into(),
            Self::Term(c) => c.index.into(),
        }
    }
}

impl From<OisCurve> for CurveSpec {
    fn from(curve: OisCurve) -> Self {
        Self::Ois(curve)
    }
}

impl From<TermCurve> for CurveSpec {
    fn from(curve: TermCurve) -> Self {
        Self::Term(curve)
    }
}
