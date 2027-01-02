// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use oxi_ito_math::exp;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, OnceLock};

use oxi_ito_math::Real;
use oxi_ito_time::{Date, DayCount, Tenor};

use crate::bootstrap::{Blocks, BuiltCurve, CurvePlan, quoted_clock};
use crate::cap_quotes::SolvedCaps;
use crate::contract::check_level;
use crate::correlation::Correlations;
use crate::engine::clock;
use crate::error::finite;
use crate::plan::Clock;
use crate::smile::Solved;
use crate::swaption_volatility::{Lookup, Placed, swap_length};
use crate::volatility::{Query, Slice};
use crate::{
    CapQuotes, CapletVolatility, CurveInput, CurveSpec, DeltaConvention, DiscountCurve, Error,
    Heston, OisCurve, OptionKind, OvernightIndex, RateIndex, Result, SwaptionVolatility, TermCurve,
    TermIndex, Underlying, UnusualQuote, Volatility,
};

/// Published rates of one index by date.
pub(crate) type Fixings = BTreeMap<Date, f64>;

/// A curve defined by quotes, solved the first time it is needed.
struct QuotedCurve {
    spec: Arc<CurveSpec>,
    quotes: Vec<f64>,
    // Shared between snapshots that differ only in quotes.
    plan: Arc<OnceLock<Result<Arc<CurvePlan>>>>,
    built: OnceLock<Result<BuiltCurve>>,
}

impl QuotedCurve {
    fn new(spec: Arc<CurveSpec>, quotes: Vec<f64>) -> Self {
        Self {
            spec,
            quotes,
            plan: Arc::default(),
            built: OnceLock::new(),
        }
    }

    /// The same curve with other quotes, still to be solved.
    fn unsolved(&self, quotes: Vec<f64>) -> Self {
        Self {
            spec: self.spec.clone(),
            quotes,
            plan: self.plan.clone(),
            built: OnceLock::new(),
        }
    }

    fn inputs(&self) -> &[CurveInput] {
        &self.spec.common().inputs
    }
}

#[derive(Clone)]
enum Source {
    Given(DiscountCurve),
    Quoted(Arc<QuotedCurve>),
}

impl Source {
    fn clock(&self, as_of: Date) -> Clock {
        match self {
            Self::Given(curve) => clock(curve),
            Self::Quoted(_) => quoted_clock(as_of),
        }
    }
}

/// A volatility, with what must be solved before it can be used.
#[derive(Clone)]
struct Surface {
    volatility: Volatility,
    // Shared between snapshots for which the answer is the same.
    solved: Arc<OnceLock<Result<Vec<f64>>>>,
}

impl Surface {
    fn new(volatility: Volatility) -> Self {
        Self {
            volatility,
            solved: Arc::default(),
        }
    }
}

/// Volatilities of single periods, given as they are or as quotes of whole caps.
#[derive(Clone)]
enum Caplets {
    Given(CapletVolatility),
    Quoted {
        quotes: CapQuotes,
        // Shared between snapshots for which the answer is the same.
        solved: Arc<OnceLock<Result<SolvedCaps>>>,
    },
}

#[derive(Clone)]
struct Data {
    as_of: Date,
    curves: BTreeMap<String, Source>,
    fixings: BTreeMap<RateIndex, Arc<Fixings>>,
    prices: BTreeMap<String, Arc<Fixings>>,
    underlyings: BTreeMap<String, Underlying>,
    volatilities: BTreeMap<String, Surface>,
    caplets: BTreeMap<RateIndex, Caplets>,
    swaptions: BTreeMap<RateIndex, Arc<Placed>>,
    correlations: Arc<Correlations>,
}

impl Data {
    /// Name of the other curve on which a curve discounts its quoted swaps.
    fn discount_name(&self, name: &str) -> Option<&str> {
        match self.curves.get(name)? {
            Source::Given(_) => None,
            Source::Quoted(c) => {
                let discount = c.spec.common().discount_curve.as_deref();
                discount.filter(|&d| d != name)
            }
        }
    }

    /// Replaces a curve, and marks those that depend on it as unsolved.
    fn replace(&mut self, name: String, source: Source) {
        let new = source.clock(self.as_of);
        let old = self.curves.get(&name).map(|c| c.clock(self.as_of));
        self.curves.insert(name.clone(), source);
        self.unsolve_dependents(&name, old == Some(new));
        self.unsolve_smiles(&name);
        self.unsolve_caps(&name);
    }

    /// Whether a curve is another one, or is solved by discounting on it.
    fn follows(&self, name: &str, curve: &str) -> bool {
        let mut next = Some(name);
        while let Some(name) = next.filter(|&n| n != curve) {
            next = self.discount_name(name);
        }
        next.is_some()
    }

    /// Volatilities solved from quotes of whole caps depend on forward rates and discounting.
    fn unsolve_caps(&mut self, curve: &str) {
        let concerned = |c: &Caplets| match c {
            Caplets::Given(_) => false,
            Caplets::Quoted { quotes, .. } => {
                let names = [quotes.index().name(), quotes.discount_name()];
                names.iter().any(|name| self.follows(name, curve))
            }
        };
        let all = self.caplets.iter();
        let found: Vec<RateIndex> = all.filter(|c| concerned(c.1)).map(|c| *c.0).collect();
        for index in found {
            if let Some(Caplets::Quoted { solved, .. }) = self.caplets.get_mut(&index) {
                *solved = Arc::default();
            }
        }
    }

    /// Smiles by delta depend on the curve of the base currency.
    fn unsolve_smiles(&mut self, curve: &str) {
        let concerned = |name: &str| {
            let underlying = self.underlyings.get(name);
            underlying
                .and_then(|u| u.dividend_curve())
                .is_some_and(|name| self.follows(name, curve))
        };
        let names = self.volatilities.iter();
        let names: Vec<String> = names
            .filter(|(name, v)| v.volatility.needs_solving() && concerned(name))
            .map(|(name, _)| name.clone())
            .collect();
        for name in names {
            if let Some(surface) = self.volatilities.get_mut(&name) {
                surface.solved = Arc::default();
            }
        }
    }

    /// Dates worked out for a dependent curve stay valid if `keep_dates`.
    fn unsolve_dependents(&mut self, name: &str, keep_dates: bool) {
        let names = self.curves.keys();
        let dependents: Vec<String> = names
            .filter(|n| self.discount_name(n) == Some(name))
            .cloned()
            .collect();
        for dependent in dependents {
            if let Some(Source::Quoted(c)) = self.curves.get_mut(&dependent) {
                let quotes = c.quotes.clone();
                *c = Arc::new(if keep_dates {
                    c.unsolved(quotes)
                } else {
                    QuotedCurve::new(c.spec.clone(), quotes)
                });
            }
            self.unsolve_dependents(&dependent, true);
        }
    }
}

/// An immutable snapshot of everything pricing depends on.
///
/// Changing a market returns a new one and leaves the original as it was.
/// Copies are cheap, and curves whose inputs did not change are shared, so a
/// scenario costs only what it alters. Snapshots can be used from any number
/// of threads.
///
/// ```
/// use oxi_ito::{Date, Market, OvernightIndex};
///
/// let today = Date::new(2026, 1, 5)?;
/// let base = Market::new(today)
///     .with_ois_curve(OvernightIndex::Estr, &[("1Y", 0.020), ("2Y", 0.022)])?;
/// let shifted = base.with_quote("ESTR", "2Y", 0.023)?;
///
/// assert_eq!(base.quote("ESTR", "2Y")?, 0.022);
/// assert_eq!(shifted.quote("ESTR", "2Y")?, 0.023);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone)]
pub struct Market(Arc<Data>);

impl fmt::Debug for Market {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Market")
            .field("as_of", &self.0.as_of)
            .field("curves", &self.0.curves.keys())
            .field("fixings", &self.0.fixings.keys())
            .field("underlyings", &self.0.underlyings.keys())
            .field("volatilities", &self.0.volatilities.keys())
            .field("caplet_volatilities", &self.0.caplets.keys())
            .field("swaption_volatilities", &self.0.swaptions.keys())
            .finish()
    }
}

impl Market {
    /// An empty market on a given evaluation date. There is no default date.
    pub fn new(as_of: Date) -> Self {
        Self(Arc::new(Data {
            as_of,
            curves: BTreeMap::new(),
            fixings: BTreeMap::new(),
            prices: BTreeMap::new(),
            underlyings: BTreeMap::new(),
            volatilities: BTreeMap::new(),
            caplets: BTreeMap::new(),
            swaptions: BTreeMap::new(),
            correlations: Arc::default(),
        }))
    }

    fn change(&self, edit: impl FnOnce(&mut Data)) -> Self {
        let mut data = Data::clone(&self.0);
        edit(&mut data);
        Self(Arc::new(data))
    }

    fn with_source(&self, name: String, source: Source) -> Self {
        self.change(|m| {
            m.replace(name, source);
        })
    }

    /// Adds or replaces a ready-made curve.
    pub fn with_curve(&self, name: impl Into<String>, curve: DiscountCurve) -> Self {
        self.with_source(name.into(), Source::Given(curve))
    }

    /// Adds or replaces the curve of an overnight index, from quotes labelled as
    /// [`CurveInput`] describes. The curve takes the index's name.
    ///
    /// For other settings, use [`with_quoted_curve`](Self::with_quoted_curve).
    pub fn with_ois_curve(&self, index: OvernightIndex, quotes: &[(&str, f64)]) -> Result<Self> {
        let (inputs, values) = read_quotes(quotes)?;
        self.with_quoted_curve(index.name(), OisCurve::new(index, inputs)?, values)
    }

    /// Adds or replaces the curve of a term index, from quotes labelled as
    /// [`CurveInput`] describes. The curve takes the index's name.
    ///
    /// The quoted swaps are discounted on the curve named `discount_curve`. Give
    /// the index's own name to use a single curve for both purposes.
    pub fn with_term_curve(
        &self,
        index: TermIndex,
        discount_curve: &str,
        quotes: &[(&str, f64)],
    ) -> Result<Self> {
        let (inputs, values) = read_quotes(quotes)?;
        let spec = TermCurve::new(index, inputs)?.with_discount_curve(discount_curve);
        self.with_quoted_curve(index.name(), spec, values)
    }

    /// Adds or replaces a curve to be solved from quotes, one per input.
    ///
    /// Solving happens on first use, so quotes that cannot be fitted, and a
    /// discount curve that is not in the market, are reported then.
    pub fn with_quoted_curve(
        &self,
        name: impl Into<String>,
        spec: impl Into<CurveSpec>,
        quotes: Vec<f64>,
    ) -> Result<Self> {
        let (name, spec) = (name.into(), spec.into());
        check_quotes(&spec.common().inputs, &quotes)?;
        // Only a new description can close a circle, so it is enough to look here.
        let discount = spec.common().discount_curve.as_deref();
        let mut next = discount.filter(|&d| d != name);
        while let Some(other) = next {
            if other == name {
                return Err(Error::invalid(format!(
                    "the {name:?} curve would depend on itself through its discount curve"
                )));
            }
            next = self.0.discount_name(other);
        }
        let curve = QuotedCurve::new(Arc::new(spec), quotes);
        Ok(self.with_source(name, Source::Quoted(Arc::new(curve))))
    }

    /// Changes one quote.
    pub fn with_quote(&self, curve: &str, label: &str, value: f64) -> Result<Self> {
        let old = self.quoted(curve)?;
        let mut quotes = old.quotes.clone();
        quotes[position(old, curve, label)?] = value;
        self.with_quotes(curve, quotes)
    }

    /// Changes every quote of a curve, given in the curve's own order.
    pub fn with_quotes(&self, curve: &str, quotes: Vec<f64>) -> Result<Self> {
        let old = self.quoted(curve)?;
        check_quotes(old.inputs(), &quotes)?;
        let new = Arc::new(old.unsolved(quotes));
        Ok(self.with_source(curve.to_owned(), Source::Quoted(new)))
    }

    /// Moves every quote of a curve by the same amount of rate. Futures are quoted as prices, which
    /// fall by 100 times as much if rates rise.
    pub fn with_curve_shift(&self, curve: &str, shift: f64) -> Result<Self> {
        let old = self.quoted(curve)?;
        finite("curve shift", shift)?;
        if shift == 0.0 {
            return Ok(self.clone()); // what is solved stays so
        }
        let quotes = old.inputs().iter().zip(&old.quotes);
        let quotes = quotes.map(|(input, quote)| match input {
            CurveInput::Future { .. } => quote - 100.0 * shift,
            _ => quote + shift,
        });
        self.with_quotes(curve, quotes.collect())
    }

    /// Adds published rates of an index, replacing any for the same dates.
    pub fn with_fixings(&self, index: impl Into<RateIndex>, rates: &[(Date, f64)]) -> Result<Self> {
        let index = index.into();
        for &(date, rate) in rates {
            finite("fixing", rate)?;
            index.check_open(date)?;
        }
        Ok(self.change(|m| {
            let stored = m.fixings.entry(index).or_default();
            Arc::make_mut(stored).extend(rates.iter().copied());
            // Today's fixing can enter a quoted cap.
            if let Some(Caplets::Quoted { solved, .. }) = m.caplets.get_mut(&index) {
                *solved = Arc::default();
            }
            // Today's fixing can enter the curve's own instruments.
            let names: Vec<String> = m.curves.keys().cloned().collect();
            for name in names {
                if let Some(Source::Quoted(c)) = m.curves.get(&name)
                    && index == c.spec.index()
                {
                    let new = QuotedCurve::new(c.spec.clone(), c.quotes.clone());
                    m.replace(name, Source::Quoted(Arc::new(new)));
                }
            }
        }))
    }

    /// Adds past prices of an underlying, replacing any for the same dates.
    ///
    /// [`AsianOption`](crate::AsianOption) and [`VarianceSwap`](crate::VarianceSwap)
    /// look up the prices they have already seen. Today's price can be among them: it
    /// then counts as final, while the spot price goes on moving.
    pub fn with_past_prices(
        &self,
        underlying: impl Into<String>,
        prices: &[(Date, f64)],
    ) -> Result<Self> {
        for &(date, price) in prices {
            check_level("price", price)?;
            if date > self.0.as_of {
                return Err(Error::invalid(format!(
                    "{date} is after the market date {}, so its price is not known",
                    self.0.as_of
                )));
            }
        }
        Ok(self.change(|m| {
            let stored = m.prices.entry(underlying.into()).or_default();
            Arc::make_mut(stored).extend(prices.iter().copied());
        }))
    }

    /// Price of an underlying on a date up to today. Today's may be missing.
    pub(crate) fn past_price(&self, underlying: &str, date: Date) -> Result<Option<f64>> {
        let known = self.0.prices.get(underlying).and_then(|p| p.get(&date));
        if known.is_none() && date < self.0.as_of {
            return Err(Error::MissingFixing {
                index: underlying.to_owned(),
                date,
            });
        }
        Ok(known.copied())
    }

    /// Adds or replaces an underlying. Its curves can be added later.
    pub fn with_underlying(&self, name: impl Into<String>, underlying: Underlying) -> Self {
        self.change(|m| {
            let name = name.into();
            if let Some(surface) = m.volatilities.get_mut(&name) {
                surface.solved = Arc::default();
            }
            m.underlyings.insert(name, underlying);
        })
    }

    /// Changes the spot price of an underlying.
    pub fn with_spot(&self, name: &str, spot: f64) -> Result<Self> {
        let moved = self.underlying(name)?.clone().with_spot(spot)?;
        // Smiles by delta are solved relative to the forward, so they stay valid.
        Ok(self.change(|m| {
            m.underlyings.insert(name.to_owned(), moved);
        }))
    }

    /// Adds or replaces the volatility of an underlying.
    ///
    /// Expiries must be after the evaluation date. Total variance that falls from
    /// one to the next is an error if volatility depends on expiry only; for
    /// smiles, use [`volatility_arbitrage`](Self::volatility_arbitrage).
    ///
    /// Smiles by delta are solved on first use, so quotes that no smile matches are
    /// reported then.
    pub fn with_volatility(
        &self,
        underlying: impl Into<String>,
        volatility: Volatility,
    ) -> Result<Self> {
        volatility.check_from(self.0.as_of)?;
        Ok(self.change(|m| {
            m.volatilities
                .insert(underlying.into(), Surface::new(volatility));
        }))
    }

    /// Changes one volatility quote of an underlying. See
    /// [`Volatility::quotes`] for the labels.
    pub fn with_volatility_quote(&self, underlying: &str, label: &str, value: f64) -> Result<Self> {
        let old = self.volatility_surface(underlying)?;
        let wanted = label.to_ascii_uppercase();
        let (labels, mut values): (Vec<_>, Vec<_>) = old.quotes().into_iter().unzip();
        let place = labels.iter().position(|l| *l == wanted);
        let place = place.ok_or_else(|| Error::MissingQuote {
            curve: underlying.to_owned(),
            quote: label.to_owned(),
        })?;
        values[place] = value;
        self.with_volatility_quotes(underlying, &values)
    }

    /// Changes every volatility quote of an underlying, given in the order of
    /// [`Volatility::quotes`].
    pub fn with_volatility_quotes(&self, underlying: &str, quotes: &[f64]) -> Result<Self> {
        let old = self.volatility_surface(underlying)?;
        self.with_volatility(underlying, old.clone().with_quotes(quotes)?)
    }

    /// Lets the volatility of an underlying move at random as in a model, scaled to the
    /// volatilities given for it. See [`Volatility::with_random_variance`].
    pub fn with_random_variance(
        &self,
        underlying: &str,
        model: Heston,
        mixing: f64,
    ) -> Result<Self> {
        let old = self.volatility_surface(underlying)?;
        self.with_volatility(underlying, old.clone().with_random_variance(model, mixing)?)
    }

    /// Adds the same amount to every volatility given for an underlying. See [`Volatility::with_shift`].
    pub fn with_volatility_shift(&self, underlying: &str, shift: f64) -> Result<Self> {
        let old = self.volatility_surface(underlying)?;
        if shift == 0.0 {
            return Ok(self.clone()); // smiles already solved stay so
        }
        self.with_volatility(underlying, old.clone().with_shift(shift)?)
    }

    /// Adds or replaces the volatilities of the rates of an index, one period at a time.
    ///
    /// Their dates must be after the evaluation date.
    pub fn with_caplet_volatility(
        &self,
        index: impl Into<RateIndex>,
        volatility: CapletVolatility,
    ) -> Result<Self> {
        volatility.check_from(self.0.as_of)?;
        Ok(self.change(|m| {
            m.caplets.insert(index.into(), Caplets::Given(volatility));
        }))
    }

    /// Adds or replaces the volatilities of the rates of an index, from quotes for whole caps.
    ///
    /// The volatilities of single periods are solved on first use, so quotes that contradict each
    /// other are reported then. See [`unusual_cap_quotes`](Self::unusual_cap_quotes) for those that
    /// are possible but doubtful.
    pub fn with_cap_quotes(&self, quotes: CapQuotes) -> Result<Self> {
        quotes.check_from(self.0.as_of)?;
        Ok(self.change(|m| {
            let solved = Arc::default();
            m.caplets
                .insert(quotes.index(), Caplets::Quoted { quotes, solved });
        }))
    }

    /// Quotes for whole caps that differ so much from those of the next lengths that they may be
    /// mistaken, by their labels. All of them are used nevertheless: volatility can truly differ,
    /// such as before and after a meeting of a central bank.
    pub fn unusual_cap_quotes(
        &self,
        index: impl Into<RateIndex>,
    ) -> Result<&[(String, UnusualQuote)]> {
        let index = index.into();
        match self.solved_caps(index)? {
            Some(solved) => Ok(&solved.unusual),
            None => Err(Error::invalid(format!(
                "the volatilities of {index} were not given as quotes for whole caps"
            ))),
        }
    }

    fn caplets(&self, index: RateIndex) -> Result<&Caplets> {
        let found = self.0.caplets.get(&index);
        found.ok_or_else(|| Error::MissingVolatility(index.name().to_owned()))
    }

    fn solved_caps(&self, index: RateIndex) -> Result<Option<&SolvedCaps>> {
        match self.caplets(index)? {
            Caplets::Given(_) => Ok(None),
            Caplets::Quoted { quotes, solved } => {
                let solved = solved.get_or_init(|| quotes.solve(self));
                solved.as_ref().map(Some).map_err(Clone::clone)
            }
        }
    }

    pub(crate) fn cap_quote_slopes(&self, index: RateIndex) -> Result<Option<&[Vec<f64>]>> {
        Ok(self.solved_caps(index)?.map(|s| s.slopes.as_slice()))
    }

    pub(crate) fn caplet_day_count(&self, index: RateIndex) -> Option<DayCount> {
        Some(match self.0.caplets.get(&index)? {
            Caplets::Given(given) => given.day_count(),
            Caplets::Quoted { quotes, .. } => quotes.day_count(),
        })
    }

    /// The volatilities given for an index, by label: those of
    /// [`CapQuotes::quotes`] or [`CapletVolatility::quotes`].
    pub fn caplet_volatility_quotes(
        &self,
        index: impl Into<RateIndex>,
    ) -> Result<Vec<(String, f64)>> {
        Ok(match self.caplets(index.into())? {
            Caplets::Given(given) => given.quotes(),
            Caplets::Quoted { quotes, .. } => quotes.quotes(),
        })
    }

    /// Changes every volatility given for an index, in the order of
    /// [`caplet_volatility_quotes`](Self::caplet_volatility_quotes).
    pub fn with_caplet_volatility_quotes(
        &self,
        index: impl Into<RateIndex>,
        quotes: &[f64],
    ) -> Result<Self> {
        let index = index.into();
        match self.caplets(index)?.clone() {
            Caplets::Given(old) => self.with_caplet_volatility(index, old.with_quotes(quotes)?),
            Caplets::Quoted { quotes: old, .. } => self.with_cap_quotes(old.with_quotes(quotes)?),
        }
    }

    /// Adds the same amount to every volatility given for an index.
    pub fn with_caplet_volatility_shift(
        &self,
        index: impl Into<RateIndex>,
        shift: f64,
    ) -> Result<Self> {
        let index = index.into();
        match self.caplets(index)?.clone() {
            _ if shift == 0.0 => Ok(self.clone()), // what is solved stays so
            Caplets::Given(old) => self.with_caplet_volatility(index, old.with_shift(shift)?),
            Caplets::Quoted { quotes, .. } => self.with_cap_quotes(quotes.with_shift(shift)?),
        }
    }

    /// The volatilities of an index for single periods, as they were given or as solved from
    /// quotes for whole caps.
    pub fn caplet_volatility_surface(
        &self,
        index: impl Into<RateIndex>,
    ) -> Result<&CapletVolatility> {
        let index = index.into();
        match self.caplets(index)? {
            Caplets::Given(given) => Ok(given),
            Caplets::Quoted { .. } => {
                let solved = self.solved_caps(index)?;
                let found = solved.map(|s| &s.surface);
                found.ok_or_else(|| Error::MissingVolatility(index.name().to_owned()))
            }
        }
    }

    /// The volatility of the rate of one period, at a strike. [`CapletVolatility`] says which date
    /// of the period to give. `forward` is the forward rate of the period, which matters for
    /// [`Sabr`](crate::Sabr) models only.
    pub fn caplet_volatility(
        &self,
        index: impl Into<RateIndex>,
        date: Date,
        strike: f64,
        forward: f64,
    ) -> Result<f64> {
        let surface = self.caplet_volatility_surface(index)?;
        finite("strike", strike)?;
        if date < self.0.as_of {
            return Err(Error::OutOfRange(format!(
                "{date} is before the market date {}",
                self.0.as_of
            )));
        }
        let found = surface.locate(self.0.as_of, date, strike, forward)?;
        Ok(found.level)
    }

    /// Adds or replaces the volatilities of swaps on an index, for [`Swaption`](crate::Swaption).
    ///
    /// Expiries must be after the evaluation date. Those given as tenors are counted from it, on
    /// the calendar of the index.
    pub fn with_swaption_volatility(
        &self,
        index: impl Into<RateIndex>,
        volatility: SwaptionVolatility,
    ) -> Result<Self> {
        let index = index.into();
        let placed = Placed::new(volatility, self.0.as_of, index.calendar())?;
        Ok(self.change(|m| {
            m.swaptions.insert(index, Arc::new(placed));
        }))
    }

    pub(crate) fn swaptions(&self, index: RateIndex) -> Option<&Placed> {
        self.0.swaptions.get(&index).map(Arc::as_ref)
    }

    pub(crate) fn placed_swaptions(&self, index: RateIndex) -> Result<&Placed> {
        let found = self.swaptions(index);
        found.ok_or_else(|| Error::MissingVolatility(format!("swaps on {index}")))
    }

    /// The volatilities of swaps on an index as they were given.
    pub fn swaption_volatility_surface(
        &self,
        index: impl Into<RateIndex>,
    ) -> Result<&SwaptionVolatility> {
        Ok(&self.placed_swaptions(index.into())?.surface)
    }

    /// The volatility of a swap rate up to an expiry, at a strike. `forward` is the forward rate
    /// of that swap, which matters if strikes were given as distances from it, and for SABR models.
    pub fn swaption_volatility(
        &self,
        index: impl Into<RateIndex>,
        expiry: Date,
        length: Tenor,
        strike: f64,
        forward: f64,
    ) -> Result<f64> {
        let placed = self.placed_swaptions(index.into())?;
        finite("strike", strike).and(finite("forward", forward))?;
        if expiry < self.0.as_of {
            return Err(Error::OutOfRange(format!(
                "{expiry} is before the market date {}",
                self.0.as_of
            )));
        }
        let found = placed.locate(Lookup {
            expiry,
            length: swap_length(length)?,
            strike,
            forward,
        })?;
        Ok(found.level)
    }

    /// Changes every volatility given for swaps on an index, in the order of
    /// [`SwaptionVolatility::quotes`].
    pub fn with_swaption_volatility_quotes(
        &self,
        index: impl Into<RateIndex>,
        quotes: &[f64],
    ) -> Result<Self> {
        let index = index.into();
        let old = self.swaption_volatility_surface(index)?.clone();
        self.with_swaption_volatility(index, old.with_quotes(quotes)?)
    }

    /// Adds the same amount to every volatility given for swaps on an index.
    pub fn with_swaption_volatility_shift(
        &self,
        index: impl Into<RateIndex>,
        shift: f64,
    ) -> Result<Self> {
        let index = index.into();
        let old = self.swaption_volatility_surface(index)?.clone();
        self.with_swaption_volatility(index, old.with_shift(shift)?)
    }

    /// Adds the same amount to every volatility of an index, both those of its caps and those of its
    /// swaps, as far as the market has them.
    pub(crate) fn with_rate_volatility_shift(&self, index: RateIndex, shift: f64) -> Result<Self> {
        let (caps, swaps) = (
            self.0.caplets.contains_key(&index),
            self.0.swaptions.contains_key(&index),
        );
        let mut market = self.clone();
        if shift == 0.0 {
            return Ok(market);
        }
        if !caps && !swaps {
            return Err(Error::MissingVolatility(index.name().to_owned()));
        }
        if caps {
            market = market.with_caplet_volatility_shift(index, shift)?;
        }
        if swaps {
            market = market.with_swaption_volatility_shift(index, shift)?;
        }
        Ok(market)
    }

    /// Sets the correlation between two underlyings, such as shares, indices or
    /// exchange rates.
    ///
    /// It is that of the logarithms of their prices, for the price of a currency in the
    /// order in which the market quotes the [pair](crate::FxPair). See
    /// [`with_correlations`](Self::with_correlations) for what is checked.
    pub fn with_correlation(&self, first: &str, second: &str, value: f64) -> Result<Self> {
        self.with_correlations(&[(first, second, value)])
    }

    /// Sets several correlations at once.
    ///
    /// Correlations that no prices could have are an error: if two prices each move
    /// closely with a third, they must also move with each other. This is checked for
    /// every group of names of which all correlations are known, once all of these are
    /// set. To move from one set to another, change them in one call.
    ///
    /// ```
    /// use oxi_ito::{Date, Market};
    ///
    /// let market = Market::new(Date::new(2026, 3, 16)?);
    /// let market = market.with_correlations(&[("DAX", "SX5E", 0.95), ("DAX", "SPX", 0.7)])?;
    /// assert_eq!(market.correlation("SX5E", "DAX")?, 0.95);
    /// assert!(market.with_correlation("SX5E", "SPX", 0.2).is_err());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn with_correlations(&self, correlations: &[(&str, &str, f64)]) -> Result<Self> {
        let all = Arc::new(self.0.correlations.with(correlations)?);
        Ok(self.change(|m| m.correlations = all))
    }

    /// The correlation between two underlyings, in either order.
    pub fn correlation(&self, first: &str, second: &str) -> Result<f64> {
        let found = self.0.correlations.get(first, second);
        found.ok_or_else(|| Error::MissingCorrelation {
            first: first.to_owned(),
            second: second.to_owned(),
        })
    }

    /// All correlations that were set, each once, in alphabetical order.
    pub fn correlations(&self) -> impl Iterator<Item = (&str, &str, f64)> {
        self.0.correlations.pairs()
    }

    /// The evaluation date.
    pub fn as_of(&self) -> Date {
        self.0.as_of
    }

    /// Names of the curves, in alphabetical order.
    pub fn curve_names(&self) -> impl Iterator<Item = &str> {
        self.0.curves.keys().map(String::as_str)
    }

    /// A curve by name, solved now if it has not been already.
    pub fn curve(&self, name: &str) -> Result<&DiscountCurve> {
        match self.source(name)? {
            Source::Given(curve) => Ok(curve),
            Source::Quoted(quoted) => Ok(self.solve(name, quoted)?.curve()),
        }
    }

    /// Quote labels and values of a curve built from quotes.
    pub fn quotes(&self, curve: &str) -> Result<Vec<(String, f64)>> {
        let c = self.quoted(curve)?;
        let labels = c.inputs().iter().map(ToString::to_string);
        Ok(labels.zip(c.quotes.iter().copied()).collect())
    }

    /// One quote of a curve.
    pub fn quote(&self, curve: &str, label: &str) -> Result<f64> {
        let c = self.quoted(curve)?;
        Ok(c.quotes[position(c, curve, label)?])
    }

    /// The rate of an index fixed on a given day.
    ///
    /// Past rates come from fixings and future ones from the curve named after
    /// the index. Today's is forecast unless its fixing is present.
    pub fn rate(&self, index: impl Into<RateIndex>, fixing_date: Date) -> Result<f64> {
        let index = index.into();
        index.check_open(fixing_date)?;
        if fixing_date <= self.0.as_of {
            let known = self.fixings(index).and_then(|f| f.get(&fixing_date));
            match known {
                Some(&rate) => return Ok(rate),
                None if fixing_date == self.0.as_of => {}
                None => {
                    return Err(Error::MissingFixing {
                        index: index.name().to_owned(),
                        date: fixing_date,
                    });
                }
            }
        }
        let curve = self.curve(index.name())?;
        let start = index.value_date(fixing_date)?;
        let end = index.maturity_date(start)?;
        let growth = curve.discount(start)? / curve.discount(end)?;
        Ok((growth - 1.0) / index.day_count().year_fraction(start, end))
    }

    /// Names of the underlyings, in alphabetical order.
    pub fn underlying_names(&self) -> impl Iterator<Item = &str> {
        self.0.underlyings.keys().map(String::as_str)
    }

    /// An underlying by name.
    pub fn underlying(&self, name: &str) -> Result<&Underlying> {
        let found = self.0.underlyings.get(name);
        found.ok_or_else(|| Error::MissingUnderlying(name.to_owned()))
    }

    /// The price agreed today for an underlying to be delivered on a date. For a
    /// currency option this is not its expiry but its delivery date, which is
    /// [`FxPair::spot_date`](crate::FxPair::spot_date) of the expiry.
    pub fn forward(&self, underlying: &str, date: Date) -> Result<f64> {
        let found = self.underlying(underlying)?;
        let growth = |date| -> Result<f64> {
            let discount = found.discount_from_spot(self, found.discount_curve(), date)?;
            Ok(found.dividend_discount(self, date)? / discount)
        };
        let whole = growth(date)?;
        let mut forward = found.spot() * whole;
        for (paid, amount) in found.cash_dividends_between(self.0.as_of, date) {
            forward -= amount * whole / growth(paid)?;
        }
        if forward <= 0.0 {
            return Err(Error::invalid(format!(
                "the cash dividends of {underlying:?} up to {date} are worth more than its price"
            )));
        }
        Ok(forward)
    }

    /// The forward price on which an option that expires on a date depends.
    pub(crate) fn option_forward(&self, underlying: &str, expiry: Date) -> Result<f64> {
        let settlement = self.underlying(underlying)?.settlement(expiry)?;
        self.forward(underlying, settlement)
    }

    /// The volatility of an underlying as it was given.
    pub fn volatility_surface(&self, underlying: &str) -> Result<&Volatility> {
        Ok(&self.surface(underlying)?.volatility)
    }

    fn surface(&self, underlying: &str) -> Result<&Surface> {
        let found = self.0.volatilities.get(underlying);
        found.ok_or_else(|| Error::MissingVolatility(underlying.to_owned()))
    }

    /// The volatility of an underlying up to an expiry, at a strike or, without
    /// one, at the forward.
    pub fn volatility(&self, underlying: &str, expiry: Date, strike: Option<f64>) -> Result<f64> {
        if let Some(strike) = strike
            && !(strike > 0.0 && strike.is_finite())
        {
            return Err(Error::invalid(format!(
                "strike must be above zero, got {strike}"
            )));
        }
        let quotes = self.volatility_surface(underlying)?.values();
        let forward = || self.option_forward(underlying, expiry);
        let kept = self.kept(underlying);
        self.volatility_in(underlying, expiry, strike, quotes, false, &forward, &kept)
    }

    /// Share of the price of an underlying that is not paid out by the settlement
    /// of an expiry.
    pub(crate) fn kept(&self, underlying: &str) -> impl Fn(Date) -> Result<f64> {
        move |expiry| {
            let found = self.underlying(underlying)?;
            found.dividend_discount(self, found.settlement(expiry)?)
        }
    }

    /// [`volatility`](Self::volatility) in any number type. `lift` says whether
    /// the arguments carry derivatives.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn volatility_in<T: Real>(
        &self,
        underlying: &str,
        expiry: Date,
        strike: Option<f64>,
        quotes: &[T],
        lift: bool,
        forward: &dyn Fn() -> Result<T>,
        kept: &dyn Fn(Date) -> Result<T>,
    ) -> Result<T> {
        let surface = self.surface(underlying)?;
        let query = self.query(
            (underlying, surface),
            expiry,
            strike,
            quotes,
            lift,
            forward,
            kept,
        )?;
        surface.volatility.at(&query)
    }

    /// Volatilities at all strikes up to an expiry, in any number type.
    pub(crate) fn volatility_slice<'a, T: Real>(
        &'a self,
        underlying: &str,
        expiry: Date,
        quotes: &'a [T],
        lift: bool,
        forward: &dyn Fn() -> Result<T>,
        kept: &dyn Fn(Date) -> Result<T>,
    ) -> Result<Slice<'a, T>> {
        let surface = self.surface(underlying)?;
        let query = self.query(
            (underlying, surface),
            expiry,
            None,
            quotes,
            lift,
            forward,
            kept,
        )?;
        surface.volatility.slice(&query)
    }

    #[allow(clippy::too_many_arguments)]
    fn query<'a, 'f, T: Real>(
        &'a self,
        (underlying, surface): (&str, &'a Surface),
        expiry: Date,
        strike: Option<f64>,
        quotes: &'a [T],
        lift: bool,
        forward: &'f dyn Fn() -> Result<T>,
        kept: &'f dyn Fn(Date) -> Result<T>,
    ) -> Result<Query<'a, 'f, T>> {
        let as_of = self.0.as_of;
        if expiry < as_of {
            return Err(Error::OutOfRange(format!(
                "expiry {expiry} is before the market date {as_of}"
            )));
        }
        Ok(Query {
            as_of,
            expiry,
            strike,
            forward,
            kept,
            quotes,
            solved: self.solved(underlying, surface, lift)?,
        })
    }

    fn solved<'a>(
        &'a self,
        underlying: &str,
        surface: &'a Surface,
        lift: bool,
    ) -> Result<Solved<'a>> {
        if !surface.volatility.needs_solving() {
            return Ok(Solved::AsQuoted);
        }
        let found = surface.solved.get_or_init(|| {
            let kept = self.kept(underlying);
            surface.volatility.solve(self.0.as_of, &kept)
        });
        let found = found.as_ref().map_err(Clone::clone)?;
        Ok(if lift {
            Solved::Moving(found)
        } else {
            Solved::Fixed(found)
        })
    }

    /// Strikes at one of the expiries for which volatilities were given.
    pub(crate) fn volatility_strikes(&self, underlying: &str, expiry: Date) -> Result<Vec<f64>> {
        let surface = self.surface(underlying)?;
        surface.volatility.strikes(&Query {
            as_of: self.0.as_of,
            expiry,
            strike: None,
            forward: &|| self.option_forward(underlying, expiry),
            kept: &self.kept(underlying),
            quotes: surface.volatility.values(),
            solved: self.solved(underlying, surface, false)?,
        })
    }

    /// The strike at which an option has a delta of a given size, such as 0.25,
    /// at the volatility of that strike.
    ///
    /// ```
    /// use oxi_ito::{Date, DayCount, DeltaConvention, DiscountCurve, Market, OptionKind};
    /// use oxi_ito::{EuropeanOption, FxPair, Underlying, Volatility};
    ///
    /// let today = Date::new(2026, 3, 16)?;
    /// let flat = |rate| DiscountCurve::flat(today, rate, DayCount::Actual365Fixed);
    /// let market = Market::new(today)
    ///     .with_curve("EUR", flat(0.021)?)
    ///     .with_curve("USD", flat(0.036)?)
    ///     .with_underlying("EURUSD", Underlying::fx("EURUSD".parse()?, 1.17, "EUR", "USD")?)
    ///     .with_volatility("EURUSD", Volatility::flat(0.075)?)?;
    ///
    /// let (expiry, spot) = (Date::new(2026, 6, 16)?, DeltaConvention::Spot);
    /// let strike = market.strike_for_delta("EURUSD", OptionKind::Put, 0.25, expiry, spot)?;
    /// let put = EuropeanOption::new("EURUSD", OptionKind::Put, strike, expiry)?;
    /// assert!((put.quoted_delta(&market, spot)? + 0.25).abs() < 1e-12);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn strike_for_delta(
        &self,
        underlying: &str,
        kind: OptionKind,
        delta: f64,
        expiry: Date,
        convention: DeltaConvention,
    ) -> Result<f64> {
        if expiry <= self.0.as_of {
            return Err(Error::OutOfRange(format!(
                "strikes for a delta need an expiry after {}, got {expiry}",
                self.0.as_of
            )));
        }
        let mut paid = (self.underlying(underlying)?).cash_dividends_between(self.0.as_of, expiry);
        if paid.next().is_some() {
            return Err(Error::Unsupported(format!(
                "deltas are quoted without cash dividends, but {underlying:?} pays some"
            )));
        }
        let forward = self.option_forward(underlying, expiry)?;
        let kept = self.kept(underlying)(expiry)?;
        let root = self.volatility_years(underlying, expiry).sqrt();
        let mut strike = forward;
        for _ in 0..200 {
            let deviation = self.volatility(underlying, expiry, Some(strike))? * root;
            let next = forward * exp(convention.strike(kind, delta, deviation, kept)?);
            if (next - strike).abs() <= 1e-14 * forward {
                return Ok(next);
            }
            strike = next;
        }
        Err(Error::NoConvergence(format!(
            "found no strike with a delta of {delta} for {expiry}"
        )))
    }

    /// Years to an expiry, as the volatility of an underlying measures them.
    pub(crate) fn volatility_years(&self, underlying: &str, expiry: Date) -> f64 {
        match self.0.volatilities.get(underlying) {
            Some(surface) => surface.volatility.years(self.0.as_of, expiry),
            None => DayCount::Actual365Fixed.year_fraction(self.0.as_of, expiry),
        }
    }

    pub(crate) fn fixings(&self, index: RateIndex) -> Option<&Fixings> {
        self.0.fixings.get(&index).map(Arc::as_ref)
    }

    /// Number of quotes of a curve, or an error if it has none.
    pub(crate) fn quote_count(&self, name: &str) -> Result<usize> {
        match self.source(name)? {
            Source::Quoted(c) => Ok(c.quotes.len()),
            Source::Given(_) => Err(Error::Unsupported(format!(
                "the {name:?} curve was not built from quotes, so it has no quote sensitivities"
            ))),
        }
    }

    /// A curve carrying derivatives with respect to the quotes of `source`, or
    /// `None` if it does not depend on them.
    pub(crate) fn lifted(&self, name: &str, source: &str) -> Result<Option<&Blocks>> {
        let Source::Quoted(quoted) = self.source(name)? else {
            return Ok(None);
        };
        if name == source {
            return self.solve(name, quoted)?.own().map(Some);
        }
        let Some(discount) = self.0.discount_name(name) else {
            return Ok(None);
        };
        match self.lifted(discount, source)? {
            Some(moved) => self.solve(name, quoted)?.through(source, moved).map(Some),
            None => Ok(None),
        }
    }

    fn source(&self, name: &str) -> Result<&Source> {
        let found = self.0.curves.get(name);
        found.ok_or_else(|| Error::MissingCurve(name.to_owned()))
    }

    fn quoted(&self, name: &str) -> Result<&Arc<QuotedCurve>> {
        match self.source(name)? {
            Source::Quoted(c) => Ok(c),
            Source::Given(_) => Err(Error::invalid(format!(
                "the {name:?} curve was not built from quotes"
            ))),
        }
    }

    fn solve<'a>(&'a self, name: &str, c: &'a QuotedCurve) -> Result<&'a BuiltCurve> {
        let built = c.built.get_or_init(|| {
            let discount = match self.0.discount_name(name) {
                Some(d) => Some(self.curve(d)?.clone()),
                None => None,
            };
            let plan = c.plan.get_or_init(|| {
                let fixings = self.fixings(c.spec.index());
                let discount = discount.as_ref().map(clock);
                CurvePlan::new(&c.spec, self.0.as_of, fixings, discount).map(Arc::new)
            });
            let mut others = Vec::new();
            let mut next = self.0.discount_name(name);
            while let Some(other) = next {
                others.push(other.to_owned());
                next = self.0.discount_name(other);
            }
            BuiltCurve::new(plan.clone()?, &c.quotes, discount, others)
        });
        built.as_ref().map_err(Clone::clone)
    }
}

/// Splits labelled quotes into instruments and values.
fn read_quotes(quotes: &[(&str, f64)]) -> Result<(Vec<CurveInput>, Vec<f64>)> {
    let inputs = quotes.iter().map(|q| q.0.parse()).collect::<Result<_>>()?;
    Ok((inputs, quotes.iter().map(|q| q.1).collect()))
}

fn position(curve: &QuotedCurve, name: &str, label: &str) -> Result<usize> {
    let wanted = label.to_ascii_uppercase();
    let mut labels = curve.inputs().iter().map(ToString::to_string);
    labels
        .position(|l| l == wanted)
        .ok_or_else(|| Error::MissingQuote {
            curve: name.to_owned(),
            quote: label.to_owned(),
        })
}

fn check_quotes(inputs: &[CurveInput], quotes: &[f64]) -> Result<()> {
    if quotes.len() != inputs.len() {
        return Err(Error::invalid(format!(
            "expected {} quotes, got {}",
            inputs.len(),
            quotes.len()
        )));
    }
    for (input, &quote) in inputs.iter().zip(quotes) {
        finite(&format!("quote {input}"), quote)?;
    }
    Ok(())
}
