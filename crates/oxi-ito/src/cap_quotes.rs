// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1:
// ql/termstructures/volatility/optionlet/optionletstripper.cpp,
// ql/termstructures/volatility/optionlet/optionletstripper1.cpp
// Copyright (C) 2007, 2008 Ferdinando Ametrano
// Copyright (C) 2007 François du Vignaud
// Copyright (C) 2007 Katiuscia Manzoni
// Copyright (C) 2007 Giorgio Facchinetti
// Copyright (C) 2015 Michael von den Driesch
// Copyright (C) 2015 Peter Caspers
// Copyright (C) 2026 Kyrylo Protsenko

use std::fmt;
use std::sync::Arc;

use oxi_ito_time::{Date, DayCount, Tenor};

use crate::cap_floor::solve;
use crate::curve::{View, additive};
use crate::error::finite;
use crate::{
    CapFloor, CapletVolatility, Error, Market, OptionKind, OvernightAccrual, RateIndex, RateLimits,
    Result, VolatilityKind,
};

/// Strike of a quoted cap. See [`CapQuotes`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CapStrike {
    /// This rate.
    Rate(f64),
    /// The rate at which a cap and a floor of this length are worth the same.
    AtTheMoney,
}

impl fmt::Display for CapStrike {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rate(rate) => write!(f, "{rate}"),
            Self::AtTheMoney => f.write_str("ATM"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Row {
    tenor: Tenor,
    strikes: Vec<CapStrike>,
    /// Place of its first volatility among the quotes.
    first: usize,
}

/// Quoted volatilities of whole caps, by length and strike.
///
/// Markets quote one volatility for all periods of a cap. Those of the single periods, which a
/// [`CapFloor`] needs, are solved from them: [`Market::with_cap_quotes`] stores the quotes, and
/// [`Market::caplet_volatility_surface`] returns what follows from them.
///
/// Quoted caps start on the index's usual spot date for the market date, with the periods and
/// other defaults of [`CapFloor::new`], which the methods below change. Floors have the same
/// volatilities as caps.
///
/// # Method
///
/// Lengths are solved one after another. The periods that a cap has beyond the next shorter one
/// share one volatility, such that the whole cap has the value of its quote. From the last period
/// of one cap to the first new one of the next, volatility follows a straight line, so that only
/// dates between two periods see it. Straight lines between the ends of caps would be smoother
/// but can swing until volatilities are negative.
///
/// For averaged overnight rates, a quote acts until the last fixing of each period, and the
/// volatilities solved fall to zero during each period, as [`CapletVolatility`] describes. Change
/// this with [`with_falling_quotes`](Self::with_falling_quotes) and
/// [`with_whole_periods`](Self::with_whole_periods). Whether quotes in all currencies work like
/// that is not certain: see "Please check by hand" in `docs/SOURCES.md`.
///
/// Volatilities are solved again after a change of a curve, for the same quotes. Those quoted at
/// the money then belong to other strikes.
///
/// ```
/// use oxi_ito::{CapFloor, CapQuotes, Date, DayCount, DiscountCurve, Market};
/// use oxi_ito::{RateLimits::Cap, TermIndex::Euribor6M};
///
/// let today = Date::new(2026, 3, 16)?;
/// let quotes = CapQuotes::at_the_money(
///     Euribor6M,
///     &[("1Y".parse()?, 0.0062), ("2Y".parse()?, 0.0071), ("5Y".parse()?, 0.0078)],
/// )?;
/// let market = Market::new(today)
///     .with_curve("EURIBOR-6M", DiscountCurve::flat(today, 0.025, DayCount::Actual365Fixed)?)
///     .with_cap_quotes(quotes)?;
///
/// let cap = CapFloor::new(Euribor6M, today, "5Y".parse()?, Cap(0.03))?;
/// let at_the_money = cap.price(&market)?.fair_rate.unwrap_or_default();
/// let cap = cap.with_limits(Cap(at_the_money))?;
/// let value = cap.price(&market)?;
/// let volatility = cap.implied_volatility(&market, value.npv, Default::default())?;
/// assert!((volatility - 0.0078).abs() < 1e-12);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # References
///
/// "What Can Go Wrong During Caplet Stripping?", [arXiv 2605.05140](https://arxiv.org/abs/2605.05140)
/// (2026), for the shape between caps, for the time over which quotes act, and for falling total
/// variance as a sign of a doubtful quote.
///
/// # QuantLib counterpart
///
/// `OptionletStripper1`, which first interpolates quotes for caps of every length.
#[derive(Debug, Clone, PartialEq)]
pub struct CapQuotes {
    index: RateIndex,
    rows: Arc<[Row]>,
    quotes: Arc<[f64]>,
    kind: VolatilityKind,
    day_count: DayCount,
    step: Option<Tenor>,
    accrual: Option<OvernightAccrual>,
    payment_lag: Option<i32>,
    first_period: Option<bool>,
    discount_curve: Option<String>,
    falling_quotes: bool,
    whole_periods: bool,
    extrapolate: bool,
}

/// Why [`Market::unusual_cap_quotes`] names a quote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UnusualQuote {
    /// Its square times the length of the cap is less than for the next shorter cap.
    FallingVariance,
    /// The periods that this cap adds to the next shorter one have over 1.5 times the volatility
    /// of both those before and those after, or less than both divided by 1.5.
    Jump,
}

/// Volatilities of single periods, with what they follow from.
#[derive(Debug, Clone)]
pub(crate) struct SolvedCaps {
    pub(crate) surface: CapletVolatility,
    /// Derivative of each solved volatility with respect to each quote.
    pub(crate) slopes: Vec<Vec<f64>>,
    pub(crate) unusual: Vec<(String, UnusualQuote)>,
}

/// What a quoted cap needs to know about one of its periods.
struct Period {
    weight: f64,
    forward: f64,
    /// Square root of the time over which the quote acts.
    quoted: f64,
    /// Date and square root of the time for the volatility to be solved.
    date: Date,
    root: f64,
}

impl Period {
    /// Value and slope of the option out of the money. The one in the money differs by the same
    /// amount for every volatility.
    fn slopes(
        &self,
        kind: VolatilityKind,
        strike: f64,
        volatility: f64,
        root: f64,
    ) -> Result<(f64, f64)> {
        let option = if strike >= self.forward {
            OptionKind::Call
        } else {
            OptionKind::Put
        };
        let s = kind.slopes(option, self.forward, strike, volatility * root)?;
        Ok((self.weight * s.value, self.weight * s.deviation * root))
    }
}

fn check_quote(volatility: f64) -> Result<f64> {
    if volatility > 0.0 && volatility.is_finite() {
        return Ok(volatility);
    }
    Err(Error::invalid(format!(
        "a quoted volatility must be more than zero, got {volatility}"
    )))
}

impl CapQuotes {
    /// One volatility for each length, at the money. Volatilities solved from it apply to all
    /// strikes.
    pub fn at_the_money(index: impl Into<RateIndex>, quotes: &[(Tenor, f64)]) -> Result<Self> {
        let one = |&(tenor, quote)| (tenor, vec![(CapStrike::AtTheMoney, quote)]);
        Self::by_strike(index, &quotes.iter().map(one).collect::<Vec<_>>())
    }

    /// Volatilities by strike for each of several lengths, which must increase. Each length can
    /// have its own strikes. Between them volatility follows straight lines, and beyond them it
    /// stays the same.
    pub fn by_strike(
        index: impl Into<RateIndex>,
        smiles: &[(Tenor, Vec<(CapStrike, f64)>)],
    ) -> Result<Self> {
        if smiles.is_empty() {
            return Err(Error::invalid("no quotes given"));
        }
        let (mut rows, mut quotes) = (Vec::new(), Vec::new());
        for (tenor, smile) in smiles {
            if smile.is_empty() {
                return Err(Error::invalid(format!("no quotes given for {tenor}")));
            }
            let strikes: Vec<CapStrike> = smile.iter().map(|q| q.0).collect();
            for (i, strike) in strikes.iter().enumerate() {
                if let CapStrike::Rate(rate) = strike {
                    finite("strike", *rate)?;
                }
                if strikes[..i].contains(strike) {
                    return Err(Error::invalid(format!(
                        "{tenor} has two quotes at {strike}"
                    )));
                }
            }
            rows.push(Row {
                tenor: *tenor,
                strikes,
                first: quotes.len(),
            });
            for quote in smile {
                quotes.push(check_quote(quote.1)?);
            }
        }
        Ok(Self {
            index: index.into(),
            rows: rows.into(),
            quotes: quotes.into(),
            kind: VolatilityKind::default(),
            day_count: DayCount::Actual365Fixed,
            step: None,
            accrual: None,
            payment_lag: None,
            first_period: None,
            discount_curve: None,
            falling_quotes: false,
            whole_periods: false,
            extrapolate: false,
        })
    }

    /// Says what the volatilities measure, quoted and solved ones alike.
    pub fn with_kind(mut self, kind: VolatilityKind) -> Result<Self> {
        self.kind = kind.check()?;
        Ok(self)
    }

    /// Measures time with another day count than ACT/365F.
    pub fn with_day_count(mut self, day_count: DayCount) -> Result<Self> {
        self.day_count = additive(day_count)?;
        Ok(self)
    }

    /// See [`CapFloor::with_step`].
    pub fn with_step(mut self, step: Tenor) -> Self {
        self.step = Some(step);
        self
    }

    /// See [`CapFloor::with_accrual`].
    pub fn with_accrual(mut self, accrual: OvernightAccrual) -> Self {
        self.accrual = Some(accrual);
        self
    }

    /// See [`CapFloor::with_payment_lag`].
    pub fn with_payment_lag(mut self, days: i32) -> Self {
        self.payment_lag = Some(days);
        self
    }

    /// See [`CapFloor::with_first_period`].
    pub fn with_first_period(mut self, included: bool) -> Self {
        self.first_period = Some(included);
        self
    }

    /// Discounts payments on a named curve instead of the index's own.
    pub fn with_discount_curve(mut self, name: impl Into<String>) -> Self {
        self.discount_curve = Some(name.into());
        self
    }

    /// Reads quotes for averaged overnight rates as volatilities that fall to zero during each
    /// period, instead of constant ones.
    pub fn with_falling_quotes(mut self) -> Self {
        self.falling_quotes = true;
        self
    }

    /// Solves for volatilities of averaged overnight rates that stay constant during each period.
    /// See [`CapletVolatility::with_whole_periods`].
    pub fn with_whole_periods(mut self) -> Self {
        self.whole_periods = true;
        self
    }

    /// Allows periods after those of the longest cap, at its last volatilities.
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
        for &quote in quotes {
            check_quote(quote)?;
        }
        self.quotes = quotes.into();
        Ok(self)
    }

    /// Adds the same amount to every quote.
    pub fn with_shift(self, shift: f64) -> Result<Self> {
        finite("volatility shift", shift)?;
        let quotes: Vec<f64> = self.quotes.iter().map(|q| q + shift).collect();
        self.with_quotes(&quotes)
    }

    /// The floating rate.
    pub fn index(&self) -> RateIndex {
        self.index
    }

    /// Day count that turns dates into times.
    pub fn day_count(&self) -> DayCount {
        self.day_count
    }

    /// The quotes, with a label for each: the length, followed by the strike or `ATM`.
    pub fn quotes(&self) -> Vec<(String, f64)> {
        let labels = self.rows.iter().flat_map(|row| {
            let one = |strike: &CapStrike| format!("{} {strike}", row.tenor);
            row.strikes.iter().map(one).collect::<Vec<_>>()
        });
        labels.zip(self.quotes.iter().copied()).collect()
    }

    /// Curve on which payments are discounted.
    pub(crate) fn discount_name(&self) -> &str {
        self.discount_curve.as_deref().unwrap_or(self.index.name())
    }

    fn cap(&self, as_of: Date, tenor: Tenor) -> Result<CapFloor> {
        let mut cap = CapFloor::new(self.index, as_of, tenor, RateLimits::Cap(0.0))?;
        if let Some(step) = self.step {
            cap = cap.with_step(step)?;
        }
        if let Some(accrual) = self.accrual {
            cap = cap.with_accrual(accrual)?;
        }
        if let Some(days) = self.payment_lag {
            cap = cap.with_payment_lag(days)?;
        }
        if let Some(included) = self.first_period {
            cap = cap.with_first_period(included)?;
        }
        Ok(match &self.discount_curve {
            Some(name) => cap.with_discount_curve(name.as_str()),
            None => cap,
        })
    }

    /// Reports what needs no curve to be wrong.
    pub(crate) fn check_from(&self, as_of: Date) -> Result<()> {
        let mut last: Option<(Tenor, Date)> = None;
        for row in self.rows.iter() {
            let end = self.cap(as_of, row.tenor)?.periods().last().map(|p| p.1);
            let Some(end) = end else { continue };
            if let Some((tenor, before)) = last
                && end <= before
            {
                return Err(Error::invalid(format!(
                    "lengths must increase, got {} after {tenor}",
                    row.tenor
                )));
            }
            last = Some((row.tenor, end));
        }
        Ok(())
    }

    /// Finds the volatilities of single periods.
    pub(crate) fn solve(&self, market: &Market) -> Result<SolvedCaps> {
        let as_of = market.as_of();
        let clock = |whole: bool| -> Result<CapletVolatility> {
            let clock = CapletVolatility::flat(0.0)?.with_day_count(self.day_count)?;
            Ok(if whole {
                clock.with_whole_periods()
            } else {
                clock
            })
        };
        let quoted = clock(!self.falling_quotes)?;
        let own = clock(self.whole_periods)?;
        let forecast = View::<f64>::Constant(market.curve(self.index.name())?);
        let discount = View::<f64>::Constant(market.curve(self.discount_name())?);
        let count = self.quotes.len();

        let mut smiles: Vec<(Date, Vec<(f64, f64)>)> = Vec::new();
        let mut slopes: Vec<Vec<f64>> = Vec::new();
        // Quoted time of each length, and the volatility solved for each quote.
        let mut times = Vec::with_capacity(self.rows.len());
        let mut found = vec![0.0; count];
        for row in self.rows.iter() {
            let plan = self.cap(as_of, row.tenor)?.plan(market)?;
            let (mut annuity, mut floating) = (0.0, 0.0);
            let mut periods = Vec::with_capacity(plan.caplets.len());
            for caplet in &plan.caplets {
                let weight = discount.discount(caplet.pay)? * caplet.accrual;
                let forward: f64 = caplet.rate.value(&forecast)?;
                annuity += weight;
                floating += weight * forward;
                let (date, years) = caplet.years(&own, market);
                // Rates that are known have no volatility.
                if years > 0.0 {
                    periods.push(Period {
                        weight,
                        forward,
                        quoted: caplet.years(&quoted, market).1.sqrt(),
                        // Volatilities start on the day after the market date.
                        date: date.max(as_of.add_days(1)?),
                        root: years.sqrt(),
                    });
                }
            }
            let before = smiles.last().map(|s| s.0);
            let is_new = |p: &&Period| before.is_none_or(|last| p.date > last);
            let new: Vec<&Period> = periods.iter().filter(is_new).collect();
            let (Some(from), Some(to)) = (new.first(), new.last()) else {
                return Err(Error::invalid(format!(
                    "a cap over {} has no period that shorter ones do not have",
                    row.tenor
                )));
            };
            let shorter = if smiles.is_empty() {
                None
            } else {
                Some(CapletVolatility::by_strike(&smiles)?.with_day_count(self.day_count)?)
            };

            let mut nodes: Vec<(f64, f64, Vec<f64>)> = Vec::with_capacity(row.strikes.len());
            for (i, strike) in row.strikes.iter().enumerate() {
                let place = row.first + i;
                let rate = match strike {
                    CapStrike::Rate(rate) => *rate,
                    CapStrike::AtTheMoney => floating / annuity,
                };
                if let VolatilityKind::Lognormal { shift } = self.kind
                    && rate + shift <= 0.0
                {
                    return Err(Error::invalid(format!(
                        "a lognormal volatility with a shift of {shift} needs a strike above {}, \
                         got {rate}",
                        -shift
                    )));
                }
                // What the quote leaves for the new periods, and how that depends on quotes.
                let mut target = 0.0;
                let mut slope = vec![0.0; count];
                for period in &periods {
                    let quote = self.quotes[place];
                    let (value, vega) = period.slopes(self.kind, rate, quote, period.quoted)?;
                    target += value;
                    slope[place] += vega;
                }
                if let Some(shorter) = &shorter {
                    for period in periods.iter().filter(|p| !is_new(p)) {
                        let found = shorter.locate(as_of, period.date, rate, f64::NAN)?;
                        let (volatility, shares) = (found.level, found.shares);
                        let (value, vega) =
                            period.slopes(self.kind, rate, volatility, period.root)?;
                        target -= value;
                        for (node, share) in shares {
                            for (total, part) in slope.iter_mut().zip(&slopes[node]) {
                                *total -= vega * share * part;
                            }
                        }
                    }
                }
                let at = |volatility: f64| -> Result<(f64, f64)> {
                    let mut sum = (0.0, 0.0);
                    for period in &new {
                        let (value, vega) =
                            period.slopes(self.kind, rate, volatility, period.root)?;
                        sum = (sum.0 + value, sum.1 + vega);
                    }
                    Ok(sum)
                };
                let label = || format!("the {} {} {strike} quote", self.index, row.tenor);
                if target <= 0.0 {
                    return Err(Error::ImpossiblePrice(format!(
                        "{} is too low: shorter caps alone make the cap worth more, or the strike \
                         is too far away to tell",
                        label()
                    )));
                }
                let volatility = solve(target, at).map_err(|e| match e {
                    Error::ImpossiblePrice(_) => Error::ImpossiblePrice(format!(
                        "{} is too high: no volatility of its last periods gives it",
                        label()
                    )),
                    other => other,
                })?;
                let vega = at(volatility)?.1;
                for part in &mut slope {
                    *part /= vega;
                }
                found[place] = volatility;
                nodes.push((rate, volatility, slope));
            }
            nodes.sort_by(|a, b| a.0.total_cmp(&b.0));
            if let Some(pair) = nodes.windows(2).find(|w| w[0].0 >= w[1].0) {
                return Err(Error::invalid(format!(
                    "{} is quoted twice for {}, once as at the money",
                    pair[0].0, row.tenor
                )));
            }
            times.push(periods.last().map_or(0.0, |p| p.quoted * p.quoted));
            let ends = if from.date < to.date {
                vec![from.date, to.date]
            } else {
                vec![to.date]
            };
            for date in ends {
                smiles.push((date, nodes.iter().map(|n| (n.0, n.1)).collect()));
                slopes.extend(nodes.iter().map(|n| n.2.clone()));
            }
        }

        let mut surface = CapletVolatility::by_strike(&smiles)?
            .with_kind(self.kind)?
            .with_day_count(self.day_count)?;
        if self.whole_periods {
            surface = surface.with_whole_periods();
        }
        if self.extrapolate {
            surface = surface.with_extrapolation();
        }
        Ok(SolvedCaps {
            surface,
            slopes,
            unusual: self.unusual(&times, &found),
        })
    }

    /// Quotes that differ a lot from those of the next lengths at the same strike.
    fn unusual(&self, times: &[f64], found: &[f64]) -> Vec<(String, UnusualQuote)> {
        let mut result = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            for (j, strike) in row.strikes.iter().enumerate() {
                let place = row.first + j;
                let other = |row: &Row| {
                    let column = row.strikes.iter().position(|s| s == strike)?;
                    Some(row.first + column)
                };
                let before = i.checked_sub(1).and_then(|i| other(&self.rows[i]));
                let after = self.rows.get(i + 1).and_then(other);
                let label = || format!("{} {strike}", row.tenor);
                if let Some(before) = before {
                    let variance = |place: usize, time: f64| self.quotes[place].powi(2) * time;
                    if variance(place, times[i]) < variance(before, times[i - 1]) {
                        result.push((label(), UnusualQuote::FallingVariance));
                    }
                    if let Some(after) = after {
                        let (low, high) = (
                            found[before].min(found[after]),
                            found[before].max(found[after]),
                        );
                        if found[place] < low / 1.5 || found[place] > 1.5 * high {
                            result.push((label(), UnusualQuote::Jump));
                        }
                    }
                }
            }
        }
        result
    }
}
