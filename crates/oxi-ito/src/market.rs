// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, OnceLock};

use oxi_ito_time::{Date, DayCount};

use crate::bootstrap::{Blocks, BuiltCurve, CurvePlan, quoted_clock};
use crate::engine::clock;
use crate::error::finite;
use crate::plan::Clock;
use crate::{
    CurveInput, CurveSpec, DiscountCurve, Error, OisCurve, OvernightIndex, RateIndex, Result,
    TermCurve, TermIndex, Underlying, Volatility,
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

#[derive(Clone)]
struct Data {
    as_of: Date,
    curves: BTreeMap<String, Source>,
    fixings: BTreeMap<RateIndex, Arc<Fixings>>,
    underlyings: BTreeMap<String, Underlying>,
    volatilities: BTreeMap<String, Volatility>,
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
            underlyings: BTreeMap::new(),
            volatilities: BTreeMap::new(),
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

    /// Adds or replaces an underlying. Its curves can be added later.
    pub fn with_underlying(&self, name: impl Into<String>, underlying: Underlying) -> Self {
        self.change(|m| {
            m.underlyings.insert(name.into(), underlying);
        })
    }

    /// Changes the spot price of an underlying.
    pub fn with_spot(&self, name: &str, spot: f64) -> Result<Self> {
        let moved = self.underlying(name)?.clone().with_spot(spot)?;
        Ok(self.with_underlying(name, moved))
    }

    /// Adds or replaces the volatility of an underlying.
    ///
    /// Expiries must be after the evaluation date, and total variance must not
    /// fall from one to the next.
    pub fn with_volatility(
        &self,
        underlying: impl Into<String>,
        volatility: Volatility,
    ) -> Result<Self> {
        volatility.check_from(self.0.as_of)?;
        Ok(self.change(|m| {
            m.volatilities.insert(underlying.into(), volatility);
        }))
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

    /// The price agreed today for an underlying to be delivered on a date.
    pub fn forward(&self, underlying: &str, date: Date) -> Result<f64> {
        let found = self.underlying(underlying)?;
        let growth = self.curve(found.discount_curve())?.discount(date)?;
        Ok(found.spot() * found.dividend_discount(self, date)? / growth)
    }

    /// The volatility of an underlying up to an expiry.
    pub fn volatility(&self, underlying: &str, expiry: Date) -> Result<f64> {
        if expiry < self.0.as_of {
            return Err(Error::OutOfRange(format!(
                "expiry {expiry} is before the market date {}",
                self.0.as_of
            )));
        }
        let found = self.0.volatilities.get(underlying);
        let found = found.ok_or_else(|| Error::MissingVolatility(underlying.to_owned()))?;
        found.at(self.0.as_of, expiry)
    }

    /// Years to an expiry, as the volatility of an underlying measures them.
    pub(crate) fn volatility_years(&self, underlying: &str, expiry: Date) -> f64 {
        match self.0.volatilities.get(underlying) {
            Some(volatility) => volatility.years(self.0.as_of, expiry),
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
