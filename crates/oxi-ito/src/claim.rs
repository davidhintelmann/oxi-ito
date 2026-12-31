// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. The geometric average as control variate is that of A. G. Z.
// Kemna and A. C. F. Vorst, "A pricing method for options based on average asset values"
// (1990).

//! What options pay on simulated paths.

use oxi_ito_math::{exp, ln};
use oxi_ito_time::Date;

use crate::black::black;
use crate::contract::Contract;
use crate::finite_difference::{Gridded, Part, Rights};
use crate::route::Route;
use crate::{
    AmericanOption, AsianOption, BarrierOption, BermudanOption, DigitalOption, Error,
    EuropeanOption, Knock, LookbackOption, Market, OptionKind, PayoffOption, Payout, Result,
    TouchOption,
};

/// Prices that a payoff looks at, on some paths.
pub(crate) struct Seen<'a> {
    /// Number of paths.
    pub(crate) width: usize,
    /// For each underlying, the prices of all paths on one day after another.
    pub(crate) prices: Vec<&'a [f64]>,
    /// Value at expiry of one unit of money paid on each day.
    pub(crate) later: &'a [f64],
}

impl<'a> Seen<'a> {
    /// Prices of one underlying on one of the days.
    pub(crate) fn on(&self, underlying: usize, day: usize) -> &'a [f64] {
        &self.prices[underlying][day * self.width..(day + 1) * self.width]
    }

    pub(crate) fn days(&self) -> usize {
        self.later.len()
    }

    /// Prices of the first underlying at expiry, which is the last day.
    fn last(&self) -> &'a [f64] {
        self.on(0, self.days() - 1)
    }
}

/// What one unit pays at expiry on each path. The last day to look at is always expiry.
pub(crate) trait Payoff: Send + Sync {
    /// Whether a small move of the prices can change the payoff by much.
    fn jumps(&self) -> bool {
        false
    }

    /// Something that pays almost the same and whose value is known. `days` gives the
    /// stage that ends on each day to look at, if it is not today.
    fn control(&self, _route: &Route, _lift: f64, _days: &[Option<usize>]) -> Option<Control> {
        None
    }

    fn pay(&self, seen: &Seen, paid: &mut [f64]) -> Result<()>;

    /// What exercise pays on each path at these prices of every underlying, for an option that
    /// can be exercised early.
    fn amounts(&self, _prices: &[&[f64]]) -> Result<Vec<f64>> {
        Err(Error::Unsupported(
            "this option cannot be exercised early".to_owned(),
        ))
    }

    /// Whether the order of the prices matters, rather than which underlying has which.
    fn sorts(&self) -> bool {
        false
    }
}

/// The logarithm of a price or an average: a constant, and a factor for the draw of each stage.
type Log = (f64, Vec<f64>);

/// An option between two lognormal numbers, or one and a constant.
#[derive(Debug, Clone)]
pub(crate) struct Control {
    sign: f64,
    first: Log,
    second: Option<Log>,
    constant: f64,
    expected: f64,
}

impl Control {
    fn new(kind: OptionKind, first: Log, second: Option<Log>, constant: f64) -> Self {
        let square = |x: &[f64]| x.iter().map(|x| x * x).sum::<f64>();
        let mean = |x: &Log| exp(x.0 + 0.5 * square(&x.1));
        let expected = match &second {
            Some(second) => {
                let gaps: Vec<f64> = first.1.iter().zip(&second.1).map(|(a, b)| a - b).collect();
                black(kind, mean(&first), mean(second), square(&gaps).sqrt(), 1.0)
            }
            None if constant > 0.0 => {
                black(kind, mean(&first), constant, square(&first.1).sqrt(), 1.0)
            }
            // Exercise is certain, or never happens.
            None => (kind.sign() * (mean(&first) - constant)).max(0.0),
        };
        Self {
            sign: kind.sign(),
            first,
            second,
            constant,
            expected,
        }
    }

    /// Takes away what the control pays more than expected.
    pub(crate) fn apply(&self, moves: &[f64], paid: &mut [f64]) {
        let width = paid.len();
        let build = |log: &Log| {
            let mut all = vec![log.0; width];
            for (factor, z) in log.1.iter().zip(moves.chunks(width)) {
                if *factor != 0.0 {
                    all.iter_mut().zip(z).for_each(|(x, z)| *x += factor * z);
                }
            }
            oxi_ito_math::exp_all(&mut all);
            all
        };
        let first = build(&self.first);
        let second = match &self.second {
            Some(log) => build(log),
            None => vec![self.constant; width],
        };
        for ((x, a), b) in paid.iter_mut().zip(first).zip(second) {
            *x -= (self.sign * (a - b)).max(0.0) - self.expected;
        }
    }
}

/// An option that can be simulated.
pub(crate) trait Simulated {
    /// The terms for each underlying. The first has the quantity.
    fn contracts(&self, market: &Market) -> Result<Vec<Contract>>;

    /// Strike of the one volatility to use for an underlying, if there is one.
    fn strike(&self, underlying: usize, market: &Market) -> Result<Option<f64>>;

    /// Row by row.
    fn correlations(&self, _: &Market) -> Result<Vec<f64>> {
        Ok(vec![1.0])
    }

    fn rights(&self) -> Rights {
        Rights::AtExpiry
    }

    /// The curve for discounting and the day of payment for exercise on a date, if the first
    /// underlying does not decide them.
    fn payment(&self, _: &Market, _exercised: Date) -> Result<Option<(String, Date)>> {
        Ok(None)
    }

    /// Hints on where prices matter most, for the search for local volatility.
    fn parts(&self) -> Vec<Part> {
        Vec::new()
    }

    /// Days on which prices matter apart from expiry, in any order, and what is paid.
    fn payoff<'a>(&'a self, market: &'a Market) -> Result<(Vec<i32>, Box<dyn Payoff + 'a>)>;
}

/// Pays by the price at expiry.
struct AtExpiry {
    parts: Vec<Part>,
    jumps: bool,
}

impl Payoff for AtExpiry {
    fn jumps(&self) -> bool {
        self.jumps
    }

    fn pay(&self, seen: &Seen, paid: &mut [f64]) -> Result<()> {
        self.add(seen.last(), paid)
    }

    fn amounts(&self, prices: &[&[f64]]) -> Result<Vec<f64>> {
        let mut paid = vec![0.0; prices[0].len()];
        self.add(prices[0], &mut paid)?;
        Ok(paid)
    }
}

impl AtExpiry {
    fn add(&self, prices: &[f64], paid: &mut [f64]) -> Result<()> {
        for part in &self.parts {
            for (total, x) in paid.iter_mut().zip(part.payoff.amounts(prices)?) {
                *total += part.sign * x;
            }
        }
        Ok(())
    }
}

macro_rules! at_expiry {
    ($($option:ident $jumps:literal)*) => {$(
        impl Simulated for $option {
            fn contracts(&self, _: &Market) -> Result<Vec<Contract>> {
                Ok(vec![self.contract().clone()])
            }

            fn strike(&self, _: usize, _: &Market) -> Result<Option<f64>> {
                Ok(self.single_strike())
            }

            fn parts(&self) -> Vec<Part> {
                Gridded::parts(self)
            }

            fn rights(&self) -> Rights {
                Gridded::rights(self)
            }

            fn payoff<'a>(&'a self, _: &'a Market) -> Result<(Vec<i32>, Box<dyn Payoff + 'a>)> {
                let parts = Gridded::parts(self);
                Ok((Vec::new(), Box::new(AtExpiry { parts, jumps: $jumps })))
            }
        }
    )*};
}

at_expiry!(EuropeanOption false AmericanOption false BermudanOption false DigitalOption true
    PayoffOption true);

/// Days from the market date to a date.
fn days_to(market: &Market, date: Date) -> i32 {
    date.unix_days() - market.as_of().unix_days()
}

/// Pays on an average.
struct OnAverage {
    kind: OptionKind,
    /// None if the average is the strike.
    strike: Option<f64>,
    geometric: bool,
    /// Number of prices, with those already known.
    count: f64,
    /// Sum of those known or of their logarithms.
    known: f64,
    /// Number of prices still to come, which are the first ones to look at.
    left: usize,
}

impl Payoff for OnAverage {
    fn control(&self, route: &Route, lift: f64, days: &[Option<usize>]) -> Option<Control> {
        if self.geometric || self.left == 0 {
            return None;
        }
        let roots: Vec<f64> = route.variances()?.iter().map(|v| v.sqrt()).collect();
        // Logarithm of the varying part at the end of a stage.
        let mut total = 0.0;
        let mut means = Vec::with_capacity(roots.len());
        for (forward, root) in route.forwards.iter().zip(&roots) {
            total += root * root;
            means.push(ln(forward * lift) - 0.5 * total);
        }
        let left = self.left as f64;
        let mut average = (0.0, vec![0.0; roots.len()]);
        let mut floor = self.known / self.count;
        for day in &days[..self.left] {
            match *day {
                None => {
                    average.0 += ln(route.spot * lift) / left;
                    floor += route.start / self.count;
                }
                Some(stage) => {
                    average.0 += means[stage] / left;
                    floor += route.floor(stage) / self.count;
                    let own = average.1.iter_mut().zip(&roots).take(stage + 1);
                    own.for_each(|(x, root)| *x += root / left);
                }
            }
        }
        average.0 += ln(left / self.count);
        match self.strike {
            Some(strike) => Some(Control::new(self.kind, average, None, strike - floor)),
            None => {
                let last = days.last().copied().flatten()?;
                // A constant between two lognormal numbers has no formula.
                if floor != 0.0 || route.floor(last) != 0.0 {
                    return None;
                }
                let price = (means[last], roots);
                Some(Control::new(self.kind, price, Some(average), 0.0))
            }
        }
    }

    fn pay(&self, seen: &Seen, paid: &mut [f64]) -> Result<()> {
        paid.fill(self.known);
        for day in 0..self.left {
            for (total, &price) in paid.iter_mut().zip(seen.on(0, day)) {
                *total += if self.geometric { ln(price) } else { price };
            }
        }
        let sign = self.kind.sign();
        for (x, &last) in paid.iter_mut().zip(seen.last()) {
            let average = if self.geometric {
                exp(*x / self.count)
            } else {
                *x / self.count
            };
            let gain = match self.strike {
                Some(strike) => average - strike,
                None => last - average,
            };
            *x = (sign * gain).max(0.0);
        }
        Ok(())
    }
}

impl Simulated for AsianOption {
    fn contracts(&self, _: &Market) -> Result<Vec<Contract>> {
        Ok(vec![self.contract().clone()])
    }

    fn strike(&self, _: usize, _: &Market) -> Result<Option<f64>> {
        Ok(None)
    }

    fn payoff<'a>(&'a self, market: &'a Market) -> Result<(Vec<i32>, Box<dyn Payoff + 'a>)> {
        let known = self.known(market)?;
        let rest = &self.dates()[known.len()..];
        let payoff = OnAverage {
            kind: self.kind(),
            strike: self.strike(),
            geometric: self.is_geometric(),
            count: self.dates().len() as f64,
            known: if self.is_geometric() {
                known.iter().map(|p| ln(*p)).sum()
            } else {
                known.iter().sum()
            },
            left: rest.len(),
        };
        let days = rest.iter().map(|&d| days_to(market, d)).collect();
        Ok((days, Box::new(payoff)))
    }
}

/// Pays on the highest or lowest price.
struct OnExtreme {
    /// 1 for the highest price and -1 for the lowest.
    side: f64,
    strike: Option<f64>,
    so_far: Option<f64>,
    /// Which of the days count.
    counts: Vec<bool>,
}

impl Payoff for OnExtreme {
    fn pay(&self, seen: &Seen, paid: &mut [f64]) -> Result<()> {
        let worst = -f64::INFINITY;
        // Highest price, or minus the lowest one.
        paid.fill(self.so_far.map_or(worst, |p| p * self.side));
        for day in (0..seen.days()).filter(|&i| self.counts[i]) {
            for (best, price) in paid.iter_mut().zip(seen.on(0, day)) {
                *best = best.max(price * self.side);
            }
        }
        for (x, last) in paid.iter_mut().zip(seen.last()) {
            let gain = *x - self.strike.unwrap_or(*last) * self.side;
            *x = gain.max(0.0);
        }
        Ok(())
    }
}

/// All days to look at, with expiry, and which of them count.
fn with_expiry(mut days: Vec<i32>, expiry: i32) -> (Vec<i32>, Vec<bool>) {
    days.sort_unstable();
    let ends = days.last() == Some(&expiry);
    let mut counts = vec![true; days.len()];
    if !ends {
        days.push(expiry);
        counts.push(false);
    }
    (days, counts)
}

impl Simulated for LookbackOption {
    fn contracts(&self, _: &Market) -> Result<Vec<Contract>> {
        Ok(vec![self.contract().clone()])
    }

    fn strike(&self, _: usize, _: &Market) -> Result<Option<f64>> {
        Ok(None)
    }

    fn payoff<'a>(&'a self, market: &'a Market) -> Result<(Vec<i32>, Box<dyn Payoff + 'a>)> {
        let contract = self.contract();
        let mut days = contract.looks(market, self.is_watched_daily())?;
        if contract.watched.is_none() {
            // Prices count from now on.
            days.push(0);
        }
        let (days, counts) = with_expiry(days, days_to(market, contract.expiry));
        if self.strike().is_none() && self.extreme().is_none() && !counts.contains(&true) {
            return Err(Error::invalid(
                "no price is left to look at, so with_extreme must give the best price so far",
            ));
        }
        let payoff = OnExtreme {
            side: self.side(),
            strike: self.strike(),
            so_far: self.extreme(),
            counts,
        };
        Ok((days, Box::new(payoff)))
    }
}

/// Pays by whether a level was touched, and when.
struct OnTouch<'a> {
    outside: Box<dyn Fn(f64) -> bool + Send + Sync + 'a>,
    counts: Vec<bool>,
    /// Paid at expiry by the price then: without a touch and with one.
    amounts: [Box<dyn Fn(f64) -> f64 + Send + Sync + 'a>; 2],
    /// Paid on the touch, as a constant and a slope.
    at_once: (f64, f64),
}

impl Payoff for OnTouch<'_> {
    fn jumps(&self) -> bool {
        true
    }

    fn pay(&self, seen: &Seen, paid: &mut [f64]) -> Result<()> {
        let mut touched = vec![false; seen.width];
        for day in (0..seen.days()).filter(|&i| self.counts[i]) {
            let later = seen.later[day];
            for ((x, done), &price) in paid.iter_mut().zip(&mut touched).zip(seen.on(0, day)) {
                if !*done && (self.outside)(price) {
                    *done = true;
                    *x = (self.at_once.0 + self.at_once.1 * price) * later;
                }
            }
        }
        for ((x, done), &last) in paid.iter_mut().zip(touched).zip(seen.last()) {
            *x += (self.amounts[usize::from(done)])(last);
        }
        Ok(())
    }
}

/// An amount by the price at expiry.
type Amount<'a> = Box<dyn Fn(f64) -> f64 + Send + Sync + 'a>;

fn constant<'a>(amount: f64) -> Amount<'a> {
    Box::new(move |_| amount)
}

impl Simulated for BarrierOption {
    fn contracts(&self, _: &Market) -> Result<Vec<Contract>> {
        Ok(vec![self.contract().clone()])
    }

    fn strike(&self, _: usize, _: &Market) -> Result<Option<f64>> {
        Ok(self.single_strike())
    }

    fn parts(&self) -> Vec<Part> {
        Gridded::parts(self)
    }

    fn payoff<'a>(&'a self, market: &'a Market) -> Result<(Vec<i32>, Box<dyn Payoff + 'a>)> {
        let contract = self.contract();
        let barrier = self.barrier();
        let days = contract.looks(market, barrier.is_watched_daily())?;
        let (days, counts) = with_expiry(days, days_to(market, contract.expiry));
        let (sign, strike) = (self.kind().sign(), self.strike());
        let vanilla = || -> Amount<'a> { Box::new(move |s| (sign * (s - strike)).max(0.0)) };
        let rebate = self.rebate();
        let (amounts, at_once) = match (self.knock(), self.is_rebate_at_expiry()) {
            (Knock::Out, false) => ([vanilla(), constant(0.0)], rebate),
            (Knock::Out, true) => ([vanilla(), constant(rebate)], 0.0),
            (Knock::In, _) => ([constant(rebate), vanilla()], 0.0),
        };
        let payoff = OnTouch {
            outside: Box::new(move |price| barrier.is_outside(price)),
            counts,
            amounts,
            at_once: (at_once, 0.0),
        };
        Ok((days, Box::new(payoff)))
    }
}

impl Simulated for TouchOption {
    fn contracts(&self, _: &Market) -> Result<Vec<Contract>> {
        Ok(vec![self.contract().clone()])
    }

    fn strike(&self, _: usize, _: &Market) -> Result<Option<f64>> {
        Ok(self.single_strike())
    }

    fn parts(&self) -> Vec<Part> {
        Gridded::parts(self)
    }

    fn payoff<'a>(&'a self, market: &'a Market) -> Result<(Vec<i32>, Box<dyn Payoff + 'a>)> {
        let contract = self.contract();
        let barrier = self.barrier();
        let days = contract.looks(market, barrier.is_watched_daily())?;
        let (days, counts) = with_expiry(days, days_to(market, contract.expiry));
        let payout: Payout = TouchOption::payout(self);
        let (fixed, slope) = payout.line();
        let pays = || -> Amount<'a> { Box::new(move |s| fixed + slope * s) };
        let (amounts, at_once) = match (self.is_one_touch(), self.is_paid_at_expiry()) {
            (true, false) => ([constant(0.0), constant(0.0)], (fixed, slope)),
            (true, true) => ([constant(0.0), pays()], (0.0, 0.0)),
            (false, _) => ([pays(), constant(0.0)], (0.0, 0.0)),
        };
        let payoff = OnTouch {
            outside: Box::new(move |price| barrier.is_outside(price)),
            counts,
            amounts,
            at_once,
        };
        Ok((days, Box::new(payoff)))
    }
}
