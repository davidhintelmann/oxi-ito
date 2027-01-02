// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

#[cfg(feature = "parallel")]
use rayon::prelude::*;

use crate::{
    Bond, Deposit, Error, FloatingRateBond, Fra, Market, OvernightSwap, RateFuture, RateIndex,
    Result, TermSwap,
};

/// Anything with a value in a market.
///
/// [`price_many`] and [`scenarios`] accept every implementation, including your
/// own. References and boxes work too, so a book can mix kinds:
///
/// ```
/// use oxi_ito::{Bond, Date, Instrument, Market, OvernightIndex::Estr, OvernightSwap, price_many};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today).with_ois_curve(Estr, &[("1Y", 0.0201), ("10Y", 0.0256)])?;
/// let swap = OvernightSwap::new(Estr, today, "5Y".parse()?)?;
/// let bond = Bond::zero_coupon(Date::new(2030, 1, 4)?).with_discount_curve("ESTR");
///
/// let book: [&dyn Instrument; 2] = [&swap, &bond];
/// assert_eq!(price_many(&book, &market)?[1], bond.price(&market)?.npv);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub trait Instrument: Send + Sync {
    /// Net present value to the holder.
    fn npv(&self, market: &Market) -> Result<f64>;

    /// Exact derivatives of the NPV with respect to each quote of a curve, in
    /// quote order.
    fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>>;
}

macro_rules! instruments {
    ($($kind:ident)*) => {$(
        impl Instrument for $kind {
            fn npv(&self, market: &Market) -> Result<f64> {
                Ok(self.price(market)?.npv)
            }

            fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
                // The type's own method, which takes precedence over this one.
                $kind::quote_sensitivities(self, market, curve)
            }
        }
    )*};
}

instruments!(OvernightSwap TermSwap Bond FloatingRateBond Deposit Fra RateFuture);

macro_rules! pointers {
    ($($pointer:ty)*) => {$(
        impl<I: Instrument + ?Sized> Instrument for $pointer {
            fn npv(&self, market: &Market) -> Result<f64> {
                (**self).npv(market)
            }

            fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
                (**self).quote_sensitivities(market, curve)
            }
        }
    )*};
}

pointers!(&I Box<I> std::sync::Arc<I>);

/// Runs `f` for each index and keeps the results in order. If several fail,
/// the error for the lowest index is returned, whatever the thread count.
pub(crate) fn run<T: Send>(
    n: usize,
    f: impl Fn(usize) -> Result<T> + Sync + Send,
) -> Result<Vec<T>> {
    #[cfg(feature = "parallel")]
    let results: Vec<_> = (0..n).into_par_iter().map(f).collect();
    #[cfg(not(feature = "parallel"))]
    let results: Vec<_> = (0..n).map(f).collect();
    results.into_iter().collect()
}

/// Values many instruments in one market, returning their NPVs in order.
///
/// See [`Instrument`] for a book of several kinds. Uses all available threads
/// with the `parallel` feature. Results do not depend on the number of threads.
pub fn price_many<I: Instrument>(instruments: &[I], market: &Market) -> Result<Vec<f64>> {
    run(instruments.len(), |i| instruments[i].npv(market))
}

/// Values one instrument under many sets of quotes.
///
/// `quotes` names the curves that move. Each comes with one scenario after
/// another, in the curve's own quote order. Curves move together: scenario `i`
/// takes set `i` of every curve. Curves not named keep their quotes, though they
/// are solved again if they discount on one that moves. Returns one NPV per
/// scenario. [`Scenarios`] can also move spot prices, volatilities and correlations.
pub fn scenarios<I: Instrument + ?Sized>(
    instrument: &I,
    market: &Market,
    quotes: &[(&str, &[f64])],
) -> Result<Vec<f64>> {
    let all = quotes.iter().fold(Scenarios::new(), |all, &(curve, rows)| {
        all.with_curve(curve, rows)
    });
    all.npvs(instrument, market)
}

/// What moves in a set of scenarios.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Target<'a> {
    Curve(&'a str),
    CurveShift(&'a str),
    CapletQuotes(RateIndex),
    CapletShift(RateIndex),
    SwaptionQuotes(RateIndex),
    SwaptionShift(RateIndex),
    VolatilityQuotes(&'a str),
    VolatilityShift(&'a str),
    Spot(&'a str),
    Correlation(&'a str, &'a str),
}

impl std::fmt::Display for Target<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Curve(name) => write!(f, "curve {name:?}"),
            Self::CurveShift(name) => write!(f, "the shift of curve {name:?}"),
            Self::CapletQuotes(index) => write!(f, "the cap volatilities of {index}"),
            Self::CapletShift(index) => write!(f, "the shift of cap volatilities of {index}"),
            Self::SwaptionQuotes(index) => write!(f, "the swaption volatilities of {index}"),
            Self::SwaptionShift(index) => {
                write!(f, "the shift of swaption volatilities of {index}")
            }
            Self::VolatilityQuotes(name) => write!(f, "the volatility quotes of {name:?}"),
            Self::VolatilityShift(name) => write!(f, "the volatility shift of {name:?}"),
            Self::Spot(name) => write!(f, "the spot price of {name:?}"),
            Self::Correlation(a, b) => write!(f, "the correlation of {a:?} and {b:?}"),
        }
    }
}

/// Moves of a market: curves, spot prices, volatilities and correlations.
///
/// Each move comes with its values for one scenario after another, and all moves need
/// the same number of scenarios. They happen together: scenario `i` takes entry `i` of
/// every one. What is not named stays as it is.
///
/// Moving a spot price leaves the volatility at each strike as it is, or at each delta for
/// smiles by delta. Moving a curve does the same to volatilities of rates: those given for strikes
/// stay, and those given by distance from the forward rate move with it. Quotes for whole caps
/// stay, so the volatilities of single periods are solved again.
///
/// ```
/// use oxi_ito::{Date, DayCount, DiscountCurve, EuropeanOption, Market, OptionKind::Put};
/// use oxi_ito::{Scenarios, Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
/// let put = EuropeanOption::new("ACME", Put, 95.0, Date::new(2026, 12, 18)?)?;
///
/// // Nothing, a fall, and a fall in which volatility rises.
/// let npvs = Scenarios::new()
///     .with_spots("ACME", &[100.0, 80.0, 80.0])
///     .with_volatility_shifts("ACME", &[0.0, 0.0, 0.1])
///     .npvs(&put, &market)?;
/// assert_eq!(npvs[0], put.price(&market)?.npv);
/// assert!(npvs[2] > npvs[1] && npvs[1] > npvs[0]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Default)]
pub struct Scenarios<'a> {
    moves: Vec<(Target<'a>, &'a [f64])>,
}

impl<'a> Scenarios<'a> {
    /// No moves yet.
    pub fn new() -> Self {
        Self::default()
    }

    fn with(mut self, target: Target<'a>, values: &'a [f64]) -> Self {
        self.moves.push((target, values));
        self
    }

    /// Replaces the quotes of a curve, given in its own quote order.
    pub fn with_curve(self, name: &'a str, quotes: &'a [f64]) -> Self {
        self.with(Target::Curve(name), quotes)
    }

    /// Moves every quote of a curve by the same amount of rate, after any new quotes. See
    /// [`Market::with_curve_shift`].
    pub fn with_curve_shifts(self, name: &'a str, shifts: &'a [f64]) -> Self {
        self.with(Target::CurveShift(name), shifts)
    }

    /// Adds to every volatility given for caps and floors on an index, after any new quotes.
    pub fn with_caplet_volatility_shifts(
        self,
        index: impl Into<RateIndex>,
        shifts: &'a [f64],
    ) -> Self {
        self.with(Target::CapletShift(index.into()), shifts)
    }

    /// Replaces the volatilities given for caps and floors on an index, in the order of
    /// [`Market::caplet_volatility_quotes`].
    pub fn with_caplet_volatility_quotes(
        self,
        index: impl Into<RateIndex>,
        quotes: &'a [f64],
    ) -> Self {
        self.with(Target::CapletQuotes(index.into()), quotes)
    }

    /// Adds to every volatility given for swaps on an index, after any new quotes.
    ///
    /// ```
    /// use oxi_ito::{Date, Market, OvernightIndex::Estr, Scenarios, Swaption, SwaptionVolatility};
    ///
    /// let today = Date::new(2026, 3, 16)?;
    /// let market = Market::new(today)
    ///     .with_ois_curve(Estr, &[("1Y", 0.0201), ("10Y", 0.0256)])?
    ///     .with_swaption_volatility(Estr, SwaptionVolatility::flat(0.008)?)?;
    /// let payer = Swaption::from_tenors(Estr, today, "2Y".parse()?, "5Y".parse()?)?;
    /// let payer = payer.with_fixed_rate(0.025)?;
    ///
    /// // Nothing, higher rates, and higher rates with higher volatility.
    /// let npvs = Scenarios::new()
    ///     .with_curve_shifts("ESTR", &[0.0, 0.01, 0.01])
    ///     .with_swaption_volatility_shifts(Estr, &[0.0, 0.0, 0.002])
    ///     .npvs(&payer, &market)?;
    /// assert_eq!(npvs[0], payer.price(&market)?.npv);
    /// assert!(npvs[2] > npvs[1] && npvs[1] > npvs[0]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn with_swaption_volatility_shifts(
        self,
        index: impl Into<RateIndex>,
        shifts: &'a [f64],
    ) -> Self {
        self.with(Target::SwaptionShift(index.into()), shifts)
    }

    /// Replaces the volatilities given for swaps on an index, in the order of
    /// [`SwaptionVolatility::quotes`](crate::SwaptionVolatility::quotes).
    pub fn with_swaption_volatility_quotes(
        self,
        index: impl Into<RateIndex>,
        quotes: &'a [f64],
    ) -> Self {
        self.with(Target::SwaptionQuotes(index.into()), quotes)
    }

    /// Replaces the spot price of an underlying.
    pub fn with_spots(self, underlying: &'a str, spots: &'a [f64]) -> Self {
        self.with(Target::Spot(underlying), spots)
    }

    /// Adds to every volatility given for an underlying, after any new quotes. See [`Volatility::with_shift`](crate::Volatility::with_shift).
    pub fn with_volatility_shifts(self, underlying: &'a str, shifts: &'a [f64]) -> Self {
        self.with(Target::VolatilityShift(underlying), shifts)
    }

    /// Replaces the volatility quotes of an underlying, given in the order of
    /// [`Volatility::quotes`](crate::Volatility::quotes).
    pub fn with_volatility_quotes(self, underlying: &'a str, quotes: &'a [f64]) -> Self {
        self.with(Target::VolatilityQuotes(underlying), quotes)
    }

    /// Replaces the correlation of two underlyings. In each scenario, all correlations
    /// change at once.
    pub fn with_correlations(self, first: &'a str, second: &'a str, values: &'a [f64]) -> Self {
        self.with(Target::Correlation(first, second), values)
    }

    /// Values for each scenario of each move, and the number of scenarios.
    fn check(&self, market: &Market) -> Result<(Vec<usize>, usize)> {
        let mut widths = Vec::with_capacity(self.moves.len());
        let mut count = None;
        for (i, &(target, values)) in self.moves.iter().enumerate() {
            let same = |other: Target| match (other, target) {
                (Target::Correlation(a, b), Target::Correlation(c, d)) => {
                    (a, b) == (c, d) || (a, b) == (d, c)
                }
                _ => other == target,
            };
            if self.moves[..i].iter().any(|m| same(m.0)) {
                return Err(Error::invalid(format!("{target} is given twice")));
            }
            let width = match target {
                Target::Curve(name) => market.quotes(name)?.len(),
                Target::CapletQuotes(index) => market.caplet_volatility_quotes(index)?.len(),
                Target::SwaptionQuotes(index) => {
                    market.swaption_volatility_surface(index)?.quotes().len()
                }
                Target::VolatilityQuotes(name) => match market.volatility_surface(name)?.values() {
                    [] => return Err(crate::finite_difference::no_quotes(name)),
                    quotes => quotes.len(),
                },
                Target::CurveShift(_)
                | Target::CapletShift(_)
                | Target::SwaptionShift(_)
                | Target::VolatilityShift(_)
                | Target::Spot(_)
                | Target::Correlation(..) => 1,
            };
            if !values.len().is_multiple_of(width) {
                return Err(Error::invalid(format!(
                    "{} values do not divide into scenarios of {width} quotes",
                    values.len()
                )));
            }
            let rows = values.len() / width;
            if *count.get_or_insert(rows) != rows {
                return Err(Error::invalid(format!(
                    "{target} has {rows} scenarios, but the first has {}",
                    count.unwrap_or_default()
                )));
            }
            widths.push(width);
        }
        let count = count.ok_or_else(|| Error::invalid("scenarios need something to move"))?;
        Ok((widths, count))
    }

    /// The market in one scenario.
    fn market(&self, base: &Market, widths: &[usize], i: usize) -> Result<Market> {
        let mut market = base.clone();
        let mut correlations = Vec::new();
        let mut shifts = Vec::new();
        for (&(target, values), &width) in self.moves.iter().zip(widths) {
            let row = &values[i * width..(i + 1) * width];
            match target {
                Target::Curve(name) => market = market.with_quotes(name, row.to_vec())?,
                Target::VolatilityQuotes(name) => {
                    market = market.with_volatility_quotes(name, row)?;
                }
                Target::CapletQuotes(index) => {
                    market = market.with_caplet_volatility_quotes(index, row)?;
                }
                Target::SwaptionQuotes(index) => {
                    market = market.with_swaption_volatility_quotes(index, row)?;
                }
                Target::CurveShift(_)
                | Target::CapletShift(_)
                | Target::SwaptionShift(_)
                | Target::VolatilityShift(_) => shifts.push((target, row[0])),
                Target::Spot(name) => market = market.with_spot(name, row[0])?,
                Target::Correlation(a, b) => correlations.push((a, b, row[0])),
            }
        }
        for (target, shift) in shifts {
            market = match target {
                Target::CurveShift(name) => market.with_curve_shift(name, shift)?,
                Target::CapletShift(index) => market.with_caplet_volatility_shift(index, shift)?,
                Target::SwaptionShift(index) => {
                    market.with_swaption_volatility_shift(index, shift)?
                }
                Target::VolatilityShift(name) => market.with_volatility_shift(name, shift)?,
                _ => market,
            };
        }
        if correlations.is_empty() {
            Ok(market)
        } else {
            market.with_correlations(&correlations)
        }
    }

    /// Values an instrument in each scenario, returning one NPV for each.
    ///
    /// Uses all available threads with the `parallel` feature. Results do not depend on
    /// the number of threads.
    pub fn npvs<I: Instrument + ?Sized>(
        &self,
        instrument: &I,
        market: &Market,
    ) -> Result<Vec<f64>> {
        self.values(market, |market| instrument.npv(market))
    }

    /// Values anything in each scenario, by a function of the market.
    ///
    /// With a [`MonteCarloEngine`](crate::MonteCarloEngine), every scenario takes the same random
    /// numbers, because they depend on its seed only. Most of the error by chance is then the same
    /// everywhere, and differences between scenarios are more exact than the values.
    ///
    /// ```
    /// use oxi_ito::{AsianOption, Date, DayCount, DiscountCurve, Market, MonteCarloEngine};
    /// use oxi_ito::{OptionKind::Call, PricingEngine, Scenarios, Underlying, Volatility};
    ///
    /// let today = Date::new(2026, 3, 16)?;
    /// let market = Market::new(today)
    ///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
    ///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
    ///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
    /// let dates = [Date::new(2026, 9, 18)?, Date::new(2026, 12, 18)?];
    /// let average = AsianOption::new("ACME", Call, 100.0, dates[1], &dates)?;
    ///
    /// let engine = MonteCarloEngine::default().with_paths(4096)?;
    /// let values = Scenarios::new()
    ///     .with_spots("ACME", &[100.0, 80.0])
    ///     .values(&market, |market| engine.price(&average, market))?;
    /// assert_eq!(values[0], engine.price(&average, &market)?);
    /// assert!(values[1].npv < values[0].npv);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn values<T: Send>(
        &self,
        market: &Market,
        value: impl Fn(&Market) -> Result<T> + Sync + Send,
    ) -> Result<Vec<T>> {
        let (widths, count) = self.check(market)?;
        run(count, |i| value(&self.market(market, &widths, i)?))
    }
}

/// Values anything on a grid of spot prices and volatility shifts of one underlying.
///
/// `value` is called with the market at each point. If it simulates, all points take the same
/// random numbers, as in [`Scenarios::values`]. Results come row by row, with one row
/// for each spot price. Uses all available threads with the `parallel` feature.
///
/// Moving the spot price leaves the volatility at each strike as it is, or at each delta
/// for smiles by delta. Shifts are those of
/// [`Volatility::with_shift`](crate::Volatility::with_shift). Smiles are solved once for
/// each shift.
///
/// ```
/// use oxi_ito::{Date, DayCount, DiscountCurve, EuropeanOption, Market, OptionKind::Call};
/// use oxi_ito::{Underlying, Volatility, ladder};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
/// let call = EuropeanOption::new("ACME", Call, 100.0, Date::new(2026, 12, 18)?)?;
///
/// let (spots, shifts) = ([90.0, 100.0, 110.0], [0.0, 0.05]);
/// let values = ladder(&market, "ACME", &spots, &shifts, |m| call.price(m))?;
/// assert_eq!(values[2], call.price(&market)?); // the spot price of 100, no shift
/// assert!(values[4].delta > values[0].delta);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn ladder<T: Send>(
    market: &Market,
    underlying: &str,
    spots: &[f64],
    volatility_shifts: &[f64],
    value: impl Fn(&Market) -> Result<T> + Sync + Send,
) -> Result<Vec<T>> {
    market.underlying(underlying)?;
    let columns = volatility_shifts.iter().map(|&shift| {
        // An underlying without volatility can still have a ladder of spot prices.
        if shift == 0.0 {
            Ok(market.clone())
        } else {
            market.with_volatility_shift(underlying, shift)
        }
    });
    let columns = columns.collect::<Result<Vec<_>>>()?;
    let width = columns.len();
    run(spots.len() * width, |i| {
        value(&columns[i % width].with_spot(underlying, spots[i / width])?)
    })
}

/// Values anything on a grid of moves of rates and of their volatilities.
///
/// Every quote of the curves moves by the same amount, as in [`Market::with_curve_shift`]. Name all
/// curves that should move, also the one for discounting. Volatility shifts are added to all
/// volatilities of the index, both those of caps and those of swaps, as far as the market has them.
/// What happens to them when rates move is described in [`Scenarios`].
///
/// `value` is called with the market at each point. Results come row by row, with one row for each
/// move of rates. Uses all available threads with the `parallel` feature, and solves curves once for
/// each move.
///
/// To value a Bermudan swaption, fit a model in `value`, or use one that stays as it is:
///
/// ```
/// use oxi_ito::{BermudanSwaption, Date, HullWhiteCalibration, Market, OvernightIndex::Estr};
/// use oxi_ito::{OvernightSwap, SwaptionVolatility, rate_ladder};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today)
///     .with_ois_curve(Estr, &[("1Y", 0.0201), ("10Y", 0.0256)])?
///     .with_swaption_volatility(Estr, SwaptionVolatility::flat(0.008)?)?;
/// let swap = OvernightSwap::starting(Estr, Date::new(2027, 3, 18)?, "3Y".parse()?)?;
/// let bermudan = BermudanSwaption::before_each_period(swap.with_fixed_rate(0.025)?, 2)?;
/// let fit = HullWhiteCalibration::new(bermudan.europeans().to_vec())
///     .with_reversion(0.03)?
///     .with_volatility_by_expiry();
///
/// let (rates, volatilities) = ([-0.01, 0.0, 0.01], [0.0, 0.001]);
/// let values = rate_ladder(&market, &["ESTR"], Estr, &rates, &volatilities, |market| {
///     Ok(fit.fit(market)?.model().price(&bermudan, market)?.npv)
/// })?;
/// assert!(values[3] > values[2] && values[4] > values[2]); // both moves add value
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn rate_ladder<T: Send>(
    market: &Market,
    curves: &[&str],
    index: impl Into<RateIndex>,
    rate_shifts: &[f64],
    volatility_shifts: &[f64],
    value: impl Fn(&Market) -> Result<T> + Sync + Send,
) -> Result<Vec<T>> {
    let index = index.into();
    if curves.is_empty() {
        return Err(Error::invalid("a ladder of rates needs curves that move"));
    }
    if let Some(i) = (1..curves.len()).find(|&i| curves[..i].contains(&curves[i])) {
        let twice = curves[i];
        return Err(Error::invalid(format!("curve {twice:?} is given twice")));
    }
    let rows = rate_shifts.iter().map(|&shift| {
        let moved = |market: Market, curve: &&str| market.with_curve_shift(curve, shift);
        curves.iter().try_fold(market.clone(), moved)
    });
    let rows = rows.collect::<Result<Vec<_>>>()?;
    let width = volatility_shifts.len();
    run(rows.len() * width, |i| {
        value(&rows[i / width].with_rate_volatility_shift(index, volatility_shifts[i % width])?)
    })
}
