// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. Behaviour follows QuantLib's BlackConstantVol,
// BlackVarianceCurve and BlackVarianceSurface.

use std::fmt;
use std::sync::Arc;

use oxi_ito_math::{Reach, Real, Spline};
use oxi_ito_time::{Date, DayCount};

use crate::curve::additive;
use crate::heston::{self, Heston};
use crate::smile::{DeltaSurface, Solved};
use crate::{Butterfly, DeltaSmile, Error, Result};

/// A volatility surface supplied by the user.
pub trait CustomVolatility: Send + Sync + fmt::Debug {
    /// Volatility up to an expiry `years` after the market's date, at a strike.
    fn volatility(&self, years: f64, strike: f64) -> Result<f64>;
}

/// User code with the same amount added everywhere.
#[derive(Debug)]
struct Shifted {
    inner: Arc<dyn CustomVolatility>,
    shift: f64,
}

impl CustomVolatility for Shifted {
    fn volatility(&self, years: f64, strike: f64) -> Result<f64> {
        Ok(self.inner.volatility(years, strike)? + self.shift)
    }
}

#[derive(Debug, Clone)]
enum Shape {
    Flat,
    Term(Arc<[Date]>),
    Strikes {
        rows: Arc<[(Date, Vec<f64>)]>,
        cubic: bool,
    },
    Delta(Arc<DeltaSurface>),
    Custom(Arc<dyn CustomVolatility>),
    /// The quotes are the parameters.
    Heston,
}

/// How uncertain the price of an underlying is, by expiry and strike.
///
/// Volatilities are per square root of a year: 0.2 is 20%. Time runs from the
/// market's date and is measured in ACT/365F unless
/// [`with_day_count`](Self::with_day_count) says otherwise. Between expiries,
/// total variance $\sigma^2 T$ is linear in time.
///
/// ```
/// use oxi_ito::{Date, Market, Volatility};
///
/// let market = Market::new(Date::new(2026, 3, 16)?).with_volatility(
///     "ACME",
///     Volatility::by_expiry(&[(Date::new(2026, 6, 19)?, 0.31), (Date::new(2027, 3, 19)?, 0.27)])?,
/// )?;
/// let between = market.volatility("ACME", Date::new(2026, 12, 18)?, None)?;
/// assert!(between > 0.27 && between < 0.31);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct Volatility {
    shape: Shape,
    quotes: Arc<[f64]>,
    day_count: DayCount,
    extrapolate: bool,
    /// A model without jumps of how volatility moves, and how much of that to use.
    blend: Option<(Heston, f64)>,
}

/// What a volatility may depend on besides its own quotes.
pub(crate) struct Query<'a, 'f, T> {
    pub(crate) as_of: Date,
    pub(crate) expiry: Date,
    /// The forward's own price if not given.
    pub(crate) strike: Option<f64>,
    pub(crate) forward: &'f dyn Fn() -> Result<T>,
    /// Share of the underlying's price not paid out by the settlement of an
    /// expiry.
    pub(crate) kept: &'f dyn Fn(Date) -> Result<T>,
    pub(crate) quotes: &'a [T],
    pub(crate) solved: Solved<'a>,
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

pub(crate) fn check_order(expiries: impl Iterator<Item = Date>) -> Result<()> {
    let expiries: Vec<Date> = expiries.collect();
    if expiries.is_empty() {
        return Err(Error::invalid("give a volatility for at least one expiry"));
    }
    if let Some(pair) = expiries.windows(2).find(|w| w[0] >= w[1]) {
        return Err(Error::invalid(format!(
            "expiries must increase, but {} comes before {}",
            pair[0], pair[1]
        )));
    }
    Ok(())
}

impl Volatility {
    fn build(shape: Shape, quotes: Vec<f64>) -> Self {
        Self {
            shape,
            quotes: quotes.into(),
            day_count: DayCount::Actual365Fixed,
            extrapolate: false,
            blend: None,
        }
    }

    /// One volatility for every expiry and strike.
    pub fn flat(volatility: f64) -> Result<Self> {
        Ok(Self::build(Shape::Flat, vec![check(volatility)?]))
    }

    /// A volatility for each of several expiries, at every strike.
    ///
    /// The first volatility also applies to earlier expiries.
    pub fn by_expiry(volatilities: &[(Date, f64)]) -> Result<Self> {
        for &(_, volatility) in volatilities {
            check(volatility)?;
        }
        check_order(volatilities.iter().map(|v| v.0))?;
        let dates = volatilities.iter().map(|v| v.0).collect();
        let quotes = volatilities.iter().map(|v| v.1).collect();
        Ok(Self::build(Shape::Term(dates), quotes))
    }

    /// Volatilities by strike for each of several expiries.
    ///
    /// Each expiry can have its own strikes. Between two of them, variance follows
    /// a straight line, or a natural cubic spline after
    /// [`with_cubic_strikes`](Self::with_cubic_strikes). Beyond the first and last
    /// strike, variance follows its slope there, which fades over about one standard
    /// deviation of the price. A single strike gives the same volatility everywhere.
    ///
    /// ```
    /// use oxi_ito::{Date, Market, Volatility};
    ///
    /// let expiry = Date::new(2026, 6, 19)?;
    /// let smile = vec![(90.0, 0.29), (100.0, 0.25), (110.0, 0.23)];
    /// let market = Market::new(Date::new(2026, 3, 16)?)
    ///     .with_volatility("ACME", Volatility::by_strike(&[(expiry, smile)])?)?;
    /// assert_eq!(market.volatility("ACME", expiry, Some(90.0))?, 0.29);
    /// let beyond = market.volatility("ACME", expiry, Some(80.0))?;
    /// assert!(beyond > 0.31 && beyond < 0.33);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn by_strike(smiles: &[(Date, Vec<(f64, f64)>)]) -> Result<Self> {
        check_order(smiles.iter().map(|s| s.0))?;
        let (mut rows, mut quotes) = (Vec::new(), Vec::new());
        for (expiry, smile) in smiles {
            let strikes: Vec<f64> = smile.iter().map(|p| p.0).collect();
            let positive = strikes.iter().all(|&k| k > 0.0 && k.is_finite());
            if strikes.is_empty() || !positive || strikes.windows(2).any(|w| w[0] >= w[1]) {
                return Err(Error::invalid(format!(
                    "strikes must be above zero and increase, got {strikes:?} for {expiry}"
                )));
            }
            for &(_, volatility) in smile {
                quotes.push(check(volatility)?);
            }
            rows.push((*expiry, strikes));
        }
        let rows = rows.into();
        Ok(Self::build(Shape::Strikes { rows, cubic: false }, quotes))
    }

    /// Volatilities by delta for each of several expiries, as currency options are
    /// quoted.
    ///
    /// Strikes follow from the deltas, so they move with the forward. Between
    /// strikes, volatility is a natural cubic spline. Beyond the outermost deltas its
    /// slope fades over about one standard deviation of the price. Between expiries, the volatility at each delta is
    /// interpolated. Butterflies are read as brokers quote them unless
    /// [`with_butterfly`](Self::with_butterfly) says otherwise.
    ///
    /// ```
    /// use oxi_ito::{Date, DeltaSmile, FxPair, Volatility};
    ///
    /// let pair: FxPair = "EURUSD".parse()?;
    /// let today = Date::new(2026, 3, 16)?;
    /// let mut smiles = Vec::new();
    /// for (tenor, money, reversal, butterfly) in
    ///     [("1M", 0.0725, -0.0045, 0.0017), ("1Y", 0.0765, -0.0070, 0.0023)]
    /// {
    ///     let expiry = pair.expiry_date(today, tenor.parse()?)?;
    ///     let convention = pair.delta_convention(today, expiry)?;
    ///     smiles.push(DeltaSmile::new(expiry, convention, money, &[(0.25, reversal, butterfly)]));
    /// }
    /// let volatility = Volatility::by_delta(&smiles)?;
    /// assert_eq!(volatility.quotes()[1], ("2026-04-16 25RR".to_owned(), -0.0045));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn by_delta(smiles: &[DeltaSmile]) -> Result<Self> {
        check_order(smiles.iter().map(|s| s.expiry))?;
        let (surface, quotes) = DeltaSurface::new(smiles)?;
        let volatility = Self::build(Shape::Delta(surface.into()), quotes);
        volatility.check_quotes(&volatility.quotes)?;
        Ok(volatility)
    }

    /// A surface computed by user code.
    pub fn custom(surface: Arc<dyn CustomVolatility>) -> Self {
        Self::build(Shape::Custom(surface), Vec::new())
    }

    /// A price whose variance moves at random, and which can jump.
    ///
    /// Where other surfaces hold a volatility for each strike and expiry, this one is a
    /// model of the price. European options, digital options and variance swaps are worth
    /// what the model says, and [`Market::volatility`](crate::Market::volatility) gives the
    /// volatility that belongs to such a price. Options that depend on the path of the
    /// price have no closed form under this model and are an [`Error::Unsupported`].
    ///
    /// The quotes are the parameters of the model, from which sensitivities follow.
    pub fn heston(model: Heston) -> Result<Self> {
        let quotes = model.quotes();
        heston::check(&quotes)?;
        Ok(Self::build(Shape::Heston, quotes))
    }

    /// The model, if it is one of [`heston`](Self::heston).
    pub fn heston_model(&self) -> Option<Heston> {
        self.is_model().then(|| Heston::from_quotes(&self.quotes))
    }

    /// Lets volatility move at random as in a Heston model, scaled so that European options stay
    /// worth what this surface says (stochastic local volatility).
    ///
    /// The price then has the volatility $L(S, t) \sqrt{v}$, where $v$ is the variance of the
    /// model and the leverage $L$ is found from the surface. `mixing` is the share of the
    /// model's volatility of variance to use. With 0, all moves of volatility come from the
    /// price, which is local volatility. With 1 and a model fitted to the surface, nearly all of
    /// them come from the model. Barrier options and touches depend on it most, and their
    /// quotes are what it is usually chosen by.
    ///
    /// Options that depend on more than the price at expiry use this: American, Bermudan and
    /// barrier options by [finite differences](crate::FiniteDifferenceEngine), and all by
    /// [simulation](crate::MonteCarloEngine). The model needs a variance above zero today and no
    /// jumps. Sensitivities to volatilities hold its parameters.
    ///
    /// ```
    /// use oxi_ito::{Date, Heston, Volatility};
    ///
    /// let smile = vec![(80.0, 0.27), (100.0, 0.22), (120.0, 0.19)];
    /// let model = Heston {
    ///     initial_variance: 0.05,
    ///     mean_reversion: 1.5,
    ///     long_term_variance: 0.05,
    ///     volatility_of_variance: 0.6,
    ///     correlation: -0.6,
    ///     jumps: None,
    /// };
    /// let volatility = Volatility::by_strike(&[(Date::new(2027, 3, 19)?, smile)])?
    ///     .with_random_variance(model, 0.5)?;
    /// assert_eq!(volatility.random_variance(), Some((model, 0.5)));
    /// # Ok::<(), oxi_ito::Error>(())
    /// ```
    pub fn with_random_variance(mut self, model: Heston, mixing: f64) -> Result<Self> {
        if self.is_model() {
            return Err(Error::invalid(
                "a Heston model already has a random variance; give volatilities instead",
            ));
        }
        if !(0.0..=1.0).contains(&mixing) {
            return Err(Error::invalid(format!(
                "mixing must be between 0 and 1, got {mixing}"
            )));
        }
        heston::check(&model.quotes())?;
        if model.jumps.is_some() {
            return Err(Error::Unsupported(
                "jumps cannot be combined with volatilities of a surface; fit a model without \
                 jumps"
                    .to_owned(),
            ));
        }
        if model.initial_variance <= 0.0 {
            return Err(Error::invalid(
                "the variance of the model must be above zero today",
            ));
        }
        self.blend = Some((model, mixing));
        Ok(self)
    }

    /// The model and the share of its volatility of variance given to
    /// [`with_random_variance`](Self::with_random_variance).
    pub fn random_variance(&self) -> Option<(Heston, f64)> {
        self.blend
    }

    /// Joins the strikes of [`by_strike`](Self::by_strike) by a smooth curve.
    pub fn with_cubic_strikes(mut self) -> Result<Self> {
        let Shape::Strikes { cubic, .. } = &mut self.shape else {
            return Err(Error::invalid("only volatilities by strike can be cubic"));
        };
        *cubic = true;
        Ok(self)
    }

    /// Says what the butterflies of [`by_delta`](Self::by_delta) mean.
    pub fn with_butterfly(mut self, butterfly: Butterfly) -> Result<Self> {
        let Shape::Delta(surface) = &mut self.shape else {
            return Err(Error::invalid("only volatilities by delta use butterflies"));
        };
        Arc::make_mut(surface).butterfly = butterfly;
        Ok(self)
    }

    /// Measures time with another day count.
    pub fn with_day_count(mut self, day_count: DayCount) -> Result<Self> {
        self.day_count = additive(day_count)?;
        Ok(self)
    }

    /// Allows expiries after the last one given, at its volatilities.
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
        self.check_quotes(quotes)?;
        self.quotes = quotes.into();
        Ok(self)
    }

    /// Adds the same amount to every volatility given.
    ///
    /// Between quotes, volatility changes by nearly the same amount, because it is
    /// variance that is interpolated. User code changes by exactly that everywhere.
    /// Smiles by delta keep their risk reversals and butterflies. In a
    /// [`heston`](Self::heston) model, the square roots of both variances change.
    pub fn with_shift(self, shift: f64) -> Result<Self> {
        crate::error::finite("volatility shift", shift)?;
        if let Shape::Custom(inner) = &self.shape {
            let inner = inner.clone();
            return Ok(Self {
                shape: Shape::Custom(Arc::new(Shifted { inner, shift })),
                ..self
            });
        }
        if self.is_model() {
            if [0, 2]
                .iter()
                .any(|&i: &usize| self.quotes[i].sqrt() + shift < 0.0)
            {
                return Err(Error::invalid(format!(
                    "a shift of {shift} makes a volatility negative"
                )));
            }
            let quotes = heston::shift(&self.quotes, shift);
            return self.with_quotes(&quotes);
        }
        // At the money, followed by a reversal and a butterfly for each level.
        let every = match &self.shape {
            Shape::Delta(surface) => 1 + 2 * surface.levels.len(),
            _ => 1,
        };
        let mut quotes = self.quotes.to_vec();
        for quote in quotes.iter_mut().step_by(every) {
            *quote += shift;
        }
        self.with_quotes(&quotes)
    }

    fn check_quotes(&self, quotes: &[f64]) -> Result<()> {
        if self.is_model() {
            return heston::check(quotes);
        }
        if matches!(self.shape, Shape::Delta(_)) {
            // Risk reversals and butterflies can be negative.
            for &quote in quotes {
                crate::error::finite("volatility quote", quote)?;
            }
            return Ok(());
        }
        quotes.iter().try_for_each(|&v| check(v).map(drop))
    }

    /// Day count that turns expiries into times.
    pub fn day_count(&self) -> DayCount {
        self.day_count
    }

    /// The numbers the surface was built from, with a label for each: `VOL` for a
    /// single one, or the expiry, followed by the strike or by `ATM`, `25RR` and
    /// `25BF`. The parameters of a [`heston`](Self::heston) model have names such as
    /// `MEAN REVERSION`. User code has none.
    pub fn quotes(&self) -> Vec<(String, f64)> {
        let labels: Vec<String> = match &self.shape {
            Shape::Flat => vec!["VOL".to_owned()],
            Shape::Term(dates) => dates.iter().map(Date::to_string).collect(),
            Shape::Strikes { rows, .. } => {
                let one = |r: &(Date, Vec<f64>)| {
                    let date = r.0;
                    r.1.iter().map(move |k| format!("{date} {k}")).collect()
                };
                rows.iter().flat_map(one as fn(&_) -> Vec<String>).collect()
            }
            Shape::Delta(surface) => {
                let mut labels = Vec::new();
                for row in &surface.rows {
                    labels.push(format!("{} ATM", row.expiry));
                    for level in &surface.levels {
                        let level = (level * 1e10).round() / 1e8;
                        labels.push(format!("{} {level}RR", row.expiry));
                        labels.push(format!("{} {level}BF", row.expiry));
                    }
                }
                labels
            }
            Shape::Custom(_) => Vec::new(),
            Shape::Heston => heston::LABELS.map(str::to_owned).to_vec(),
        };
        labels
            .into_iter()
            .zip(self.quotes.iter().copied())
            .collect()
    }

    pub(crate) fn values(&self) -> &[f64] {
        &self.quotes
    }

    pub(crate) fn years(&self, as_of: Date, expiry: Date) -> f64 {
        self.day_count.year_fraction(as_of, expiry)
    }

    /// Whether volatility at a strike depends on the forward.
    pub(crate) fn follows_forward(&self) -> bool {
        matches!(self.shape, Shape::Delta(_) | Shape::Heston)
    }

    /// Whether this is a model of the price, rather than volatilities.
    pub(crate) fn is_model(&self) -> bool {
        matches!(self.shape, Shape::Heston)
    }

    /// Whether a model says how the price moves, so that no formula for one volatility applies to
    /// options that depend on more than the price at expiry.
    pub(crate) fn says_how(&self) -> bool {
        self.is_model() || self.blend.is_some()
    }

    /// One of the expiries for which volatilities were given.
    fn expiry(&self, i: usize) -> Option<Date> {
        match &self.shape {
            Shape::Flat | Shape::Custom(_) | Shape::Heston => None,
            Shape::Term(dates) => dates.get(i).copied(),
            Shape::Strikes { rows, .. } => rows.get(i).map(|r| r.0),
            Shape::Delta(surface) => surface.rows.get(i).map(|r| r.expiry),
        }
    }

    /// Expiries for which volatilities were given.
    pub(crate) fn expiries(&self) -> impl Iterator<Item = Date> {
        (0..).map_while(|i| self.expiry(i))
    }

    pub(crate) fn is_custom(&self) -> bool {
        matches!(self.shape, Shape::Custom(_))
    }

    /// Rejects expiries in the past and, if volatility does not depend on the
    /// strike, variance that falls over time.
    pub(crate) fn check_from(&self, as_of: Date) -> Result<()> {
        if let Some(first) = self.expiry(0)
            && first <= as_of
        {
            return Err(Error::invalid(format!(
                "volatilities need expiries after {as_of}, got {first}"
            )));
        }
        let Shape::Term(dates) = &self.shape else {
            return Ok(());
        };
        let variance = |i: usize| self.quotes[i].powi(2) * self.years(as_of, dates[i]);
        // Equal variances may differ by rounding.
        let falls = |&i: &usize| variance(i) < variance(i - 1) * (1.0 - 1e-12);
        if let Some(i) = (1..dates.len()).find(falls) {
            return Err(Error::invalid(format!(
                "total variance falls between {} and {}, which allows arbitrage",
                dates[i - 1],
                dates[i]
            )));
        }
        Ok(())
    }

    /// Whether [`solve`](Self::solve) must be called first.
    pub(crate) fn needs_solving(&self) -> bool {
        matches!(&self.shape, Shape::Delta(s) if s.butterfly == Butterfly::Broker)
    }

    /// Finds the butterflies of the smiles that match those quoted by brokers.
    pub(crate) fn solve(
        &self,
        as_of: Date,
        kept: &dyn Fn(Date) -> Result<f64>,
    ) -> Result<Vec<f64>> {
        let Shape::Delta(surface) = &self.shape else {
            return Ok(Vec::new());
        };
        let mut solved = Vec::new();
        for (i, quotes) in self.quotes.chunks(surface.width()).enumerate() {
            let expiry = surface.rows[i].expiry;
            let years = self.years(as_of, expiry);
            solved.extend(surface.solve(i, quotes, years, kept(expiry)?)?);
        }
        Ok(solved)
    }

    /// The strikes that belong to an expiry, over its forward.
    pub(crate) fn strikes(&self, query: &Query<f64>) -> Result<Vec<f64>> {
        match &self.shape {
            Shape::Strikes { rows, .. } => {
                let row = rows.iter().find(|r| r.0 == query.expiry);
                Ok(row.map(|r| r.1.clone()).unwrap_or_default())
            }
            Shape::Delta(surface) => {
                let forward = (query.forward)()?;
                let years = |date| self.years(query.as_of, date);
                let smile =
                    surface.at(query.expiry, years, query.quotes, query.solved, query.kept)?;
                Ok(smile.points().iter().map(|k| k * forward).collect())
            }
            _ => Ok(Vec::new()),
        }
    }

    /// Volatility up to an expiry on or after the market's date.
    pub(crate) fn at<T: Real>(&self, query: &Query<T>) -> Result<T> {
        let slice = self.slice(query)?;
        match query.strike {
            Some(strike) => slice.at(strike),
            None if matches!(slice, Slice::Same(_)) => slice.at(0.0),
            None => slice.follow((query.forward)()?),
        }
    }

    /// Volatilities at all strikes, up to an expiry on or after the market's date.
    pub(crate) fn slice<'a, T: Real>(&'a self, query: &Query<'a, '_, T>) -> Result<Slice<'a, T>> {
        let (as_of, expiry, quotes) = (query.as_of, query.expiry, query.quotes);
        if matches!(self.shape, Shape::Flat) {
            return Ok(Slice::Same(quotes[0]));
        }
        if let Shape::Custom(surface) = &self.shape {
            return Ok(Slice::Custom(surface.as_ref(), self.years(as_of, expiry)));
        }
        if self.is_model() {
            let years = self.years(as_of, expiry);
            return Ok(if years > 0.0 {
                Slice::Model(quotes, years, (query.forward)()?)
            } else {
                Slice::Same(quotes[0].sqrt())
            });
        }
        let after = self.expiries().take_while(|&d| d < expiry).count();
        let next = self.expiry(after);
        let before = after.checked_sub(1).and_then(|i| self.expiry(i));
        if let (None, Some(last), false) = (next, before, self.extrapolate) {
            return Err(Error::OutOfRange(format!(
                "expiry {expiry} is after the last volatility, on {last}"
            )));
        }
        if let Shape::Delta(surface) = &self.shape {
            // On the market's own date there is no smile left to build.
            let date = expiry.max(as_of.add_days(1)?);
            let years = |date| self.years(as_of, date);
            let smile = surface.at(date, years, quotes, query.solved, query.kept)?;
            return Ok(Slice::Smile(smile, (query.forward)()?));
        }
        // Volatility on one of the given expiries.
        let on = |i: usize| -> Row<'a, T> {
            let Shape::Strikes { rows, cubic } = &self.shape else {
                return Row::Same(quotes[i]);
            };
            let start: usize = rows[..i].iter().map(|r| r.1.len()).sum();
            let own = &quotes[start..start + rows[i].1.len()];
            let strikes = rows[i].1.iter().map(|&k| T::from(k)).collect();
            let variances = own.iter().map(|&v| v * v).collect();
            let curve = if *cubic {
                Spline::cubic(strikes, variances)
            } else {
                Spline::linear(strikes, variances)
            };
            // Beyond the quotes, over about one standard deviation.
            let years = self.years(as_of, rows[i].0);
            let curve = curve.with_tails(Reach::Root(years));
            Row::Curve {
                expiry: rows[i].0,
                strikes: &rows[i].1,
                quotes: own,
                curve,
            }
        };
        let single = |row| match row {
            Row::Same(volatility) => Slice::Same(volatility),
            row => Slice::On(row),
        };
        let (before, next) = match (before, next) {
            (Some(_), None) => return Ok(single(on(after - 1))),
            (Some(before), Some(next)) if next != expiry => (before, next),
            _ => return Ok(single(on(after))),
        };
        let times = [before, expiry, next].map(|date| self.years(as_of, date));
        // Some day counts give two dates the same time.
        if times[2] <= times[0] {
            return Ok(single(on(after)));
        }
        let (rows, last) = (on(after - 1), on(after));
        if let (Row::Same(v0), Row::Same(v1)) = (&rows, &last) {
            return Ok(Slice::Same(between(*v0, *v1, times)));
        }
        Ok(Slice::Between([rows, last], times))
    }

    /// Whether volatility depends on the strike. With a random variance, options are quoted as if
    /// it did.
    pub(crate) fn has_smile(&self) -> bool {
        self.blend.is_some() || !matches!(self.shape, Shape::Flat | Shape::Term(_))
    }
}

/// Interpolates total variance over time.
fn between<T: Real>(v0: T, v1: T, [t0, t, t1]: [f64; 3]) -> T {
    let (w0, w1) = (v0 * v0 * t0, v1 * v1 * t1);
    ((w0 + (w1 - w0) * ((t - t0) / (t1 - t0))) / t).sqrt()
}

/// Volatilities for one of the expiries that were given.
pub(crate) enum Row<'a, T> {
    Same(T),
    Curve {
        expiry: Date,
        strikes: &'a [f64],
        quotes: &'a [T],
        /// Variance by strike.
        curve: Spline<T>,
    },
}

impl<T: Real> Row<'_, T> {
    fn follow(&self, strike: T) -> Result<T> {
        match self {
            Self::Same(volatility) => Ok(*volatility),
            Self::Curve { expiry, curve, .. } => {
                let variance = curve.value(strike);
                if variance.value() < 0.0 {
                    return Err(Error::invalid(format!(
                        "the cubic curve through the volatilities up to {expiry} falls below \
                         zero at {}",
                        strike.value()
                    )));
                }
                Ok(variance.sqrt())
            }
        }
    }

    fn at(&self, strike: f64) -> Result<T> {
        if let Self::Curve {
            strikes, quotes, ..
        } = self
            && let Some(i) = strikes.iter().position(|&k| k == strike)
        {
            return Ok(quotes[i]);
        }
        self.follow(strike.into())
    }
}

/// Volatilities up to one expiry.
pub(crate) enum Slice<'a, T> {
    /// The same at every strike.
    Same(T),
    Custom(&'a dyn CustomVolatility, f64),
    /// By strike over the forward, which comes second.
    Smile(Spline<T>, T),
    /// The parameters of a model, the years up to expiry and the forward.
    Model(&'a [T], f64, T),
    On(Row<'a, T>),
    Between([Row<'a, T>; 2], [f64; 3]),
}

impl<T: Real> Slice<'_, T> {
    /// Volatility at a strike.
    pub(crate) fn at(&self, strike: f64) -> Result<T> {
        match self {
            Self::On(row) => row.at(strike),
            Self::Between([before, next], times) => {
                Ok(between(before.at(strike)?, next.at(strike)?, *times))
            }
            _ => self.follow(strike.into()),
        }
    }

    /// Strikes at which volatility is not smooth.
    pub(crate) fn bends(&self) -> Vec<f64> {
        let own = |row: &Row<'_, T>| match row {
            Row::Same(_) => Vec::new(),
            Row::Curve { strikes, .. } => strikes.to_vec(),
        };
        match self {
            Self::Same(_) | Self::Custom(..) | Self::Model(..) => Vec::new(),
            Self::Smile(smile, forward) => {
                let points = smile.points().iter();
                points.map(|k| k.value() * forward.value()).collect()
            }
            Self::On(row) => own(row),
            Self::Between([before, next], _) => {
                let mut all = own(before);
                all.extend(own(next));
                all.sort_by(f64::total_cmp);
                all.dedup();
                all
            }
        }
    }

    /// Volatility at a strike that may itself move, such as the forward.
    pub(crate) fn follow(&self, strike: T) -> Result<T> {
        match self {
            Self::Same(volatility) => Ok(*volatility),
            Self::Custom(surface, years) => {
                check(surface.volatility(*years, strike.value())?).map(T::from)
            }
            Self::Smile(smile, forward) => Ok(smile.value(strike / *forward)),
            Self::Model(quotes, years, forward) => {
                heston::volatility(quotes, *years, (strike / *forward).ln())
            }
            Self::On(row) => row.follow(strike),
            Self::Between([before, next], times) => {
                let (v0, v1) = (before.follow(strike)?, next.follow(strike)?);
                Ok(between(v0, v1, *times))
            }
        }
    }
}
