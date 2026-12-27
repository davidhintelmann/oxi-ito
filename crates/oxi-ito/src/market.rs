// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, OnceLock};

use oxi_ito_time::Date;

use crate::bootstrap::{BuiltCurve, CurvePlan, check_input};
use crate::error::finite;
use crate::{DiscountCurve, Error, OisCurve, OvernightIndex, RateIndex, Result};

/// Published rates of one index by date.
pub(crate) type Fixings = BTreeMap<Date, f64>;

/// A curve defined by quotes, solved the first time it is needed.
struct QuotedCurve {
    spec: Arc<OisCurve>,
    quotes: Vec<f64>,
    // Shared between snapshots that differ only in quotes.
    plan: Arc<OnceLock<Result<Arc<CurvePlan>>>>,
    built: OnceLock<Result<BuiltCurve>>,
}

impl QuotedCurve {
    fn new(spec: Arc<OisCurve>, quotes: Vec<f64>) -> Self {
        Self {
            spec,
            quotes,
            plan: Arc::default(),
            built: OnceLock::new(),
        }
    }
}

#[derive(Clone)]
enum Source {
    Given(DiscountCurve),
    Quoted(Arc<QuotedCurve>),
}

#[derive(Clone)]
struct Data {
    as_of: Date,
    curves: BTreeMap<String, Source>,
    fixings: BTreeMap<RateIndex, Arc<Fixings>>,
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
        }))
    }

    fn change(&self, edit: impl FnOnce(&mut Data)) -> Self {
        let mut data = Data::clone(&self.0);
        edit(&mut data);
        Self(Arc::new(data))
    }

    fn with_source(&self, name: String, source: Source) -> Self {
        self.change(|m| {
            m.curves.insert(name, source);
        })
    }

    /// Adds or replaces a ready-made curve.
    pub fn with_curve(&self, name: impl Into<String>, curve: DiscountCurve) -> Self {
        self.with_source(name.into(), Source::Given(curve))
    }

    /// Adds or replaces the curve of an overnight index, from quotes labelled
    /// `ON`, `TN` or with a swap tenor. The curve takes the index's name.
    ///
    /// For other settings, use [`with_quoted_curve`](Self::with_quoted_curve).
    pub fn with_ois_curve(&self, index: OvernightIndex, quotes: &[(&str, f64)]) -> Result<Self> {
        let inputs = quotes.iter().map(|q| q.0.parse()).collect::<Result<_>>()?;
        let rates = quotes.iter().map(|q| q.1).collect();
        self.with_quoted_curve(index.name(), OisCurve::new(index, inputs)?, rates)
    }

    /// Adds or replaces a curve to be solved from quotes, one per input.
    ///
    /// Solving happens on first use, so quotes that cannot be fitted are
    /// reported then.
    pub fn with_quoted_curve(
        &self,
        name: impl Into<String>,
        spec: OisCurve,
        quotes: Vec<f64>,
    ) -> Result<Self> {
        for &input in spec.inputs() {
            check_input(input)?;
        }
        check_quotes(&spec, &quotes)?;
        let curve = QuotedCurve::new(Arc::new(spec), quotes);
        Ok(self.with_source(name.into(), Source::Quoted(Arc::new(curve))))
    }

    /// Changes one quote.
    pub fn with_quote(&self, curve: &str, label: &str, rate: f64) -> Result<Self> {
        let old = self.quoted(curve)?;
        let mut quotes = old.quotes.clone();
        quotes[position(old, curve, label)?] = rate;
        self.with_quotes(curve, quotes)
    }

    /// Changes every quote of a curve, given in the curve's own order.
    pub fn with_quotes(&self, curve: &str, quotes: Vec<f64>) -> Result<Self> {
        let old = self.quoted(curve)?;
        check_quotes(&old.spec, &quotes)?;
        let new = QuotedCurve {
            spec: old.spec.clone(),
            quotes,
            plan: old.plan.clone(),
            built: OnceLock::new(),
        };
        Ok(self.with_source(curve.to_owned(), Source::Quoted(Arc::new(new))))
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
            for source in m.curves.values_mut() {
                if let Source::Quoted(c) = source
                    && index == c.spec.index().into()
                {
                    let new = QuotedCurve::new(c.spec.clone(), c.quotes.clone());
                    *c = Arc::new(new);
                }
            }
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
            Source::Quoted(quoted) => Ok(self.solve(quoted)?.curve()),
        }
    }

    /// Quote labels and rates of a curve built from quotes.
    pub fn quotes(&self, curve: &str) -> Result<Vec<(String, f64)>> {
        let c = self.quoted(curve)?;
        let labels = c.spec.inputs().iter().map(ToString::to_string);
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

    pub(crate) fn fixings(&self, index: RateIndex) -> Option<&Fixings> {
        self.0.fixings.get(&index).map(Arc::as_ref)
    }

    /// The solved form of a quoted curve, or `None` for a ready-made one.
    pub(crate) fn built(&self, name: &str) -> Result<Option<&BuiltCurve>> {
        match self.source(name)? {
            Source::Given(_) => Ok(None),
            Source::Quoted(quoted) => self.solve(quoted).map(Some),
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

    fn solve<'a>(&'a self, c: &'a QuotedCurve) -> Result<&'a BuiltCurve> {
        let built = c.built.get_or_init(|| {
            let plan = c.plan.get_or_init(|| {
                let fixings = self.fixings(c.spec.index().into());
                CurvePlan::new(&c.spec, self.0.as_of, fixings).map(Arc::new)
            });
            BuiltCurve::new(plan.clone()?, &c.quotes)
        });
        built.as_ref().map_err(Clone::clone)
    }
}

fn position(curve: &QuotedCurve, name: &str, label: &str) -> Result<usize> {
    let wanted = label.to_ascii_uppercase();
    let mut labels = curve.spec.inputs().iter().map(ToString::to_string);
    labels
        .position(|l| l == wanted)
        .ok_or_else(|| Error::MissingQuote {
            curve: name.to_owned(),
            quote: label.to_owned(),
        })
}

fn check_quotes(spec: &OisCurve, quotes: &[f64]) -> Result<()> {
    if quotes.len() != spec.inputs().len() {
        return Err(Error::invalid(format!(
            "expected {} quotes, got {}",
            spec.inputs().len(),
            quotes.len()
        )));
    }
    for (input, &quote) in spec.inputs().iter().zip(quotes) {
        finite(&format!("quote {input}"), quote)?;
    }
    Ok(())
}
