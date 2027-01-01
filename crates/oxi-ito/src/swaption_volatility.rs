// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1:
// ql/termstructures/volatility/swaption/swaptionvolmatrix.cpp,
// ql/termstructures/volatility/swaption/swaptionvolstructure.cpp,
// ql/termstructures/volatility/swaption/interpolatedswaptionvolatilitycube.cpp
// Copyright (C) 2006, 2008 Ferdinando Ametrano
// Copyright (C) 2006 François du Vignaud
// Copyright (C) 2006 Katiuscia Manzoni
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2015 Peter Caspers
// Copyright (C) 2003, 2004, 2005, 2006 StatPro Italia srl

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use oxi_ito_time::{Calendar, Convention, Date, DayCount, Tenor, TimeUnit};

use crate::caplet_volatility::{Shares, check_quote, neighbours};
use crate::curve::additive;
use crate::error::finite;
use crate::sabr::Family;
use crate::{Error, Result, Sabr, VolatilityKind};

/// When a swaption with a quoted volatility expires. See [`SwaptionVolatility`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SwaptionExpiry {
    /// This long after the market date, moved to a business day of the index.
    After(Tenor),
    /// On this date.
    On(Date),
}

impl From<Tenor> for SwaptionExpiry {
    fn from(tenor: Tenor) -> Self {
        Self::After(tenor)
    }
}

impl From<Date> for SwaptionExpiry {
    fn from(date: Date) -> Self {
        Self::On(date)
    }
}

impl fmt::Display for SwaptionExpiry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::After(tenor) => write!(f, "{tenor}"),
            Self::On(date) => write!(f, "{date}"),
        }
    }
}

impl SwaptionExpiry {
    pub(crate) fn date(self, as_of: Date, calendar: Calendar) -> Result<Date> {
        match self {
            Self::On(date) => Ok(date),
            Self::After(tenor) => {
                Ok(calendar.advance(as_of, tenor, Convention::ModifiedFollowing, false)?)
            }
        }
    }
}

/// Strike of a quoted swaption. See [`SwaptionVolatility`].
///
/// As text, a distance from the forward swap rate is in basis points:
///
/// ```
/// use oxi_ito::SwaptionStrike;
///
/// let strike: SwaptionStrike = "ATM-25".parse()?;
/// assert_eq!(strike, SwaptionStrike::FromForward(-0.0025));
/// assert_eq!(strike.to_string(), "ATM-25");
/// assert_eq!("ATM".parse::<SwaptionStrike>()?, SwaptionStrike::AT_THE_MONEY);
/// # Ok::<(), oxi_ito::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SwaptionStrike {
    /// This rate.
    Rate(f64),
    /// This far above the forward rate of the swap: 0.0025 is 25 basis points.
    FromForward(f64),
}

impl SwaptionStrike {
    /// The forward rate of the swap itself.
    pub const AT_THE_MONEY: Self = Self::FromForward(0.0);

    fn parts(self) -> (bool, f64) {
        match self {
            Self::Rate(rate) => (false, rate),
            Self::FromForward(distance) => (true, distance),
        }
    }
}

impl fmt::Display for SwaptionStrike {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Rate(rate) => write!(f, "{rate}"),
            Self::FromForward(0.0) => f.write_str("ATM"),
            // Rounded so that 0.0035 is 35 and not 35.00000000000001.
            Self::FromForward(distance) => {
                write!(f, "ATM{:+}", (distance * 1e10).round() / 1e6)
            }
        }
    }
}

impl FromStr for SwaptionStrike {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let bad = || {
            Error::invalid(format!(
                "cannot read strike {text:?}; write \"ATM\", or basis points from it as in \"ATM+50\""
            ))
        };
        let upper = text.to_ascii_uppercase();
        let points = upper.strip_prefix("ATM").ok_or_else(bad)?;
        if points.is_empty() {
            return Ok(Self::AT_THE_MONEY);
        }
        if !points.starts_with(['+', '-']) {
            return Err(bad());
        }
        let points: f64 = points.parse().map_err(|_| bad())?;
        Ok(Self::FromForward(finite("strike", points)? / 1e4))
    }
}

/// Volatilities for one expiry, by length of the swap.
type ByLength = Vec<(Tenor, f64)>;
/// Volatilities for one expiry, by length of the swap and strike.
type ByLengthAndStrike = Vec<(Tenor, Vec<(SwaptionStrike, f64)>)>;

/// The volatilities of one swap at one expiry.
#[derive(Debug, Clone, PartialEq)]
struct Smile {
    length: Tenor,
    /// Whether strikes are distances from the forward rate.
    from_forward: bool,
    strikes: Vec<f64>,
    /// Place of each among the quotes. None for a smile's own level at the money, which is zero.
    quotes: Vec<Option<usize>>,
}

/// Volatilities by expiry, and by length of the swap within each.
#[derive(Debug, Clone, PartialEq)]
struct Table(Arc<[(SwaptionExpiry, Vec<Smile>)]>);

/// A volatility, and how it changes.
#[derive(Debug, Clone, Default)]
pub(crate) struct Located {
    pub(crate) level: f64,
    /// Derivatives with respect to quotes.
    pub(crate) shares: Shares,
    pub(crate) by_strike: f64,
    pub(crate) by_forward: f64,
}

/// A swap rate for which to look up a volatility.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Lookup {
    pub(crate) expiry: Date,
    /// Length of the swap in years.
    pub(crate) length: f64,
    pub(crate) strike: f64,
    pub(crate) forward: f64,
}

/// How uncertain swap rates are, by expiry of the option, length of the swap and strike.
///
/// It is [normal](VolatilityKind::Normal) unless [`with_kind`](Self::with_kind) says otherwise, and
/// time is measured in ACT/365F unless [`with_day_count`](Self::with_day_count) does.
///
/// Markets quote a table at the money, and for fewer swaps how much volatilities at other strikes
/// differ from it. [`at_the_money`](Self::at_the_money) and [`with_smiles`](Self::with_smiles) take
/// them in that form, and [`by_strike`](Self::by_strike) takes whole volatilities.
///
/// Between expiries, lengths and strikes, volatility follows straight lines. Strikes can be rates
/// or distances from the forward rate of the swap. Distances are interpolated as distances: a strike 50 basis
/// points above the forward uses the quotes around 50, whatever the forward is. When rates move,
/// volatility then moves with them, and exact sensitivities to curves include that.
///
/// Volatility stays the same before the first expiry, for swaps shorter than the shortest, and
/// beyond the outer strikes. Later expiries and longer swaps are an error, except after
/// [`with_extrapolation`](Self::with_extrapolation). The smiles of `with_smiles` always stay
/// the same beyond their ends.
///
/// ```
/// use oxi_ito::{Date, Market, SwaptionStrike::FromForward, SwaptionVolatility, Tenor};
/// use oxi_ito::TermIndex::Euribor6M;
///
/// let tenor = |text: &str| text.parse::<Tenor>();
/// let volatility = SwaptionVolatility::at_the_money(&[
///     (tenor("1Y")?.into(), vec![(tenor("5Y")?, 0.0078), (tenor("10Y")?, 0.0075)]),
///     (tenor("5Y")?.into(), vec![(tenor("5Y")?, 0.0074), (tenor("10Y")?, 0.0071)]),
/// ])?
/// .with_smiles(&[(
///     tenor("5Y")?.into(),
///     vec![(tenor("10Y")?, vec![(FromForward(-0.01), 0.0009), (FromForward(0.01), 0.0005)])],
/// )])?;
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today).with_swaption_volatility(Euribor6M, volatility)?;
/// let (expiry, forward) = (Date::new(2031, 3, 17)?, 0.027);
/// let found = market.swaption_volatility(Euribor6M, expiry, tenor("10Y")?, 0.032, forward)?;
/// assert!((found - 0.00735).abs() < 1e-15); // 50 basis points above the forward
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # QuantLib counterpart
///
/// `ConstantSwaptionVolatility`, `SwaptionVolatilityMatrix` and
/// `InterpolatedSwaptionVolatilityCube`, which goes on in straight lines beyond the outer quotes.
/// `SabrSwaptionVolatilityCube` for [`by_sabr`](Self::by_sabr).
#[derive(Debug, Clone, PartialEq)]
pub struct SwaptionVolatility {
    /// None for one volatility everywhere.
    table: Option<Table>,
    smiles: Option<Table>,
    /// For SABR models, whose places the table then holds instead of quotes.
    family: Option<Family>,
    quotes: Arc<[f64]>,
    /// How many quotes are volatilities. The others are differences.
    whole: usize,
    kind: VolatilityKind,
    day_count: DayCount,
    extrapolate: bool,
}

/// Length of a swap in years, which must be a whole number of months.
pub(crate) fn swap_length(length: Tenor) -> Result<f64> {
    let months = match length.unit() {
        TimeUnit::Months => length.count(),
        TimeUnit::Years => length.count().saturating_mul(12),
        _ => 0,
    };
    if months <= 0 {
        return Err(Error::invalid(format!(
            "the length of a swap with a quoted volatility must be in months or years, got {length}"
        )));
    }
    Ok(f64::from(months) / 12.0)
}

/// Length of a swap in years, rounded to whole months so that it meets the quoted ones.
pub(crate) fn rounded_length(start: Date, end: Date) -> f64 {
    let months = f64::from(end.unix_days() - start.unix_days()) / 365.25 * 12.0;
    months.round().max(1.0) / 12.0
}

impl Table {
    /// Reads rows, numbering their quotes from `first`. With `differences`, each smile has a level
    /// of zero at the money, which is not a quote.
    fn new(
        rows: &[(SwaptionExpiry, ByLengthAndStrike)],
        first: usize,
        differences: bool,
    ) -> Result<(Self, Vec<f64>)> {
        let mut quotes = Vec::new();
        let mut table = Vec::with_capacity(rows.len());
        if rows.is_empty() {
            return Err(Error::invalid(
                "give a volatility for at least one swaption",
            ));
        }
        for (expiry, lengths) in rows {
            let mut smiles: Vec<Smile> = Vec::with_capacity(lengths.len());
            for (length, given) in lengths {
                let what = format!("{expiry} {length}");
                let own = swap_length(*length)?;
                if let Some(last) = smiles.last()
                    && swap_length(last.length)? >= own
                {
                    return Err(Error::invalid(format!(
                        "lengths must increase, but {} comes before {length} for {expiry}",
                        last.length
                    )));
                }
                let parts: Vec<_> = given.iter().map(|q| q.0.parts()).collect();
                let Some(&(from_forward, _)) = parts.first() else {
                    return Err(Error::invalid(format!("give a strike for {what}")));
                };
                if parts.iter().any(|p| p.0 != from_forward) {
                    return Err(Error::invalid(format!(
                        "strikes for {what} must all be rates or all distances from the forward \
                         rate"
                    )));
                }
                let strikes: Vec<f64> = parts.iter().map(|p| p.1).collect();
                let finite = strikes.iter().all(|k| k.is_finite());
                if !finite || strikes.windows(2).any(|w| w[0] >= w[1]) {
                    return Err(Error::invalid(format!(
                        "strikes must increase, got {strikes:?} for {what}"
                    )));
                }
                let place = first + quotes.len();
                let mut smile = Smile {
                    length: *length,
                    from_forward,
                    quotes: (0..strikes.len()).map(|i| Some(place + i)).collect(),
                    strikes,
                };
                quotes.extend(given.iter().map(|q| q.1));
                if differences {
                    smile.centre(&what)?;
                }
                smiles.push(smile);
            }
            if smiles.is_empty() {
                return Err(Error::invalid(format!(
                    "give at least one length of swap for {expiry}"
                )));
            }
            table.push((*expiry, smiles));
        }
        Ok((Self(table.into()), quotes))
    }

    /// Dates of the expiries.
    fn dates(&self, as_of: Date, calendar: Calendar) -> Result<Vec<Date>> {
        let dates = self.0.iter().map(|row| row.0.date(as_of, calendar));
        let dates = dates.collect::<Result<Vec<Date>>>()?;
        crate::volatility::check_order(dates.iter().copied())?;
        if dates[0] <= as_of {
            return Err(Error::invalid(format!(
                "volatilities need expiries after {as_of}, got {}",
                dates[0]
            )));
        }
        Ok(dates)
    }

    fn places(&self) -> impl Iterator<Item = (SwaptionExpiry, &Smile)> {
        (self.0.iter()).flat_map(|(expiry, smiles)| smiles.iter().map(move |s| (*expiry, s)))
    }

    fn labels(&self) -> impl Iterator<Item = String> + '_ {
        self.0.iter().flat_map(|(expiry, smiles)| {
            smiles.iter().flat_map(move |smile| {
                let quoted = smile.strikes.iter().zip(&smile.quotes);
                quoted.filter(|q| q.1.is_some()).map(move |(&strike, _)| {
                    let strike = if smile.from_forward {
                        SwaptionStrike::FromForward(strike)
                    } else {
                        SwaptionStrike::Rate(strike)
                    };
                    format!("{expiry} {} {strike}", smile.length)
                })
            })
        })
    }

    /// Adds the quotes that make up the volatility of a rate. `time` turns dates into years.
    fn locate(
        &self,
        dates: &[Date],
        time: impl Fn(Date) -> f64,
        at: Lookup,
        quotes: &[f64],
        found: &mut Located,
    ) -> Result<()> {
        let rows = neighbours(time(at.expiry), dates.len(), |i| time(dates[i]));
        for (row, share) in rows.into_iter().filter(|r| r.1 != 0.0) {
            let smiles = &self.0[row].1;
            let lengths: Vec<f64> =
                (smiles.iter().map(|s| swap_length(s.length))).collect::<Result<_>>()?;
            let columns = neighbours(at.length, lengths.len(), |i| lengths[i]);
            for (column, part) in columns.into_iter().filter(|c| c.1 != 0.0) {
                smiles[column].locate(at, share * part, quotes, found);
            }
        }
        Ok(())
    }
}

impl Smile {
    /// Adds the level at the money of a smile of differences.
    fn centre(&mut self, what: &str) -> Result<()> {
        if !self.from_forward || self.strikes.contains(&0.0) {
            return Err(Error::invalid(format!(
                "the smile for {what} needs distances from the forward rate, without the one at \
                 the money, where the difference is always zero"
            )));
        }
        let place = self.strikes.partition_point(|&k| k < 0.0);
        self.strikes.insert(place, 0.0);
        self.quotes.insert(place, None);
        Ok(())
    }

    /// Adds its share of a volatility, and how that changes with the strike. At a quoted strike the
    /// slope is the mean of those on both sides, as a small move up and down shows.
    fn locate(&self, at: Lookup, weight: f64, quotes: &[f64], found: &mut Located) {
        let x = if self.from_forward {
            at.strike - at.forward
        } else {
            at.strike
        };
        // A rate at a quoted strike may be off by a rounding error.
        let near = |place: usize| (x - self.strikes[place]).abs() <= 1e-12;
        let level = |place: usize| self.quotes[place].map_or(0.0, |q| quotes[q]);
        let slope = |place: usize| {
            (level(place + 1) - level(place)) / (self.strikes[place + 1] - self.strikes[place])
        };
        let count = self.strikes.len();
        let mut add = |place: usize, share: f64| {
            if let Some(quote) = self.quotes[place].filter(|_| share != 0.0) {
                found.shares.push((quote, weight * share));
            }
        };
        let steep = if let Some(place) = (0..count).find(|&i| near(i)) {
            add(place, 1.0);
            let before = if place > 0 { slope(place - 1) } else { 0.0 };
            let after = if place + 1 < count { slope(place) } else { 0.0 };
            0.5 * (before + after)
        } else {
            let [(place, share), (next, rest)] = neighbours(x, count, |i| self.strikes[i]);
            add(place, share);
            add(next, rest);
            if rest == 0.0 { 0.0 } else { slope(place) }
        };
        found.by_strike += weight * steep;
        if self.from_forward {
            found.by_forward -= weight * steep;
        }
    }
}

impl SwaptionVolatility {
    fn build(table: Option<Table>, quotes: Vec<f64>) -> Result<Self> {
        for &quote in &quotes {
            check_quote(quote)?;
        }
        Ok(Self {
            table,
            smiles: None,
            family: None,
            whole: quotes.len(),
            quotes: quotes.into(),
            kind: VolatilityKind::default(),
            day_count: DayCount::Actual365Fixed,
            extrapolate: false,
        })
    }

    /// One volatility for every expiry, length and strike.
    pub fn flat(volatility: f64) -> Result<Self> {
        Self::build(None, vec![volatility])
    }

    /// A volatility for each expiry and each length of swap, at every strike unless
    /// [`with_smiles`](Self::with_smiles) follows. Expiries can have different lengths.
    pub fn at_the_money(volatilities: &[(SwaptionExpiry, ByLength)]) -> Result<Self> {
        let one = |&(length, v): &(Tenor, f64)| (length, vec![(SwaptionStrike::AT_THE_MONEY, v)]);
        let rows: Vec<_> = volatilities
            .iter()
            .map(|(expiry, row)| (*expiry, row.iter().map(one).collect()))
            .collect();
        Self::by_strike(&rows)
    }

    /// Volatilities by strike for each expiry and each length of swap. Each swap can have its own
    /// strikes, which are all rates or all distances from the forward rate.
    pub fn by_strike(volatilities: &[(SwaptionExpiry, ByLengthAndStrike)]) -> Result<Self> {
        let (table, quotes) = Table::new(volatilities, 0, false)?;
        Self::build(Some(table), quotes)
    }

    /// Volatilities that follow from a [`Sabr`] model for each expiry and each length of swap.
    ///
    /// All models need the same beta, shift and method. Between expiries and lengths, their other
    /// parameters follow straight lines.
    ///
    /// The quotes are the parameters, and a last one, `SHIFT`, that is added to every volatility.
    pub fn by_sabr(models: &[(SwaptionExpiry, Vec<(Tenor, Sabr)>)]) -> Result<Self> {
        let place = |&(length, _): &(Tenor, Sabr)| (length, 0.0);
        let rows: Vec<_> = (models.iter())
            .map(|(expiry, row)| (*expiry, row.iter().map(place).collect()))
            .collect();
        let mut result = Self::at_the_money(&rows)?;
        let (family, quotes) = Family::new(models.iter().flat_map(|r| &r.1).map(|m| m.1))?;
        (result.whole, result.quotes) = (quotes.len(), quotes.into());
        result.family = Some(family);
        Ok(result)
    }

    /// The SABR models by expiry and length, if [`by_sabr`](Self::by_sabr) gave them.
    pub fn sabr_models(&self) -> Vec<(SwaptionExpiry, Tenor, Sabr)> {
        let (Some(family), Some(table)) = (&self.family, &self.table) else {
            return Vec::new();
        };
        let places = table.places().zip(family.models(&self.quotes));
        places.map(|((e, s), m)| (e, s.length, m)).collect()
    }

    /// Adds smiles: how far volatilities lie above the one at the money, by distance of the strike
    /// from the forward rate. They can be given for fewer expiries and lengths, and are
    /// interpolated on their own. At the money they are zero, so leave that strike out.
    ///
    /// The volatilities given before must not depend on strike themselves.
    pub fn with_smiles(
        mut self,
        differences: &[(SwaptionExpiry, ByLengthAndStrike)],
    ) -> Result<Self> {
        let single = |t: &Table| {
            let smiles = t.0.iter().flat_map(|row| &row.1);
            smiles.into_iter().all(|s| s.strikes.len() == 1)
        };
        if self.family.is_some() || !self.table.as_ref().is_none_or(single) {
            return Err(Error::invalid(
                "smiles can only be added to volatilities with one strike for each swap",
            ));
        }
        let (table, extra) = Table::new(differences, self.whole, true)?;
        for &quote in &extra {
            finite("volatility difference", quote)?;
        }
        self.smiles = Some(table);
        let whole = self.quotes[..self.whole].iter().copied();
        self.quotes = whole.chain(extra).collect();
        Ok(self)
    }

    /// Says what the volatilities measure. The shift of lognormal ones must be that of SABR models,
    /// if there are any.
    pub fn with_kind(mut self, kind: VolatilityKind) -> Result<Self> {
        if let Some(family) = &self.family {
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

    /// Allows expiries after the last and swaps longer than the longest given, at the volatilities
    /// of those.
    pub fn with_extrapolation(mut self) -> Self {
        self.extrapolate = true;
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
        if let Some(family) = &self.family {
            family.check(quotes)?;
            self.quotes = quotes.into();
            return Ok(self);
        }
        for (i, &quote) in quotes.iter().enumerate() {
            if i < self.whole {
                check_quote(quote)?;
            } else {
                finite("volatility difference", quote)?;
            }
        }
        self.quotes = quotes.into();
        Ok(self)
    }

    /// Adds the same amount to every volatility. Smiles given as differences stay as they are.
    pub fn with_shift(self, shift: f64) -> Result<Self> {
        finite("volatility shift", shift)?;
        // SABR models have a quote for this.
        let moved = match self.family {
            Some(_) => self.whole - 1..self.whole,
            None => 0..self.whole,
        };
        let mut quotes = self.quotes.to_vec();
        for quote in &mut quotes[moved] {
            *quote += shift;
        }
        self.with_quotes(&quotes)
    }

    /// Whether smiles were added to volatilities at the money.
    pub(crate) fn has_smiles(&self) -> bool {
        self.smiles.is_some()
    }

    /// The same rules for dates, kind and time as another surface.
    pub(crate) fn like(mut self, other: &Self) -> Result<Self> {
        (self.day_count, self.extrapolate) = (other.day_count, other.extrapolate);
        self.with_kind(other.kind)
    }

    /// What the volatilities measure.
    pub fn kind(&self) -> VolatilityKind {
        self.kind
    }

    /// Day count that turns dates into times.
    pub fn day_count(&self) -> DayCount {
        self.day_count
    }

    /// The volatilities given, followed by the differences of smiles, with a label for each: `VOL`
    /// for a single one, or expiry, length and strike, such as `5Y 10Y ATM+50`. For SABR models see
    /// [`by_sabr`](Self::by_sabr).
    pub fn quotes(&self) -> Vec<(String, f64)> {
        let mut labels: Vec<String> = match &self.table {
            None => vec!["VOL".to_owned()],
            Some(table) if self.family.is_some() => {
                let name = |(expiry, smile): (SwaptionExpiry, &Smile)| {
                    format!("{expiry} {}", smile.length)
                };
                Family::labels(table.places().map(name))
            }
            Some(table) => table.labels().collect(),
        };
        if let Some(smiles) = &self.smiles {
            labels.extend(smiles.labels().map(|label| format!("{label} SMILE")));
        }
        labels
            .into_iter()
            .zip(self.quotes.iter().copied())
            .collect()
    }

    pub(crate) fn len(&self) -> usize {
        self.quotes.len()
    }

    /// Volatility made up by shares of quotes.
    fn blend(&self, shares: &Shares) -> Result<f64> {
        let parts = shares.iter().map(|&(i, share)| self.quotes[i] * share);
        let volatility: f64 = parts.sum();
        if volatility < 0.0 {
            return Err(Error::invalid(format!(
                "the smile makes a volatility negative: {volatility}"
            )));
        }
        Ok(volatility)
    }
}

/// A swap with quotes at several strikes.
pub(crate) struct Node {
    pub(crate) expiry: SwaptionExpiry,
    pub(crate) date: Date,
    pub(crate) length: Tenor,
    /// Whether each strike is a distance from the forward rate.
    pub(crate) strikes: Vec<(bool, f64)>,
}

/// Volatilities as they apply from a market's date.
#[derive(Debug, Clone)]
pub(crate) struct Placed {
    pub(crate) surface: SwaptionVolatility,
    as_of: Date,
    dates: Vec<Date>,
    smile_dates: Vec<Date>,
}

impl Placed {
    pub(crate) fn new(
        surface: SwaptionVolatility,
        as_of: Date,
        calendar: Calendar,
    ) -> Result<Self> {
        let dates = |table: &Option<Table>| match table {
            Some(table) => table.dates(as_of, calendar),
            None => Ok(Vec::new()),
        };
        Ok(Self {
            dates: dates(&surface.table)?,
            smile_dates: dates(&surface.smiles)?,
            as_of,
            surface,
        })
    }

    pub(crate) fn years(&self, date: Date) -> f64 {
        self.surface.day_count.year_fraction(self.as_of, date)
    }

    pub(crate) fn locate(&self, at: Lookup) -> Result<Located> {
        let mut found = Located::default();
        let time = |date| self.years(date);
        let quotes = &self.surface.quotes;
        match &self.surface.table {
            None => found.shares.push((0, 1.0)),
            Some(table) => {
                self.check_range(table, at)?;
                table.locate(&self.dates, time, at, quotes, &mut found)?;
            }
        }
        if let Some(family) = &self.surface.family {
            let rate = (at.forward, at.strike, self.years(at.expiry).max(0.0));
            return family.locate(quotes, self.surface.kind, &found.shares, rate);
        }
        if let Some(smiles) = &self.surface.smiles {
            smiles.locate(&self.smile_dates, time, at, quotes, &mut found)?;
        }
        found.level = self.surface.blend(&found.shares)?;
        Ok(found)
    }

    /// The swaps with a smile, one expiry after another. None without smiles.
    pub(crate) fn smiles(&self) -> Option<Vec<Node>> {
        let (table, dates) = match &self.surface.smiles {
            Some(smiles) => (smiles, &self.smile_dates),
            None => (self.surface.table.as_ref()?, &self.dates),
        };
        let mut nodes = Vec::new();
        for ((expiry, smiles), &date) in table.0.iter().zip(dates) {
            nodes.extend(smiles.iter().map(|smile| {
                Node {
                    expiry: *expiry,
                    date,
                    length: smile.length,
                    strikes: smile
                        .strikes
                        .iter()
                        .map(|&k| (smile.from_forward, k))
                        .collect(),
                }
            }));
        }
        nodes.iter().any(|n| n.strikes.len() > 1).then_some(nodes)
    }

    /// Every swap with a volatility of its own.
    pub(crate) fn places(&self) -> Vec<(SwaptionExpiry, Date, Tenor)> {
        let Some(table) = &self.surface.table else {
            return Vec::new();
        };
        let rows = table.0.iter().zip(&self.dates);
        rows.flat_map(|((expiry, smiles), &date)| {
            smiles.iter().map(move |s| (*expiry, date, s.length))
        })
        .collect()
    }

    /// The SABR model for a swap, with parameters between those given.
    pub(crate) fn model(&self, expiry: Date, length: Tenor) -> Result<Sabr> {
        let (Some(family), Some(table)) = (&self.surface.family, &self.surface.table) else {
            return Err(Error::invalid("these volatilities have no SABR models"));
        };
        let at = Lookup {
            expiry,
            length: swap_length(length)?,
            strike: 0.0,
            forward: 0.0,
        };
        let quotes = &self.surface.quotes;
        let mut found = Located::default();
        table.locate(&self.dates, |d| self.years(d), at, quotes, &mut found)?;
        Ok(family.blend(quotes, &found.shares))
    }

    fn check_range(&self, table: &Table, at: Lookup) -> Result<()> {
        if self.surface.extrapolate {
            return Ok(());
        }
        let last = self.dates[self.dates.len() - 1];
        if at.expiry > last {
            return Err(Error::OutOfRange(format!(
                "the expiry {} is after the last one with a volatility, {last}",
                at.expiry
            )));
        }
        // Only the rows used count, because expiries can have different lengths.
        let rows = neighbours(self.years(at.expiry), self.dates.len(), |i| {
            self.years(self.dates[i])
        });
        for (row, _) in rows.into_iter().filter(|r| r.1 != 0.0) {
            let (expiry, smiles) = &table.0[row];
            let longest = smiles[smiles.len() - 1].length;
            if at.length > swap_length(longest)? {
                return Err(Error::OutOfRange(format!(
                    "a swap of {} months is longer than {longest}, the longest with a volatility \
                     for {expiry}",
                    (at.length * 12.0).round()
                )));
            }
        }
        Ok(())
    }
}
