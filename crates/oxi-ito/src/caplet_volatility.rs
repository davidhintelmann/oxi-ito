// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1:
// ql/termstructures/volatility/optionlet/strippedoptionletadapter.cpp,
// ql/cashflows/blackovernightindexedcouponpricer.cpp
// Copyright (C) 2007 Giorgio Facchinetti
// Copyright (C) 2007 Katiuscia Manzoni
// Copyright (C) 2015 Peter Caspers
// Copyright (C) 2020 Quaternion Risk Management Ltd

use std::sync::Arc;

use oxi_ito_time::{Date, DayCount};

use crate::bachelier;
use crate::black::{self, Slopes, black};
use crate::curve::additive;
use crate::error::finite;
use crate::sabr::Family;
use crate::swaption_volatility::Located;
use crate::{Error, OptionKind, Result, Sabr};
use oxi_ito_math::Real;

/// What a volatility of interest rates measures.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum VolatilityKind {
    /// Absolute moves of a rate, as in [Bachelier's formula](crate::bachelier_price): 0.008 is
    /// 80 basis points in a year. Rates can be negative.
    #[default]
    Normal,
    /// Relative moves of a rate, as in [Black's formula](crate::black_price): 0.2 is 20%.
    Lognormal {
        /// Added to rates and strikes, so that rates down to minus this number are possible. Zero
        /// for Black's formula as it is.
        shift: f64,
    },
}

impl VolatilityKind {
    pub(crate) fn check(self) -> Result<Self> {
        if let Self::Lognormal { shift } = self
            && !(shift >= 0.0 && shift.is_finite())
        {
            return Err(Error::invalid(format!(
                "the shift of a lognormal volatility must be zero or more, got {shift}"
            )));
        }
        Ok(self)
    }

    /// Forward and strike as Black's formula needs them. Below the lowest rate, options are
    /// certain to be exercised or not, as at that rate itself.
    fn shifted<T: Real>(shift: f64, forward: T, strike: f64) -> Result<(T, f64)> {
        let moved = forward + shift;
        if moved.value() <= 0.0 {
            return Err(Error::OutOfRange(format!(
                "a lognormal volatility with a shift of {shift} does not allow a forward rate of \
                 {}: use a larger shift or a normal volatility",
                forward.value()
            )));
        }
        Ok((moved, strike + shift))
    }

    /// Value of an option on a rate, without discounting.
    pub(crate) fn value<T: Real>(
        self,
        kind: OptionKind,
        forward: T,
        strike: f64,
        deviation: T,
    ) -> Result<T> {
        let one = T::from(1.0);
        if deviation.value() == 0.0 {
            // Known rates can be anything, whatever the kind.
            return Ok(bachelier::bachelier(kind, forward, strike, one * 0.0, one));
        }
        Ok(match self {
            Self::Normal => bachelier::bachelier(kind, forward, strike, deviation, one),
            Self::Lognormal { shift } => {
                let (moved, level) = Self::shifted(shift, forward, strike)?;
                if level <= 0.0 {
                    return Ok(bachelier::bachelier(kind, forward, strike, one * 0.0, one));
                }
                black(kind, moved, level, deviation, one)
            }
        })
    }

    pub(crate) fn slopes(
        self,
        kind: OptionKind,
        forward: f64,
        strike: f64,
        deviation: f64,
    ) -> Result<Slopes> {
        if let Self::Lognormal { shift } = self
            && deviation > 0.0
        {
            let (moved, level) = Self::shifted(shift, forward, strike)?;
            if level > 0.0 {
                return Ok(black::slopes(kind, moved, level, deviation, 1.0));
            }
            return Ok(bachelier::slopes(kind, forward, strike, 0.0, 1.0));
        }
        Ok(bachelier::slopes(kind, forward, strike, deviation, 1.0))
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Shape {
    Flat,
    Dates(Arc<[Date]>),
    /// Strikes for each date, with the place of the first among the quotes.
    Strikes(Arc<[(Date, Vec<f64>, usize)]>),
    Sabr(Arc<[Date]>, Family),
}

/// How uncertain an interest rate is, by the date on which it is fixed and by strike.
///
/// Each volatility belongs to the rate of one period, called a caplet, and not to a whole cap.
/// It is [normal](VolatilityKind::Normal) unless [`with_kind`](Self::with_kind) says otherwise.
/// Time runs from the market's date and is measured in ACT/365F unless
/// [`with_day_count`](Self::with_day_count) says otherwise.
///
/// Between dates and between strikes, volatility follows straight lines. It stays the same before
/// the first date, and below the lowest and above the highest strike.
///
/// # Overnight rates
///
/// The average of overnight rates becomes known bit by bit during its period. Volatilities are
/// those of the rate for the period before it begins, and dates are those of its first fixing.
/// From there on, the volatility falls to zero in a straight line until the last fixing. For a
/// period from $T_0$ to $T_1$ the variance up to its end is therefore
///
/// $$ \sigma^2 \left( T_0 + \frac{T_1 - T_0}{3} \right) $$
///
/// After [`with_whole_periods`](Self::with_whole_periods), it is $\sigma^2 T_1$ instead, and dates
/// are those of the last fixing.
///
/// ```
/// use oxi_ito::{CapletVolatility, Date, Market, TermIndex::Euribor6M};
///
/// let volatility = CapletVolatility::by_date(&[
///     (Date::new(2026, 9, 16)?, 0.0070),
///     (Date::new(2027, 9, 16)?, 0.0080),
/// ])?;
/// let market = Market::new(Date::new(2026, 3, 16)?).with_caplet_volatility(Euribor6M, volatility)?;
/// let between = market.caplet_volatility(Euribor6M, Date::new(2027, 3, 18)?, 0.02, 0.02)?;
/// assert!((between - 0.0075).abs() < 1e-5);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # References
///
/// A. Lyashenko and F. Mercurio, "Looking forward to backward-looking rates" (2019), for overnight
/// rates.
///
/// # QuantLib counterpart
///
/// `ConstantOptionletVolatility` and `StrippedOptionletAdapter`, which goes on in straight lines
/// beyond the first and last quotes. `SabrSmileSection` for a model at each date.
#[derive(Debug, Clone, PartialEq)]
pub struct CapletVolatility {
    shape: Shape,
    quotes: Arc<[f64]>,
    kind: VolatilityKind,
    day_count: DayCount,
    extrapolate: bool,
    whole_periods: bool,
}

/// A date, and volatilities by strike.
pub(crate) type DatedSmile = (Date, Vec<(f64, f64)>);

/// Shares of quotes that make up a volatility.
pub(crate) type Shares = Vec<(usize, f64)>;

pub(crate) fn check_quote(volatility: f64) -> Result<f64> {
    if volatility.is_finite() && volatility >= 0.0 {
        return Ok(volatility);
    }
    Err(Error::invalid(format!(
        "a volatility must be zero or more, got {volatility}"
    )))
}

/// The neighbours of `x` among increasing points, with their shares.
pub(crate) fn neighbours(x: f64, count: usize, at: impl Fn(usize) -> f64) -> [(usize, f64); 2] {
    let after = (0..count).take_while(|&i| at(i) <= x).count();
    if after == 0 {
        return [(0, 1.0), (0, 0.0)];
    }
    if after == count {
        return [(count - 1, 1.0), (count - 1, 0.0)];
    }
    let share = (x - at(after - 1)) / (at(after) - at(after - 1));
    [(after - 1, 1.0 - share), (after, share)]
}

impl CapletVolatility {
    fn build(shape: Shape, quotes: Vec<f64>) -> Result<Self> {
        for &quote in &quotes {
            check_quote(quote)?;
        }
        Ok(Self {
            shape,
            quotes: quotes.into(),
            kind: VolatilityKind::default(),
            day_count: DayCount::Actual365Fixed,
            extrapolate: false,
            whole_periods: false,
        })
    }

    /// One volatility for every date and strike.
    pub fn flat(volatility: f64) -> Result<Self> {
        Self::build(Shape::Flat, vec![volatility])
    }

    /// A volatility for each of several dates, at every strike.
    pub fn by_date(volatilities: &[(Date, f64)]) -> Result<Self> {
        crate::volatility::check_order(volatilities.iter().map(|v| v.0))?;
        let dates = volatilities.iter().map(|v| v.0).collect();
        let quotes = volatilities.iter().map(|v| v.1).collect();
        Self::build(Shape::Dates(dates), quotes)
    }

    /// Volatilities by strike for each of several dates. Each date can have its own strikes, which
    /// can be negative.
    pub fn by_strike(smiles: &[(Date, Vec<(f64, f64)>)]) -> Result<Self> {
        crate::volatility::check_order(smiles.iter().map(|s| s.0))?;
        let (mut rows, mut quotes) = (Vec::new(), Vec::new());
        for (date, smile) in smiles {
            let strikes: Vec<f64> = smile.iter().map(|p| p.0).collect();
            let finite = strikes.iter().all(|k| k.is_finite());
            if strikes.is_empty() || !finite || strikes.windows(2).any(|w| w[0] >= w[1]) {
                return Err(Error::invalid(format!(
                    "strikes must increase, got {strikes:?} for {date}"
                )));
            }
            rows.push((*date, strikes, quotes.len()));
            quotes.extend(smile.iter().map(|p| p.1));
        }
        Self::build(Shape::Strikes(rows.into()), quotes)
    }

    /// Volatilities that follow from a [`Sabr`] model for each of several dates.
    ///
    /// All models need the same beta, shift and method. Between dates, their other parameters
    /// follow straight lines. Volatilities then depend on the forward rate, and exact sensitivities
    /// to curves include that.
    ///
    /// The quotes are the parameters, and a last one, `SHIFT`, that is added to every volatility.
    pub fn by_sabr(models: &[(Date, Sabr)]) -> Result<Self> {
        crate::volatility::check_order(models.iter().map(|m| m.0))?;
        let (family, quotes) = Family::new(models.iter().map(|m| m.1))?;
        let dates = models.iter().map(|m| m.0).collect();
        let mut result = Self::build(Shape::Flat, Vec::new())?;
        (result.shape, result.quotes) = (Shape::Sabr(dates, family), quotes.into());
        Ok(result)
    }

    /// The SABR models by date, if [`by_sabr`](Self::by_sabr) gave them.
    pub fn sabr_models(&self) -> Vec<(Date, Sabr)> {
        match &self.shape {
            Shape::Sabr(dates, family) => {
                let models = family.models(&self.quotes);
                dates.iter().copied().zip(models).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Says what the volatilities measure. The shift of lognormal ones must be that of SABR models,
    /// if there are any.
    pub fn with_kind(mut self, kind: VolatilityKind) -> Result<Self> {
        if let Shape::Sabr(_, family) = &self.shape {
            family.check_kind(kind)?;
        }
        self.kind = kind.check()?;
        Ok(self)
    }

    /// Measures time with another day count.
    pub fn with_day_count(mut self, day_count: DayCount) -> Result<Self> {
        self.day_count = additive(day_count)?;
        Ok(self)
    }

    /// Allows dates after the last one given, at its volatilities.
    pub fn with_extrapolation(mut self) -> Self {
        self.extrapolate = true;
        self
    }

    /// Takes volatilities of averaged overnight rates as constant until the last fixing of each
    /// period. Rates known from the start of their period, such as EURIBOR, are not affected.
    pub fn with_whole_periods(mut self) -> Self {
        self.whole_periods = true;
        self
    }

    /// Replaces every quote, in the order of [`quotes`](Self::quotes).
    pub fn with_quotes(mut self, quotes: &[f64]) -> Result<Self> {
        if quotes.len() != self.quotes.len() {
            return Err(Error::invalid(format!(
                "expected {} volatility quotes, got {}",
                self.quotes.len(),
                quotes.len()
            )));
        }
        if let Shape::Sabr(_, family) = &self.shape {
            family.check(quotes)?;
        } else {
            for &quote in quotes {
                check_quote(quote)?;
            }
        }
        self.quotes = quotes.into();
        Ok(self)
    }

    /// Adds the same amount to every volatility.
    pub fn with_shift(self, shift: f64) -> Result<Self> {
        finite("volatility shift", shift)?;
        let mut quotes = self.quotes.to_vec();
        let count = quotes.len();
        // SABR models have a quote for this.
        let first = match self.shape {
            Shape::Sabr(..) => count - 1,
            _ => 0,
        };
        for quote in &mut quotes[first..] {
            *quote += shift;
        }
        self.with_quotes(&quotes)
    }

    /// What the volatilities measure.
    pub fn kind(&self) -> VolatilityKind {
        self.kind
    }

    /// Day count that turns dates into times.
    pub fn day_count(&self) -> DayCount {
        self.day_count
    }

    /// The volatilities given, with a label for each: `VOL` for a single one, or the date,
    /// followed by the strike if there are any. For SABR models see [`by_sabr`](Self::by_sabr).
    pub fn quotes(&self) -> Vec<(String, f64)> {
        let labels: Vec<String> = match &self.shape {
            Shape::Flat => vec!["VOL".to_owned()],
            Shape::Dates(dates) => dates.iter().map(Date::to_string).collect(),
            Shape::Sabr(dates, _) => Family::labels(dates.iter().map(Date::to_string)),
            Shape::Strikes(rows) => {
                let one = |r: &(Date, Vec<f64>, usize)| {
                    let date = r.0;
                    r.1.iter()
                        .map(|k| format!("{date} {k}"))
                        .collect::<Vec<_>>()
                };
                rows.iter().flat_map(one).collect()
            }
        };
        labels
            .into_iter()
            .zip(self.quotes.iter().copied())
            .collect()
    }

    pub(crate) fn check_from(&self, as_of: Date) -> Result<()> {
        match self.date(0) {
            Some(first) if first <= as_of => Err(Error::invalid(format!(
                "volatilities need dates after {as_of}, got {first}"
            ))),
            _ => Ok(()),
        }
    }

    fn date(&self, i: usize) -> Option<Date> {
        match &self.shape {
            Shape::Flat => None,
            Shape::Dates(dates) | Shape::Sabr(dates, _) => dates.get(i).copied(),
            Shape::Strikes(rows) => rows.get(i).map(|r| r.0),
        }
    }

    fn years(&self, from: Date, to: Date) -> f64 {
        self.day_count.year_fraction(from, to)
    }

    /// Whether volatilities depend on the forward rate.
    pub(crate) fn needs_forward(&self) -> bool {
        matches!(self.shape, Shape::Sabr(..))
    }

    /// The volatility of a rate. `forward` only matters for SABR models.
    pub(crate) fn locate(
        &self,
        as_of: Date,
        date: Date,
        strike: f64,
        forward: f64,
    ) -> Result<Located> {
        let shares = self.shares(as_of, date, strike)?;
        if let Shape::Sabr(_, family) = &self.shape {
            let at = (forward, strike, self.years(as_of, date).max(0.0));
            return family.locate(&self.quotes, self.kind, &shares, at);
        }
        Ok(Located {
            level: shares.iter().map(|&(i, s)| self.quotes[i] * s).sum(),
            shares,
            ..Located::default()
        })
    }

    /// Smiles by strike for each date, if volatilities were given in that form.
    pub(crate) fn smiles(&self) -> Option<Vec<DatedSmile>> {
        let Shape::Strikes(rows) = &self.shape else {
            return None;
        };
        let one = |(date, strikes, first): &(Date, Vec<f64>, usize)| {
            let quotes = self.quotes[*first..].iter().copied();
            (*date, strikes.iter().copied().zip(quotes).collect())
        };
        Some(rows.iter().map(one).collect())
    }

    /// Whether dates are those of the last fixings of averaged overnight rates.
    pub(crate) fn has_whole_periods(&self) -> bool {
        self.whole_periods
    }

    /// The same rules for dates, kind and time as another surface.
    pub(crate) fn like(mut self, other: &Self) -> Result<Self> {
        (self.day_count, self.extrapolate) = (other.day_count, other.extrapolate);
        self.whole_periods = other.whole_periods;
        self.with_kind(other.kind)
    }

    /// Which quotes, or SABR models, make up the volatility of a rate, and how much each counts.
    fn shares(&self, as_of: Date, date: Date, strike: f64) -> Result<Shares> {
        let count = match &self.shape {
            Shape::Flat => return Ok(vec![(0, 1.0)]),
            Shape::Dates(dates) | Shape::Sabr(dates, _) => dates.len(),
            Shape::Strikes(rows) => rows.len(),
        };
        if let Some(last) = self.date(count - 1)
            && date > last
            && !self.extrapolate
        {
            return Err(Error::OutOfRange(format!(
                "{date} is after the last volatility, on {last}"
            )));
        }
        // Dates that have the same time by some day counts never divide by zero, because
        // neighbours enclose the date strictly.
        let time = |i| self.date(i).map_or(0.0, |d| self.years(as_of, d));
        let mut shares = Vec::with_capacity(4);
        for (row, share) in neighbours(self.years(as_of, date), count, time) {
            let Shape::Strikes(rows) = &self.shape else {
                shares.push((row, share));
                continue;
            };
            let (_, strikes, first) = &rows[row];
            for (column, part) in neighbours(strike, strikes.len(), |i| strikes[i]) {
                shares.push((first + column, share * part));
            }
        }
        shares.retain(|s| s.1 != 0.0);
        Ok(shares)
    }

    pub(crate) fn len(&self) -> usize {
        self.quotes.len()
    }

    /// The date by which to look up the volatility of a rate, and the time over which it acts.
    /// `first` and `last` are the first and last fixings of the rate.
    pub(crate) fn exposure(&self, as_of: Date, first: Date, last: Date) -> (Date, f64) {
        let (start, end) = (self.years(as_of, first), self.years(as_of, last));
        if self.whole_periods || last <= first {
            return (last, end);
        }
        let known = start.max(0.0);
        let rest = end - known;
        let falling = if end > start {
            rest * (rest / (end - start)).powi(2) / 3.0
        } else {
            0.0
        };
        (first.max(as_of), known + falling)
    }
}
