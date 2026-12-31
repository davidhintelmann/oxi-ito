// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use oxi_ito_math::{exp, ln};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use oxi_ito_math::{Dual, Real, Spline, brent};
use oxi_ito_time::{Date, DayCount};

use crate::bootstrap::WIDTH;
use crate::contract::Contract;
use crate::course::{Course, Extreme, POINTS, slope_at, untouched};
use crate::curve::View;
use crate::engine::gradient;
use crate::grid::{
    self, Claim, Event, Exercise, Knocked, Mesh, Moment, Spread, Step, Target, calibrate,
};
use crate::heston::{self, CALM};
use crate::plane::{self, Crowd, Stretch, Swing, Variances};
use crate::quanto::{Pull, QuantoRisk};
use crate::rest::{rest_variance, too_much};
use crate::underlying::Dividends;
use crate::{Error, Market, OptionKind, OptionValue, Result, Underlying, Volatility};

/// What an option pays at each price of its underlying, computed by user code.
///
/// Used by [`PayoffOption`](crate::PayoffOption).
pub trait CustomPayoff: Send + Sync + fmt::Debug {
    /// One amount for each price, in the same order. Prices rise and are not negative.
    fn values(&self, prices: &[f64]) -> Result<Vec<f64>>;
}

/// An amount by price, for one unit.
#[derive(Debug, Clone)]
pub(crate) enum Profile {
    /// Straight lines. Each starts above a price and has a constant and a slope.
    Lines(Vec<(f64, f64, f64)>),
    /// User code, and the prices at which it bends or jumps, in order.
    Custom(Arc<dyn CustomPayoff>, Vec<f64>),
}

impl Profile {
    pub(crate) fn everywhere(constant: f64, slope: f64) -> Self {
        Self::Lines(vec![(f64::NEG_INFINITY, constant, slope)])
    }

    /// One line up to a price and another above it.
    pub(crate) fn split(price: f64, below: (f64, f64), above: (f64, f64)) -> Self {
        Self::Lines(vec![
            (f64::NEG_INFINITY, below.0, below.1),
            (price, above.0, above.1),
        ])
    }

    /// What an ordinary option pays.
    pub(crate) fn vanilla(kind: OptionKind, strike: f64) -> Self {
        match kind {
            OptionKind::Call => Self::split(strike, (0.0, 0.0), (-strike, 1.0)),
            OptionKind::Put => Self::split(strike, (strike, -1.0), (0.0, 0.0)),
        }
    }

    /// Subtracts an amount of cash.
    pub(crate) fn less(self, cash: f64) -> Self {
        match self {
            Self::Lines(lines) => Self::Lines(
                lines
                    .into_iter()
                    .map(|(p, a, b)| (p, a - cash, b))
                    .collect(),
            ),
            custom => custom,
        }
    }

    /// The same by the price before it falls by a dividend.
    fn before(&self, drop: f64) -> Self {
        match self {
            _ if drop == 0.0 => self.clone(),
            Self::Lines(lines) => {
                let one = |&(p, a, b): &(f64, f64, f64)| (p + drop, a - b * drop, b);
                Self::Lines(lines.iter().map(one).collect())
            }
            Self::Custom(payoff, bends) => {
                let payoff = Before {
                    payoff: payoff.clone(),
                    drop,
                };
                Self::Custom(Arc::new(payoff), bends.iter().map(|b| b + drop).collect())
            }
        }
    }

    /// Amounts at the nodes of a mesh, and averages around them.
    ///
    /// Averages keep the error small where the payoff jumps or bends between nodes.
    pub(crate) fn on(&self, mesh: &Mesh) -> Result<(Vec<f64>, Vec<f64>)> {
        match self {
            Self::Lines(lines) => {
                let line = |price: f64| {
                    let found = lines.iter().rev().find(|l| l.0 < price);
                    found.map_or(0.0, |l| l.1 + l.2 * price)
                };
                let average = |i: usize| {
                    let (low, high) = mesh.cell(i);
                    if !lines.iter().any(|l| l.0 > low && l.0 < high) {
                        return line(mesh.prices[i]);
                    }
                    let mut total = 0.0;
                    for (k, &(start, a, b)) in lines.iter().enumerate() {
                        let end = lines.get(k + 1).map_or(high, |l| l.0.min(high));
                        let start = start.max(low);
                        if end > start {
                            total += (end - start) * (a + 0.5 * b * (start + end));
                        }
                    }
                    total / (high - low)
                };
                let points = mesh.prices.iter().map(|&p| line(p)).collect();
                Ok((points, (0..mesh.len()).map(average).collect()))
            }
            Self::Custom(_, bends) => {
                // Nodes, with the middles of equal parts between them.
                const PARTS: usize = 8;
                let p = &mesh.prices;
                let mut prices = Vec::with_capacity(p.len() * (PARTS + 1));
                for pair in p.windows(2) {
                    prices.push(pair[0]);
                    let part = (pair[1] - pair[0]) / PARTS as f64;
                    prices.extend((0..PARTS).map(|k| pair[0] + part * (k as f64 + 0.5)));
                }
                prices.push(p[p.len() - 1]);
                // Cells with bends are divided there, so that straight lines between
                // bends give the same averages as in `Lines`.
                let mut pieces = Vec::new();
                let mut next = 0;
                for i in 0..p.len() {
                    let (low, high) = mesh.cell(i);
                    while bends.get(next).is_some_and(|&b| b <= low) {
                        next += 1;
                    }
                    let mut start = low;
                    while let Some(&bend) = bends.get(next).filter(|&&b| b < high) {
                        pieces.push((i, start, bend));
                        start = bend;
                        next += 1;
                    }
                    if start > low {
                        pieces.push((i, start, high));
                    }
                }
                let nodes = prices.len();
                for &(_, start, end) in &pieces {
                    let part = (end - start) / PARTS as f64;
                    prices.extend((0..PARTS).map(|k| start + part * (k as f64 + 0.5)));
                }
                let values = self.amounts(&prices)?;

                let point = |i: usize| values[i * (PARTS + 1)];
                let mean = |x: &[f64]| x.iter().sum::<f64>() / x.len() as f64;
                let average = |i: usize| {
                    let (low, high) = mesh.cell(i);
                    let at = i * (PARTS + 1);
                    let half = PARTS / 2;
                    let first = if i > 0 { at - half } else { at };
                    let last = if i + 1 < p.len() { at + half } else { at };
                    if is_straight(&prices[first..=last], &values[first..=last]) {
                        return values[at];
                    }
                    let mut total = 0.0;
                    if i > 0 {
                        total += (p[i] - low) * mean(&values[first..at]);
                    }
                    if i + 1 < p.len() {
                        total += (high - p[i]) * mean(&values[at + 1..=last]);
                    }
                    total / (high - low)
                };
                let points = (0..p.len()).map(point).collect();
                let mut averages: Vec<f64> = (0..p.len()).map(average).collect();
                for &(i, ..) in &pieces {
                    averages[i] = 0.0;
                }
                for (&(i, start, end), x) in pieces.iter().zip(values[nodes..].chunks(PARTS)) {
                    let (low, high) = mesh.cell(i);
                    averages[i] += (end - start) * mean(x) / (high - low);
                }
                Ok((points, averages))
            }
        }
    }

    /// Amounts at any prices, in any order.
    pub(crate) fn amounts(&self, prices: &[f64]) -> Result<Vec<f64>> {
        match self {
            Self::Lines(lines) => {
                let line = |&price: &f64| {
                    let found = lines.iter().rev().find(|l| l.0 < price);
                    found.map_or(0.0, |l| l.1 + l.2 * price)
                };
                Ok(prices.iter().map(line).collect())
            }
            Self::Custom(payoff, _) => {
                // User code may count on prices that rise.
                let mut order: Vec<usize> = (0..prices.len()).collect();
                order.sort_by(|&a, &b| prices[a].total_cmp(&prices[b]));
                let sorted: Vec<f64> = order.iter().map(|&i| prices[i]).collect();
                let mut amounts = vec![0.0; prices.len()];
                for (i, amount) in order.into_iter().zip(custom(payoff.as_ref(), &sorted)?) {
                    amounts[i] = amount;
                }
                Ok(amounts)
            }
        }
    }

    /// Amount at one price, and how fast it changes there.
    fn at(&self, price: f64) -> Result<(f64, f64)> {
        match self {
            Self::Lines(lines) => {
                let found = lines.iter().rev().find(|l| l.0 < price);
                Ok(found.map_or((0.0, 0.0), |l| (l.1 + l.2 * price, l.2)))
            }
            Self::Custom(payoff, _) => {
                let step = 1e-6 * price;
                let x = custom(payoff.as_ref(), &[price - step, price, price + step])?;
                Ok((x[1], (x[2] - x[0]) / (2.0 * step)))
            }
        }
    }
}

/// Whether amounts lie on a straight line, but for rounding.
fn is_straight(prices: &[f64], values: &[f64]) -> bool {
    let last = prices.len() - 1;
    let slope = (values[last] - values[0]) / (prices[last] - prices[0]);
    let size = values[0].abs().max(values[last].abs()) + slope.abs() * prices[last];
    let mut all = prices.iter().zip(values);
    all.all(|(p, v)| (values[0] + slope * (p - prices[0]) - v).abs() <= 1e-13 * size)
}

fn custom(payoff: &dyn CustomPayoff, prices: &[f64]) -> Result<Vec<f64>> {
    let values = payoff.values(prices)?;
    if values.len() != prices.len() {
        return Err(Error::invalid(format!(
            "the payoff gave {} amounts for {} prices",
            values.len(),
            prices.len()
        )));
    }
    match values.iter().zip(prices).find(|x| !x.0.is_finite()) {
        Some((x, price)) => Err(Error::invalid(format!(
            "the payoff must be finite, but is {x} at a price of {price}"
        ))),
        None => Ok(values),
    }
}

/// A payoff by the price before a dividend. Prices do not fall below zero.
#[derive(Debug)]
struct Before {
    payoff: Arc<dyn CustomPayoff>,
    drop: f64,
}

impl CustomPayoff for Before {
    fn values(&self, prices: &[f64]) -> Result<Vec<f64>> {
        let after: Vec<f64> = prices.iter().map(|p| (p - self.drop).max(0.0)).collect();
        self.payoff.values(&after)
    }
}

/// Levels that end a claim when the price touches them.
#[derive(Debug, Clone)]
pub(crate) struct Levels {
    pub(crate) lower: Option<f64>,
    pub(crate) upper: Option<f64>,
    pub(crate) daily: bool,
    /// If dates were given, whether today is one of them.
    pub(crate) today: Option<bool>,
    /// What is paid on a touch: a constant and a slope in the price.
    pub(crate) paid: (f64, f64),
}

impl Levels {
    /// Whether today's price can touch them.
    fn counts_now(&self) -> bool {
        self.today.unwrap_or(!self.daily)
    }

    fn is_outside(&self, price: f64) -> bool {
        self.lower.is_some_and(|l| price <= l) || self.upper.is_some_and(|u| price >= u)
    }

    /// Whether levels count at each node, by price before it falls by a dividend.
    fn on(&self, mesh: &Mesh, drop: f64) -> Knocked {
        let share = |i: usize| {
            let price = mesh.prices[i];
            if !self.daily && drop == 0.0 {
                return f64::from(u8::from(self.is_outside(price)));
            }
            let (low, high) = mesh.cell(i);
            let (lower, upper) = (self.lower.map(|l| l + drop), self.upper.map(|u| u + drop));
            let below = lower.map_or(0.0, |l| l.min(high) - low).max(0.0);
            let above = upper.map_or(0.0, |u| high - u.max(low)).max(0.0);
            ((below + above) / (high - low)).min(1.0)
        };
        Knocked {
            share: (0..mesh.len()).map(share).collect(),
            value: mesh
                .prices
                .iter()
                .map(|p| self.paid.0 + self.paid.1 * (p - drop))
                .collect(),
            always: !self.daily,
        }
    }
}

/// One part of what an option is worth.
#[derive(Debug, Clone)]
pub(crate) struct Part {
    pub(crate) sign: f64,
    pub(crate) payoff: Profile,
    pub(crate) levels: Option<Levels>,
}

impl Part {
    pub(crate) fn new(payoff: Profile) -> Self {
        Self {
            sign: 1.0,
            payoff,
            levels: None,
        }
    }

    pub(crate) fn until(payoff: Profile, levels: Levels) -> Self {
        Self {
            sign: 1.0,
            payoff,
            levels: Some(levels),
        }
    }

    /// Whether the spot price touches one of its levels now.
    fn is_touched(&self, spot: f64) -> bool {
        let levels = self.levels.as_ref();
        levels.is_some_and(|l| l.counts_now() && l.is_outside(spot))
    }

    pub(crate) fn sold(mut self) -> Self {
        self.sign = -self.sign;
        self
    }
}

/// When an option can be exercised.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum Rights {
    /// On its expiry date only.
    #[default]
    AtExpiry,
    /// On these dates.
    On(Vec<Date>),
    Always,
}

impl Rights {
    /// On some dates, as well as on the expiry date.
    pub(crate) fn on(dates: &[Date], expiry: Date) -> Result<Self> {
        let (dates, last) = crate::bermudan::check_dates(dates)?;
        if last > expiry {
            return Err(Error::invalid(format!(
                "exercise date {last} is after the expiry date {expiry}"
            )));
        }
        Ok(Self::On(dates))
    }

    /// The dates before expiry, or `None` for every day.
    pub(crate) fn dates(&self) -> Option<&[Date]> {
        match self {
            Self::AtExpiry => Some(&[]),
            Self::On(dates) => Some(dates),
            Self::Always => None,
        }
    }
}

/// An option that can be valued on a grid.
pub(crate) trait Gridded {
    /// The option as a sum of parts.
    fn parts(&self) -> Vec<Part>;

    /// What it remembers of past prices, whose value is added to the parts.
    fn course(&self, _: &Market) -> Result<Option<Course>> {
        Ok(None)
    }

    fn rights(&self) -> Rights {
        Rights::AtExpiry
    }

    /// Prices at which the payoff bends or jumps, if the parts do not say.
    fn bends(&self) -> &[f64] {
        &[]
    }

    /// The one strike whose volatility the option is valued at, if it has one.
    fn single_strike(&self) -> Option<f64>;
}

/// Values options by finite differences.
///
/// It is used by itself where there is no other method here: for a
/// [`BermudanOption`](crate::BermudanOption) or a
/// [`PayoffOption`](crate::PayoffOption), for all options on an underlying with
/// [cash dividends](crate::Underlying::with_cash_dividends), and for American options
/// on which rates give two exercise boundaries. For other options, attach it with
/// their `with_finite_differences` method.
///
/// # Model
///
/// Between dividends, the price $S$ follows
///
/// $$ \frac{dS}{S} = (r_t - q_t)\\,dt + \sigma\\,dW $$
///
/// with rates that follow their curves through time. On its ex-date, a cash dividend
/// lowers the price by its amount. For the volatility there are two choices:
///
/// - **One volatility for each option**, that of its strike and expiry. If volatility
///   differs by expiry but not by strike, it follows its own term structure.
/// - **Local volatility**, $\sigma(S, t)$, after
///   [`with_local_volatility`](Self::with_local_volatility): the one that agrees with
///   all European options of the surface at once. Options without a single strike
///   always use it on surfaces that depend on the strike.
///
/// Under a [Heston model](crate::Heston) without jumps, the grid has a second dimension for
/// the variance. That is for all options here but Asian and lookback options and those paid
/// in another currency. [`MonteCarloEngine`](crate::MonteCarloEngine) values averages and
/// extremes.
///
/// # Assumptions
///
/// - With cash dividends, volatility means one of two things. Volatilities
///   [by strike](Volatility::by_strike) or from user code are read as options are quoted:
///   by Black's formula on the forward. The known value of future dividends then does not
///   vary, and only the rest of the price does. One volatility for all strikes is instead
///   that of the full price between ex-dates. It gives higher option values, because
///   the dividends still to come vary too.
/// - Local volatility knows of all dividends up to the last expiry of the surface, so
///   options of different expiries agree with each other. It cannot be combined with
///   cash dividends if volatility comes from user code.
/// - Local volatility needs quotes without arbitrage. If those up to the option's expiry
///   allow any, the result is an [`Error::InvalidInput`]. See
///   [`Market::with_arbitrage_removed`].
/// - Under a Heston model, the price of the model is that without the known value of dividends
///   up to expiry, and Greeks hold the variance.
/// - A random variance scaled to a surface is used without asking for local volatility, and
///   its leverage keeps to prices and dates as local volatility does. Deltas are thus not those
///   of a surface that moves with the spot price.
/// - Greeks hold the volatility at the strike or, for local volatility, the function
///   $\sigma(S, t)$ as the spot price moves. Vega is for a shift of all volatilities.
/// - [Asian](crate::AsianOption) and [lookback](crate::LookbackOption) options have no
///   single strike, so they always use local volatility on surfaces that depend on the
///   strike.
/// - Barriers and extremes watched daily are looked at at the end of every weekday after today.
///   Holidays are not left out. Give dates to look on these only.
///
/// # Method
///
/// Fully implicit steps on nodes that are closest together near strikes and
/// barriers, with one node on each of these and on the spot price. Each value comes
/// from two solutions, one of them with half the prices and a quarter of the steps,
/// which cancels the leading error. American exercise is solved together with the equation
/// at each step.
///
/// Local volatility is found by Dupire's formula on the grid itself. The grid then
/// returns the values of European options with strikes on its nodes to rounding
/// error, unless the surface allows arbitrage. Local volatilities are kept between a
/// tenth of the implied volatility and five times that.
///
/// A lookback option is an integral over the chance to touch each price. An Asian option
/// is solved for many averages that the prices still to come may need, which are joined at
/// each date by cubic interpolation. All solutions share the equations of a step.
///
/// With a random variance, steps follow the modified scheme of Craig and Sneyd, which solves for
/// prices and variances in turn and is accurate to second order. The first two after each kink
/// are fully implicit. Early exercise is split from the equation (Ikonen and Toivanen). There
/// are 40 variances for 200 prices on the coarser of the two grids and 80 on the finer. Their square
/// roots are evenly spaced close to zero and further apart above. There are up to four times as
/// many steps as asked for if the variance stays close to zero for long, that is if
/// $\sigma^2 T / \kappa\theta$ is above 50.
///
/// If a [random variance is scaled](Volatility::with_random_variance) to a surface, chances of all
/// prices and variances first move forward from today by the transpose of the same steps, which
/// gives the leverage at each price and date (after Wyns and in 't Hout). Steps are then short
/// near today too.
///
/// Curve and volatility sensitivities are exact derivatives of these sums.
///
/// # References
///
/// Dupire (1994), "Pricing with a smile". Buehler, "Volatility and dividends II". Wilmott, Dewynne and Howison (1993),
/// "Option pricing: mathematical models and computation". In 't Hout and Foulon (2010), "ADI finite
/// difference schemes for option pricing in the Heston model with correlation". Ikonen and
/// Toivanen (2004), "Operator splitting methods for American option pricing". Wyns and in 't Hout
/// (2018), "An adjoint method for the exact calibration of stochastic local volatility models".
///
/// # QuantLib counterpart
///
/// `FdBlackScholesVanillaEngine`, with its `Escrowed` model for cash dividends if
/// volatilities depend on the strike and its `Spot` model otherwise, and
/// `FdBlackScholesBarrierEngine`. Under a Heston model, `FdHestonVanillaEngine` and
/// `FdHestonBarrierEngine`, to which `HestonSLVFDMModel` gives a leverage function.
///
/// # Tolerance
///
/// For a price of 100 and expiries up to about a year, values are within 0.001 of
/// closed forms, 0.003 for American options and 0.005 for a payout of 100 on a touch.
/// If the touch is watched daily, that is 0.02.
/// Asian and lookback options are within 0.002, or 0.01 if watched daily.
/// Errors are up to five times larger after four years.
/// [`precise`](Self::precise) is about ten times more accurate.
/// European and American values with cash dividends match QuantLib 1.44.1 within 0.0005
/// then. QuantLib's grid for barriers is 0.005 from its own closed form, and as far from
/// the values here.
///
/// Under a Heston model, values are within 0.005 of exact ones, and usually 0.001. American and
/// barrier values are within 0.01 of QuantLib 1.44.1 on fine grids. Errors are larger if the
/// variance is mostly close to zero, that is if $2\kappa\theta/\sigma^2$ is below about 0.2, and
/// strongly correlated with the price. With 0.04 and a correlation of -0.9, values are up to
/// 0.01 off after a year and 0.05 after four. Compare a finer grid for such models.
///
/// With a random variance scaled to a surface, European options are within 0.002 of what the
/// surface says and usually 0.0005, and American and barrier options within 0.01 of finer grids.
/// Values of QuantLib 1.44.1 differ by up to 0.025.
///
/// With local volatility, European options at the quotes of a surface come back within
/// 0.01 percentage points of volatility, also with cash dividends. The exception is a
/// quote at which straight lines between strikes bend sharply downwards, which can be a
/// point off. [`Volatility::with_cubic_strikes`] avoids that.
///
/// # Example
///
/// ```
/// use oxi_ito::{AmericanOption, Date, DayCount, DiscountCurve, FiniteDifferenceEngine};
/// use oxi_ito::{Market, OptionKind::Call, PricingEngine, Underlying, Volatility};
///
/// let today = Date::new(2026, 3, 16)?;
/// let share = Underlying::new(100.0, "USD")?
///     .with_cash_dividends(&[(Date::new(2026, 5, 14)?, 2.5), (Date::new(2026, 11, 12)?, 2.5)])?;
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", share)
///     .with_volatility("ACME", Volatility::flat(0.25)?)?;
///
/// let call = AmericanOption::new("ACME", Call, 90.0, Date::new(2026, 12, 18)?)?;
/// let value = call.price(&market)?; // already by finite differences
/// let finer = FiniteDifferenceEngine::precise().price(&call, &market)?;
/// assert!((value.npv - finer.npv).abs() < 1e-3);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FiniteDifferenceEngine {
    prices: usize,
    steps: usize,
    local: bool,
}

impl Default for FiniteDifferenceEngine {
    fn default() -> Self {
        Self {
            prices: 200,
            steps: 200,
            local: false,
        }
    }
}

impl FiniteDifferenceEngine {
    /// Uses a finer grid, for reference values.
    pub fn precise() -> Self {
        Self {
            prices: 800,
            steps: 800,
            local: false,
        }
    }

    /// Sets the approximate number of prices, and of steps through time.
    pub fn with_size(mut self, prices: usize, steps: usize) -> Result<Self> {
        if !(20..=20_000).contains(&prices) || !(8..=20_000).contains(&steps) {
            return Err(Error::invalid(format!(
                "a grid needs 20 to 20,000 prices and 8 to 20,000 steps, got {prices} and {steps}"
            )));
        }
        (self.prices, self.steps) = (prices, steps);
        Ok(self)
    }

    /// Uses the local volatility of the whole surface instead of one volatility for
    /// each option. It changes nothing for a Heston model, which already describes all of them.
    pub fn with_local_volatility(mut self) -> Self {
        self.local = true;
        self
    }

    /// Approximate number of prices.
    pub fn prices(&self) -> usize {
        self.prices
    }

    /// Approximate number of steps through time.
    pub fn steps(&self) -> usize {
        self.steps
    }

    /// Whether it uses local volatility.
    pub fn uses_local_volatility(&self) -> bool {
        self.local
    }
}

/// Days since the start at which values are computed, with the event at each.
type Moments = Vec<(f64, Event)>;

/// Market data in the number type of a calculation.
pub(crate) struct Source<'a, T> {
    /// Discount factor of the growth, dividend or discount curve, by its own time.
    discount: Box<dyn Fn(usize, f64) -> Result<T> + 'a>,
    /// Share of the price that a yield leaves after a number of years.
    kept: Box<dyn Fn(f64) -> T + 'a>,
    quotes: Vec<T>,
    /// Added to every volatility.
    shift: T,
    /// Whether quotes or curves carry derivatives that volatility has to follow.
    lift: bool,
    /// [`Pull::size`], for payouts in another currency.
    pull: T,
}

/// A move of all rates, dividend yields and volatilities.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Shift {
    pub(crate) rates: f64,
    pub(crate) dividends: f64,
    pub(crate) volatility: f64,
}

/// A grid solution.
struct Outcome<T> {
    value: T,
    delta: f64,
    gamma: f64,
    /// Whether the value is what exercise or a barrier pays now.
    settled: bool,
    /// Delta and gamma if what the option remembers does not move with the spot price.
    held: Option<(f64, f64)>,
    /// With a random variance, how fast the value would fall over time without interest.
    aging: f64,
}

impl<T: Real> Outcome<T> {
    /// Adds what a part pays if the spot price touches one of its levels, and says whether
    /// it does.
    fn touch(&mut self, part: &Part, spot: f64) -> bool {
        let Some(levels) = part.levels.as_ref().filter(|_| part.is_touched(spot)) else {
            return false;
        };
        self.value += T::from((levels.paid.0 + levels.paid.1 * spot) * part.sign);
        self.delta += levels.paid.1 * part.sign;
        true
    }
}

/// What does not depend on the number type.
pub(crate) struct Job<'a> {
    pub(crate) contract: &'a Contract,
    pub(crate) market: &'a Market,
    pub(crate) underlying: &'a Underlying,
    pub(crate) surface: &'a Volatility,
    pub(crate) engine: FiniteDifferenceEngine,
    pub(crate) parts: Vec<Part>,
    pub(crate) course: Option<Course>,
    bends: Vec<f64>,
    pub(crate) rights: Rights,
    pub(crate) strike: Option<f64>,
    /// Curves of the growth, the dividends and discounting.
    curves: [&'a str; 3],
    /// Whole days up to expiry.
    pub(crate) days: i32,
    pub(crate) dividends: Vec<(i32, f64)>,
    /// Dividends whose value is taken out of the price before volatility applies. There
    /// are none unless volatility was quoted by strike.
    pub(crate) known: Vec<(i32, f64)>,
    pub(crate) pull: Option<Pull>,
}

/// Market data on dividends that are known, in the number type of a calculation.
pub(crate) struct Known<T> {
    /// Day and value today of each.
    values: Vec<(i32, T)>,
    /// What is left of the spot price without them.
    pub(crate) rest: T,
}

/// Total variance of the rest of the price at each quoted expiry, by the logarithm of its
/// ratio to the forward.
struct Smiles<T>(Vec<(f64, Spline<T>)>);

impl<T: Real> Smiles<T> {
    fn at(&self, years: f64, place: T) -> T {
        let after = self.0.partition_point(|r| r.0 < years);
        let last = self.0.len() - 1;
        let (next_years, next) = &self.0[after.min(last)];
        let next = next.value(place);
        if after == 0 || after > last {
            return next * (years / next_years);
        }
        let (before_years, before) = &self.0[after - 1];
        let before = before.value(place);
        before + (next - before) * ((years - before_years) / (next_years - before_years))
    }
}

impl<'a> Job<'a> {
    pub(crate) fn new(
        option: &impl Gridded,
        contract: &'a Contract,
        engine: FiniteDifferenceEngine,
        market: &'a Market,
    ) -> Result<Self> {
        let underlying = market.underlying(&contract.underlying)?;
        let surface = market.volatility_surface(&contract.underlying)?;
        let growth = underlying.discount_curve();
        let days = |date: Date| date.unix_days() - market.as_of().unix_days();
        let dividends = underlying.cash_dividends_between(market.as_of(), contract.expiry);
        let dividends: Vec<_> = dividends
            .map(|(date, amount)| (days(date), amount))
            .collect();
        let is_model = surface.is_model();
        let strike = option
            .single_strike()
            .filter(|_| !engine.local && !surface.says_how());
        let mut known = Vec::new();
        let is_random = is_model || surface.random_variance().is_some_and(|(_, mix)| mix > 0.0);
        if is_random {
            check_model(surface, contract)?;
        }
        if is_model {
            // The model describes the price without the known value of these.
            known.clone_from(&dividends);
        } else if surface.has_smile() {
            // One strike follows its own expiry. Local volatility is the same for all
            // options, so it knows of all dividends that the surface covers.
            let last = surface.expiries().last().filter(|_| strike.is_none());
            let last = last.map_or(contract.expiry, |last| last.max(contract.expiry));
            let paid = underlying.cash_dividends_between(market.as_of(), last);
            known = paid.map(|(date, amount)| (days(date), amount)).collect();
            if strike.is_none() {
                refuse_arbitrage(market, contract)?;
                if surface.is_custom() && !known.is_empty() {
                    return Err(Error::Unsupported(format!(
                        "local volatility from user code cannot be combined with the cash \
                         dividends of {:?}; give volatilities by strike instead",
                        contract.underlying
                    )));
                }
            }
        }
        let (mut parts, course) = (option.parts(), option.course(market)?);
        if is_random && course.is_some() {
            return Err(Error::Unsupported(format!(
                "{:?} has the volatility of a Heston model, under which options on averages, \
                 highest or lowest prices need the MonteCarloEngine",
                contract.underlying
            )));
        }
        for levels in parts.iter_mut().filter_map(|p| p.levels.as_mut()) {
            levels.today = contract.watches_today(market);
        }
        if let Some(Course::Extreme(e)) = &course {
            parts.push(Part::new(Profile::everywhere(e.line.0, e.line.1)));
        }
        Ok(Self {
            contract,
            market,
            underlying,
            surface,
            engine,
            parts,
            course,
            bends: option.bends().to_vec(),
            rights: option.rights(),
            strike,
            curves: [
                growth,
                match underlying.dividends() {
                    Dividends::Yield(_) => growth,
                    Dividends::Curve(name) => name,
                },
                contract.curve_name(market, underlying)?,
            ],
            days: days(contract.expiry),
            dividends,
            known,
            pull: contract.pull(market)?,
        })
    }

    pub(crate) fn known<T: Real>(&self, source: &Source<T>) -> Result<Known<T>> {
        let mut rest = T::from(self.underlying.spot());
        let mut values = Vec::with_capacity(self.known.len());
        for &(day, amount) in &self.known {
            let value = T::from(amount) / self.growth(source, f64::from(day))?;
            rest = rest - value;
            values.push((day, value));
        }
        if rest.value() <= 0.0 {
            return Err(too_much(&self.contract.underlying));
        }
        Ok(Known { values, rest })
    }

    /// Forward value of the rest of the price, and the value of the dividends to come. One
    /// on the day itself is still to come unless `paid`.
    pub(crate) fn split<T: Real>(
        &self,
        known: &Known<T>,
        growth: T,
        day: f64,
        paid: bool,
    ) -> (T, T) {
        let mut floor = T::from(0.0);
        for &(ex, value) in &known.values {
            let ex = f64::from(ex);
            if ex > day || (ex == day && !paid) {
                floor += value * growth;
            }
        }
        (known.rest * growth, floor)
    }

    /// Volatility years up to a moment, even within a day.
    pub(crate) fn years(&self, day: f64) -> Result<f64> {
        let name = &self.contract.underlying;
        let on = |day: f64| Ok(self.market.volatility_years(name, self.date(day as i32)?));
        let whole = day.floor();
        let start: f64 = on(whole)?;
        if day == whole {
            return Ok(start);
        }
        let end: Result<f64> = on(whole + 1.0);
        Ok(start + (end? - start) * (day - whole))
    }

    /// The smiles of the rest of the price, at quoted expiries up to the first one that
    /// is not before the option's.
    fn smiles<T: Real>(&self, source: &Source<T>, known: &Known<T>) -> Result<Smiles<T>> {
        let as_of = self.market.as_of().unix_days();
        let expiries = self.surface.expiries().map(|d| d.unix_days() - as_of);
        let mut days: Vec<i32> = expiries.collect();
        let end = days.partition_point(|&d| d < self.days);
        days.truncate(end + 1);
        if end == days.len() {
            days.push(self.days);
        }
        let mut rows = Vec::with_capacity(days.len());
        for day in days {
            let growth = self.growth(source, f64::from(day))?;
            let (risky, floor) = self.split(known, growth, f64::from(day), true);
            let forward = (risky + floor).value();
            let middle = self.variances_on(source, day, &[forward])?[0].value();
            let deviation = middle.sqrt().max(1e-3);
            // Evenly spaced points far into the tails, and one at each quoted strike.
            const HALF: i32 = 200;
            let step = 10.0 * deviation / f64::from(HALF);
            let quoted = self
                .market
                .volatility_strikes(&self.contract.underlying, self.date(day)?)?;
            let quoted = quoted.iter().filter(|&&k| k > floor.value());
            let mut places: Vec<f64> = quoted
                .map(|k| ln((k - floor.value()) / risky.value()))
                .collect();
            let evenly = (-HALF..=HALF).map(|i| f64::from(i) * step);
            let evenly: Vec<f64> = evenly
                .filter(|x| places.iter().all(|p| (p - x).abs() > 0.4 * step))
                .collect();
            places.extend(evenly);
            places.sort_by(f64::total_cmp);

            let strikes: Vec<T> = places.iter().map(|x| risky * exp(*x) + floor).collect();
            let variances = self.variances_at(source, day, &strikes)?;
            let found: Vec<Option<T>> = strikes
                .iter()
                .zip(variances)
                .map(|(&k, w)| rest_variance(risky, floor, k, w))
                .collect();
            // Far from the forward, where options are worth nothing, it stays the same.
            let first = found.iter().position(Option::is_some);
            let Some(first) = first else {
                return Err(Error::invalid(format!(
                    "the volatilities up to {} are too low to separate dividends from",
                    self.date(day)?
                )));
            };
            let good = places[first..].iter().zip(&found[first..]);
            let (x, y) = good.map_while(|(&x, w)| w.map(|w| (T::from(x), w))).unzip();
            rows.push((self.years(f64::from(day))?, Spline::cubic(x, y)));
        }
        Ok(Smiles(rows))
    }

    /// The distribution of the price at a moment, on the nodes of a mesh.
    fn moment<T: Real>(
        &self,
        smiles: &Smiles<T>,
        (risky, floor): (T, T),
        years: f64,
        mesh: &Mesh,
    ) -> Moment<T> {
        let one = |&price: &f64| {
            let rest = -floor + price;
            if rest.value() <= 0.0 {
                return 0.0.into();
            }
            smiles.at(years, (rest / risky).ln())
        };
        Moment {
            risky,
            floor,
            variances: mesh.prices.iter().map(one).collect(),
        }
    }

    fn date(&self, day: i32) -> Result<Date> {
        Ok(self.market.as_of().add_days(day)?)
    }

    /// Time on a curve up to a moment, counted in days. Settlement dates follow the
    /// calendar, and move evenly within a day.
    fn curve_time(&self, curve: usize, day: f64) -> Result<f64> {
        let own = self.market.curve(self.curves[curve])?;
        let on = |day: i32| Ok::<_, Error>(own.time(self.underlying.settlement(self.date(day)?)?));
        let whole = day.floor();
        let start = on(whole as i32)?;
        if day == whole {
            return Ok(start);
        }
        Ok(start + (on(whole as i32 + 1)? - start) * (day - whole))
    }

    /// Discount factor on a curve from the spot date to a moment.
    pub(crate) fn discount<T: Real>(
        &self,
        source: &Source<T>,
        curve: usize,
        day: f64,
    ) -> Result<T> {
        let whole = (source.discount)(curve, self.curve_time(curve, day)?)?;
        if self.underlying.pair().is_none() {
            return Ok(whole);
        }
        Ok(whole / (source.discount)(curve, self.curve_time(curve, 0.0)?)?)
    }

    /// Forward price over the spot price, without cash dividends.
    pub(crate) fn growth<T: Real>(&self, source: &Source<T>, day: f64) -> Result<T> {
        let kept = match self.underlying.dividends() {
            Dividends::Yield(_) => (source.kept)(day / 365.0),
            Dividends::Curve(_) => self.discount(source, 1, day)?,
        };
        Ok(kept / self.discount(source, 0, day)?)
    }

    /// Total variance up to a whole day, at each of some strikes.
    fn variances_on<T: Real>(
        &self,
        source: &Source<T>,
        day: i32,
        strikes: &[f64],
    ) -> Result<Vec<T>> {
        let strikes: Vec<T> = strikes.iter().map(|&k| k.into()).collect();
        self.variances_at(source, day, &strikes)
    }

    /// The same at strikes that carry derivatives.
    fn variances_at<T: Real>(&self, source: &Source<T>, day: i32, strikes: &[T]) -> Result<Vec<T>> {
        let (name, date) = (&self.contract.underlying, self.date(day)?);
        if day == 0 {
            return Ok(vec![0.0.into(); strikes.len()]);
        }
        let spot = self.underlying.spot();
        // Greeks take the volatility at each strike as given, even if it belongs to a
        // delta. Only sensitivities to quotes follow the forward there.
        let held = |x: T| if source.lift { x } else { x.value().into() };
        let forward = || Ok(held(self.growth(source, f64::from(day))? * spot));
        let as_of = self.market.as_of().unix_days();
        let kept = |date: Date| -> Result<T> {
            let day = f64::from(date.unix_days() - as_of);
            Ok(held(match self.underlying.dividends() {
                Dividends::Yield(_) => (source.kept)(day / 365.0),
                Dividends::Curve(_) => self.discount(source, 1, day)?,
            }))
        };
        let slice = self.market.volatility_slice(
            name,
            date,
            &source.quotes,
            source.lift,
            &forward,
            &kept,
        )?;
        let years = self.market.volatility_years(name, date);
        let one = |&strike: &T| {
            let volatility = slice.follow(strike)? + source.shift;
            Ok(volatility * volatility * years)
        };
        strikes.iter().map(one).collect()
    }

    /// Total variance up to any moment, linear between whole days.
    pub(crate) fn variances<T: Real>(
        &self,
        source: &Source<T>,
        day: f64,
        strikes: &[f64],
        known: &RefCell<BTreeMap<i32, Vec<T>>>,
    ) -> Result<Vec<T>> {
        let on = |day: i32| -> Result<Vec<T>> {
            if let Some(found) = known.borrow().get(&day) {
                return Ok(found.clone());
            }
            let found = self.variances_on(source, day, strikes)?;
            known.borrow_mut().insert(day, found.clone());
            Ok(found)
        };
        let whole = day.floor();
        let mut result = on(whole as i32)?;
        if day > whole {
            let next = on(whole as i32 + 1)?;
            for (x, y) in result.iter_mut().zip(next) {
                *x = *x + (y - *x) * (day - whole);
            }
        }
        Ok(result)
    }

    pub(crate) fn uses_local(&self) -> bool {
        self.strike.is_none() && self.surface.has_smile() && !self.surface.is_model()
    }

    /// Whether the variance is random.
    pub(crate) fn is_random(&self) -> bool {
        self.surface.is_model() || self.is_blended()
    }

    /// Whether a random variance is scaled to agree with a surface.
    pub(crate) fn is_blended(&self) -> bool {
        let blend = self.surface.random_variance();
        self.uses_local() && blend.is_some_and(|(_, mixing)| mixing > 0.0)
    }

    /// Parameters of the random variance.
    pub(crate) fn swing<T: Real>(&self, source: &Source<T>) -> Result<Swing<T>> {
        if let Some((model, mixing)) = self.surface.random_variance() {
            let mut quotes: Vec<T> = model.quotes().into_iter().map(T::from).collect();
            quotes[3] *= T::from(mixing);
            return Swing::new(&quotes).ok_or_else(|| Error::invalid("the model lacks parameters"));
        }
        let mut quotes = source.quotes.clone();
        for i in [0, 2] {
            // A shift moves volatilities. Without one, a variance of zero has no root to move.
            if source.shift.value() != 0.0 || self.surface.values()[i] > 0.0 {
                let root = quotes[i].sqrt() + source.shift;
                quotes[i] = root * root;
            }
        }
        Swing::new(&quotes).ok_or_else(|| Error::invalid("the model lacks parameters"))
    }

    fn extreme(&self) -> Option<&Extreme> {
        match &self.course {
            Some(Course::Extreme(extreme)) => Some(extreme),
            _ => None,
        }
    }

    pub(crate) fn events(&self) -> Result<BTreeMap<i32, Event>> {
        let mut events: BTreeMap<i32, Event> = BTreeMap::new();
        for &(day, amount) in &self.dividends {
            events.entry(day).or_default().drop += amount;
        }
        if let Rights::On(dates) = &self.rights {
            let as_of = self.market.as_of().unix_days();
            for date in dates {
                let day = date.unix_days() - as_of;
                if day > 0 && day < self.days {
                    events.entry(day).or_default().exercise = true;
                }
            }
        }
        if let Some(Course::Average(average)) = &self.course {
            for &day in average.days.iter().filter(|&&d| d > 0) {
                events.entry(day).or_default().average = true;
            }
        }
        let is_daily = |p: &Part| p.levels.as_ref().is_some_and(|l| l.daily);
        let extreme = self.extreme().is_some_and(|e| e.daily);
        if extreme || self.parts.iter().any(is_daily) {
            let looks = self.contract.looks(self.market, true)?;
            for day in looks.into_iter().filter(|&d| d > 0) {
                events.entry(day).or_default().look = true;
            }
        }
        events.entry(self.days).or_default();
        Ok(events)
    }

    /// Moments at which values are computed, with the event at each. `split` cuts
    /// every step in equal parts.
    pub(crate) fn moments(
        &self,
        events: &BTreeMap<i32, Event>,
        split: usize,
        more: f64,
    ) -> Vec<(f64, Event)> {
        let steps = 0.25 * more * self.engine.steps as f64;
        let whole = f64::from(self.days);
        let few = events.len() <= 20;
        // The chances of prices change fastest at the start, which decides how a random
        // variance is scaled.
        let both = self.is_blended();
        let mut moments = Vec::new();
        let mut start = 0.0;
        for (&day, &event) in events {
            let end = f64::from(day);
            let share = (steps * (end - start) / whole).ceil() as usize;
            // Values bend at the end of each part, so steps are shorter there.
            let count = split * share.max(if few { 8 } else { 1 });
            for i in 1..count {
                let left = 1.0 - i as f64 / count as f64;
                let left = if both && start == 0.0 {
                    let gone = 1.0 - left;
                    if gone < 0.5 {
                        1.0 - 2.0 * gone * gone
                    } else {
                        2.0 * left * left
                    }
                } else if few {
                    left * left
                } else {
                    left
                };
                moments.push((end - (end - start) * left, Event::default()));
            }
            moments.push((end, event));
            start = end;
        }
        moments
    }

    /// The mesh, which depends on market data only as plain numbers, and levels that the
    /// highest or lowest price may pass, with their weights.
    pub(crate) fn mesh(&self, events: &BTreeMap<i32, Event>) -> Result<(Mesh, Vec<(f64, f64)>)> {
        let source = self.plain();
        let spot = self.underlying.spot();
        let (mut low, mut high) = (spot, spot);
        let (mut price, mut last) = (spot, 1.0);
        let mut soon = None;
        for (&day, event) in events {
            let growth = self.growth(&source, f64::from(day))?;
            price *= growth / last;
            last = growth;
            high = high.max(price);
            price = (price - event.drop).max(1e-3 * spot);
            if event.drop > 0.0 && soon.is_none() {
                soon = Some(price);
            }
            low = low.min(price);
        }
        let mut centres = Vec::new();
        let mut add = |price: f64| {
            if price > 0.0 && price.is_finite() {
                centres.push(price);
            }
        };
        for part in &self.parts {
            if let Profile::Lines(lines) = &part.payoff {
                lines.iter().for_each(|l| add(l.0));
            }
            if let Some(levels) = &part.levels {
                [levels.lower, levels.upper]
                    .into_iter()
                    .flatten()
                    .for_each(&mut add);
            }
        }
        self.bends.iter().for_each(|&b| add(b));
        if let Some(extreme) = self.extreme() {
            add(extreme.level);
        }

        let strikes = match self.strike {
            Some(strike) => vec![strike],
            None => vec![price],
        };
        let mut deviation = if self.surface.is_model() {
            self.reach_of_model()?
        } else {
            self.variances_on(&source, self.days, &strikes)?[0].sqrt()
        };
        deviation = deviation.max(1e-3);
        if self.uses_local() || self.is_random() {
            let wings = [-2.0, 2.0].map(|x: f64| price * exp(x * deviation));
            for variance in self.variances_on(&source, self.days, &wings)? {
                deviation = deviation.max(variance.sqrt());
            }
        }
        let reach = 5.5 * deviation + 0.5 * deviation * deviation;
        low = exp(ln(low) - reach);
        high = exp(ln(high) + reach);
        // Payouts in another currency make the price drift to one side.
        let moved = exp(-source.pull * deviation);
        low *= moved.min(1.0);
        high *= moved.max(1.0);
        for &centre in &centres {
            // A strike far away still counts, but only if the price can get there.
            let far = 2.0 * reach;
            if ln(centre / spot).abs() < far {
                low = low.min(centre * exp(-0.5 * deviation));
                high = high.max(centre * exp(0.5 * deviation));
            }
        }
        // Nothing beyond a barrier matters if it ends every part.
        let ends = |side: fn(&Levels) -> Option<f64>| {
            let one = |p: &Part| p.levels.as_ref().filter(|l| !l.daily).and_then(side);
            let first = self.parts.first().and_then(one);
            let free = !self.uses_local() && self.course.is_none();
            first.filter(|_| free && self.parts.iter().all(|p| one(p) == first))
        };
        if let Some(level) = ends(|l| l.lower) {
            low = level;
        }
        if let Some(level) = ends(|l| l.upper) {
            high = level;
        }
        // Centres that the price does not reach would only waste nodes.
        centres.retain(|&c| c >= low && c <= high);
        let levels = self.extreme().map_or_else(Vec::new, |e| {
            let end = if e.side > 0.0 { high } else { low };
            let daily = deviation / (f64::from(self.days) * 5.0 / 7.0).max(1.0).sqrt();
            let mut levels = e.levels(end, deviation, daily, soon.filter(|_| e.side < 0.0));
            if e.trails && e.daily && !levels.is_empty() {
                // These only show how values change with the level.
                levels.extend([-NUDGE, NUDGE].map(|x| (e.level * exp(x * daily), 0.0)));
            }
            levels
        });
        let nodes: Vec<f64> = levels.iter().map(|l| l.0).collect();
        let range = (low, high);
        // Looking at many levels once a day is harder than all the time.
        let is_daily = self.extreme().is_some_and(|e| e.daily);
        let count = self.engine.prices / if is_daily { 1 } else { 2 };
        let crowd = if self.is_random() {
            plane::CROWD
        } else {
            grid::CROWD
        };
        let mesh = Mesh::new(range, spot, &centres, &nodes, (deviation, crowd), count);
        Ok((mesh, levels))
    }

    pub(crate) fn steps<T: Real>(
        &self,
        source: &Source<T>,
        mesh: &Mesh,
        moments: &[(f64, Event)],
        seen: &RefCell<BTreeMap<i32, Vec<T>>>,
        crowd: Option<&mut Crowd<'_, T>>,
    ) -> Result<Vec<Step<T>>> {
        let one = T::from(1.0);
        let whole = f64::from(self.days);
        let local = self.uses_local();
        let strikes: Vec<f64> = match self.strike {
            _ if local => mesh.prices.clone(),
            Some(strike) => vec![strike],
            None => vec![self.underlying.spot()],
        };
        // At a single strike of a smile, variance grows evenly up to expiry.
        let evenly = !local && self.surface.has_smile();
        let total = if evenly {
            Some(self.variances(source, whole, &strikes, seen)?[0])
        } else {
            None
        };
        let known = self.known(source)?;
        let smiles = if local && !self.known.is_empty() {
            Some(self.smiles(source, &known)?)
        } else {
            None
        };
        let mut open = self.split(&known, one, 0.0, true);
        let first = Moment {
            risky: open.0,
            floor: open.1,
            variances: vec![0.0.into(); mesh.len()],
        };
        let (mut start, mut growth, mut discount) = (0.0, one, one);
        let mut variance = T::from(0.0);
        let (mut steps, mut targets) = (Vec::new(), Vec::new());
        // Without local volatility, the variance of the exchange rate runs along with that
        // of the price.
        let pulls = self.pull.is_some();
        let along = if pulls && !local {
            let all = match total {
                Some(total) => total,
                None => self.variances(source, whole, &strikes, seen)?[0],
            };
            if all.value() > 0.0 {
                source.pull / all.sqrt()
            } else {
                T::from(0.0)
            }
        } else {
            T::from(0.0)
        };
        for &(day, event) in moments {
            let next_growth = self.growth(source, day)?;
            let next_discount = self.discount(source, 2, day)?;
            let mut spread = Spread::Same(0.0.into());
            let mut fall = growth / next_growth;
            let mut pull = Vec::new();
            let close = self.split(&known, next_growth, day, false);
            let after = self.split(&known, next_growth, day, true);
            if local {
                let (end, after) = match &smiles {
                    Some(smiles) => {
                        let years = self.years(day)?;
                        let after =
                            (event.drop > 0.0).then(|| self.moment(smiles, after, years, mesh));
                        (self.moment(smiles, close, years, mesh), after)
                    }
                    None => {
                        let end = Moment {
                            risky: close.0,
                            floor: close.1,
                            variances: self.variances(source, day, &strikes, seen)?,
                        };
                        (end, None)
                    }
                };
                targets.push(Target {
                    end,
                    after,
                    time: day / whole,
                    length: (day - start) / whole,
                });
            } else {
                let next = match total {
                    Some(total) => total * (day / whole),
                    None => self.variances(source, day, &strikes, seen)?[0],
                };
                let half = (next - variance) * 0.5;
                variance = next;
                if pulls && self.known.is_empty() {
                    fall *= (along * half * 2.0).exp();
                } else if pulls {
                    let share = fall * ((along * half * 2.0).exp() - 1.0);
                    let floor = (open.1 + close.1) * 0.5;
                    pull = pulled(mesh, floor, |_, rest| share * rest);
                }
                spread = if self.known.is_empty() {
                    Spread::Same(half)
                } else {
                    // Known dividends do not vary.
                    let floor = (open.1 + close.1) * 0.5;
                    let one = |&price: &f64| {
                        let rest = -floor + price;
                        if rest.value() > 0.0 {
                            half * rest * rest
                        } else {
                            0.0.into()
                        }
                    };
                    Spread::Nodes(mesh.prices.iter().map(one).collect())
                };
            }
            open = after;
            steps.push(Step {
                fall,
                discount: next_discount / discount,
                spread,
                pull,
                event,
            });
            (start, growth, discount) = (day, next_growth, next_discount);
        }
        if local {
            calibrate(mesh, &mut steps, &first, &targets, crowd);
            // Local volatility agrees with options paid in the underlying's own currency, so
            // the pull comes on top of it.
            for (step, target) in steps.iter_mut().zip(&targets).filter(|_| pulls) {
                let Spread::Nodes(halves) = &step.spread else {
                    continue;
                };
                step.pull = pulled(mesh, target.end.floor, |i, rest| {
                    if halves[i].value() <= 0.0 {
                        return 0.0.into();
                    }
                    let deviation = (halves[i] * 2.0).sqrt() / rest;
                    let fall = source.pull * deviation * target.length.sqrt();
                    step.fall * (fall.exp() - 1.0) * rest
                });
            }
        }
        Ok(steps)
    }

    /// Solves for the value of one unit, at the day on which the spot price is paid.
    fn solve<T: Real>(&self, source: &Source<T>) -> Result<Outcome<T>> {
        let spot = self.underlying.spot();
        let events = self.events()?;
        let (coarse, levels) = self.mesh(&events)?;
        // The coarse mesh has half the nodes and a quarter of the steps.
        let meshes = [(coarse.refined(), 4), (coarse, 1)];
        if self.is_random() {
            return self.solve_randomly(source, &events, &meshes);
        }
        let mut solutions = Vec::new();
        for (mesh, split) in &meshes {
            let known = RefCell::new(BTreeMap::new());
            solutions.push(self.steps(
                source,
                mesh,
                &self.moments(&events, *split, 1.0),
                &known,
                None,
            )?);
        }
        let mut outcome = Outcome {
            value: T::from(0.0),
            delta: 0.0,
            gamma: 0.0,
            settled: self.course.is_none(),
            held: None,
            aging: 0.0,
        };
        for part in &self.parts {
            if outcome.touch(part, spot) {
                continue;
            }
            // With this mesh and these steps, the coarse solution has four times the
            // error of the fine one.
            for (i, share) in SHARES.into_iter().enumerate() {
                let mesh = &meshes[i].0;
                let claim = self.claim(part, mesh, &events)?;
                let (values, best) = claim.solve(mesh, &solutions[i]);
                let plain: Vec<f64> = values.iter().map(|x| x.value()).collect();
                let (delta, gamma) = mesh.slopes(&plain, claim.inside(mesh));
                let share = share * part.sign;
                outcome.value += values[mesh.spot] * share;
                outcome.delta += delta * share;
                outcome.gamma += gamma * share;
                outcome.settled &= best;
            }
        }
        for (i, share) in SHARES.into_iter().enumerate() {
            let (mesh, steps) = (&meshes[i].0, &solutions[i]);
            match &self.course {
                None => {}
                Some(Course::Extreme(e)) => {
                    add_extreme(&mut outcome, share, e, &levels, mesh, steps);
                }
                Some(Course::Average(average)) => {
                    let found = average.solve(mesh, steps)?;
                    let slopes = |values: &[T]| {
                        let plain: Vec<f64> = values.iter().map(|x| x.value()).collect();
                        mesh.slopes(&plain, (0, mesh.len() - 1))
                    };
                    let (whole, own) = (slopes(&found.whole), slopes(&found.held));
                    outcome.value += found.whole[mesh.spot] * share;
                    outcome.delta += whole.0 * share;
                    outcome.gamma += whole.1 * share;
                    let held = outcome.held.get_or_insert_default();
                    held.0 += own.0 * share;
                    held.1 += own.1 * share;
                }
            }
        }
        self.exercise_now(&mut outcome)?;
        Ok(outcome)
    }

    /// One part of the option on a mesh.
    fn claim(&self, part: &Part, mesh: &Mesh, events: &BTreeMap<i32, Event>) -> Result<Claim> {
        // Dividends on days on which levels are looked at or the option ends.
        let last_drop = events.get(&self.days).map_or(0.0, |e| e.drop);
        let looked = events.values().filter(|e| e.look && e.drop > 0.0);
        let mut drops: Vec<f64> = looked.map(|e| e.drop).collect();
        drops.extend(Some(last_drop).filter(|&d| d > 0.0));
        let levels = part.levels.as_ref();
        Ok(Claim {
            payoff: part.payoff.before(last_drop).on(mesh)?.1,
            exercise: match self.rights {
                Rights::AtExpiry => Exercise::Never,
                Rights::On(_) => Exercise::Sometimes,
                Rights::Always => Exercise::Always,
            },
            exercised: part.payoff.on(mesh)?.0,
            knocked: levels.map(|l| l.on(mesh, 0.0)),
            dropped: levels.map_or_else(Vec::new, |l| {
                drops.iter().map(|&d| (d, l.on(mesh, d))).collect()
            }),
        })
    }

    /// Exercises an option at once if today is one of its days and nothing is worth more.
    fn exercise_now<T: Real>(&self, outcome: &mut Outcome<T>) -> Result<()> {
        let spot = self.underlying.spot();
        if let Rights::On(dates) = &self.rights
            && dates.contains(&self.market.as_of())
        {
            // Bermudan options have one part.
            for part in &self.parts {
                let (now, slope) = part.payoff.at(spot)?;
                if now * part.sign > outcome.value.value() {
                    *outcome = Outcome {
                        value: (now * part.sign).into(),
                        delta: slope * part.sign,
                        gamma: 0.0,
                        settled: true,
                        held: None,
                        aging: 0.0,
                    };
                }
            }
        }
        Ok(())
    }

    /// About the deviation of the logarithm of the price at expiry, or more if the model
    /// makes large moves more likely than that says.
    fn reach_of_model(&self) -> Result<f64> {
        let quotes = self.surface.values();
        let years = self
            .market
            .volatility_years(&self.contract.underlying, self.contract.expiry);
        let deviation = heston::expected_variance(quotes, years).sqrt();
        let mut most = deviation;
        for place in [-2.0, 2.0] {
            // Some models give no volatility that far out, which says nothing.
            if let Ok(found) = heston::volatility(quotes, years, place * deviation) {
                most = most.max(found * years.sqrt());
            }
        }
        Ok(most)
    }

    /// Solves for a price with a random variance.
    fn solve_randomly<T: Real>(
        &self,
        source: &Source<T>,
        events: &BTreeMap<i32, Event>,
        meshes: &[(Mesh, usize)],
    ) -> Result<Outcome<T>> {
        let spot = self.underlying.spot();
        let swing = self.swing(source)?;
        let plain = self.swing(&self.plain())?;
        let years = self.years(f64::from(self.days))?;
        let coarse = self.variance_count();
        let mut outcome = Outcome {
            value: T::from(0.0),
            delta: 0.0,
            gamma: 0.0,
            settled: true,
            held: None,
            aging: 0.0,
        };
        let floor = self.split(&self.known(source)?, T::from(1.0), 0.0, true).1;
        let rest = spot - floor.value();
        // The fine grid has half the distance between prices, variances and moments.
        let grids = [2 * coarse, coarse].map(|parts| Variances::new(&plain, years, parts));
        let moments = self.moments(events, 1, plain.haste(years));
        let halved = halves(&moments);
        for (((mesh, _), variances), (moments, share)) in
            (meshes.iter().zip(&grids)).zip([&halved, &moments].into_iter().zip(SHARES))
        {
            let stretches = if self.is_blended() {
                self.blend(source, mesh, variances, moments)?
            } else {
                self.stretches(source, mesh, moments)?
            };
            // What varies today, times the leverage.
            let rest = if self.is_blended() {
                stretches[0].rests[mesh.spot].value()
            } else {
                rest
            };
            for part in &self.parts {
                if part.is_touched(spot) {
                    continue;
                }
                let claim = self.claim(part, mesh, events)?;
                let found = plane::solve(&claim, mesh, variances, &swing, &stretches);
                let share = share * part.sign;
                let values: Vec<T> = found.rows.iter().map(|row| row[mesh.spot]).collect();
                let inside = claim.inside(mesh);
                let slopes = found.rows.iter().map(|row| {
                    let row: Vec<f64> = row.iter().map(|x| x.value()).collect();
                    mesh.slopes(&row, inside)
                });
                let (deltas, gammas): (Vec<f64>, Vec<f64>) = slopes.unzip();
                let v = plain.now;
                let [value, by_variance, bend] = variances.read(&values, swing.now);
                let [delta, across, _] = variances.read(&deltas, v);
                let [gamma, ..] = variances.read(&gammas, v);
                outcome.value += value * share;
                outcome.delta += delta * share;
                outcome.gamma += gamma * share;
                let aging = 0.5 * v * rest * rest * gamma
                    + plain.speed * (plain.level - v) * by_variance.value()
                    + 0.5 * plain.size * plain.size * v * bend.value()
                    + plain.correlation * plain.size * v * rest * across;
                outcome.aging += aging * share;
                outcome.settled &= *variances.closest(&found.settled, v);
            }
        }
        for part in &self.parts {
            outcome.touch(part, spot);
        }
        self.exercise_now(&mut outcome)?;
        Ok(outcome)
    }

    /// The leverage at the nodes of a mesh, over steps up to the given moments.
    pub(crate) fn leverage(
        &self,
        source: &Source<f64>,
        events: &BTreeMap<i32, Event>,
        mesh: &Mesh,
    ) -> Result<(Moments, Vec<Stretch<f64>>)> {
        let swing = self.swing(source)?;
        let years = self.years(f64::from(self.days))?;
        let moments = self.moments(events, 1, swing.haste(years));
        let variances = Variances::new(&swing, years, self.variance_count());
        let stretches = self.blend(source, mesh, &variances, &moments)?;
        Ok((moments, stretches))
    }

    /// Variances on the coarse grid.
    fn variance_count(&self) -> usize {
        (self.engine.prices / 5).clamp(20, 100)
    }

    /// Steps for a price whose random variance is scaled to agree with the surface.
    fn blend<T: Real>(
        &self,
        source: &Source<T>,
        mesh: &Mesh,
        variances: &Variances,
        moments: &[(f64, Event)],
    ) -> Result<Vec<Stretch<T>>> {
        let mut lengths = Vec::with_capacity(moments.len());
        let mut years = 0.0;
        for &(day, _) in moments {
            let next = self.years(day)?;
            lengths.push(next - years);
            years = next;
        }
        let mut crowd = Crowd::new(mesh, variances, self.swing(source)?, lengths);
        let seen = RefCell::new(BTreeMap::new());
        self.steps(source, mesh, moments, &seen, Some(&mut crowd))?;
        Ok(crowd.stretches)
    }

    /// Steps for a price with a random variance.
    fn stretches<T: Real>(
        &self,
        source: &Source<T>,
        mesh: &Mesh,
        moments: &[(f64, Event)],
    ) -> Result<Vec<Stretch<T>>> {
        let one = T::from(1.0);
        let known = self.known(source)?;
        let mut floor = self.split(&known, one, 0.0, true).1;
        let (mut growth, mut discount, mut years) = (one, one, 0.0);
        let mut stretches = Vec::with_capacity(moments.len());
        for &(day, event) in moments {
            let next_growth = self.growth(source, day)?;
            let next_discount = self.discount(source, 2, day)?;
            let next_years = self.years(day)?;
            let middle = (floor + self.split(&known, next_growth, day, false).1) * 0.5;
            floor = self.split(&known, next_growth, day, true).1;
            let rest = |&price: &f64| {
                let rest = -middle + price;
                if rest.value() > 0.0 { rest } else { 0.0.into() }
            };
            stretches.push(Stretch {
                fall: growth / next_growth,
                discount: next_discount / discount,
                years: next_years - years,
                rests: mesh.prices.iter().map(rest).collect(),
                event,
            });
            (growth, discount, years) = (next_growth, next_discount, next_years);
        }
        Ok(stretches)
    }

    /// The payoff itself, on the expiry date.
    pub(crate) fn last(&self) -> Result<OptionValue> {
        let spot = self.underlying.spot();
        let initial = self.initial(&self.plain())?;
        let mut result = OptionValue::default();
        for part in &self.parts {
            let paid = part
                .levels
                .as_ref()
                .filter(|l| l.today != Some(false) && l.is_outside(spot))
                .map(|l| l.paid);
            let (value, slope) = match paid {
                Some((constant, slope)) => (constant + slope * spot, slope),
                None => part.payoff.at(spot)?,
            };
            result.npv += self.contract.units() * initial * part.sign * value;
            result.delta += self.contract.units() * initial * part.sign * slope;
        }
        Ok(result)
    }

    /// Discount factor up to the day on which the spot price is paid.
    pub(crate) fn initial<T: Real>(&self, source: &Source<T>) -> Result<T> {
        match self.underlying.pair() {
            None => Ok(1.0.into()),
            Some(_) => (source.discount)(2, self.curve_time(2, 0.0)?),
        }
    }

    /// Value of the whole quantity today.
    fn total<T: Real>(&self, source: &Source<T>) -> Result<T> {
        if self.days == 0 {
            return Ok(self.last()?.npv.into());
        }
        let outcome = self.solve(source)?;
        Ok(outcome.value * self.initial(source)? * self.contract.units())
    }

    pub(crate) fn plain(&self) -> Source<'_, f64> {
        self.moved(Shift::default())
    }

    /// Market data after a shift.
    pub(crate) fn moved(&self, by: Shift) -> Source<'_, f64> {
        let rate = self.underlying.dividend_yield().unwrap_or(0.0) + by.dividends;
        Source {
            discount: Box::new(move |i, time| {
                let value = self.market.curve(self.curves[i])?.discount_at(time)?;
                let more = if i == 1 { by.dividends } else { by.rates };
                Ok(if more == 0.0 {
                    value
                } else {
                    value * exp(-more * time)
                })
            }),
            kept: Box::new(move |years| exp(-rate * years)),
            quotes: self.surface.values().to_vec(),
            shift: by.volatility,
            lift: false,
            pull: self.pull_size(),
        }
    }

    /// Market data with derivatives: to a shift in interest rates, in dividends and in
    /// volatilities.
    fn shifted(&self) -> Source<'_, Dual<3>> {
        let rate = self.underlying.dividend_yield().unwrap_or(0.0);
        let shifted = |value: f64, years: f64, direction: usize| {
            let mut slopes = [0.0; 3];
            slopes[direction] = -years * value;
            Dual::new(value, slopes)
        };
        Source {
            discount: Box::new(move |i, time| {
                let value = self.market.curve(self.curves[i])?.discount_at(time)?;
                Ok(shifted(value, time, usize::from(i == 1)))
            }),
            kept: Box::new(move |years| shifted(exp(-rate * years), years, 1)),
            quotes: self.surface.values().iter().map(|&q| q.into()).collect(),
            shift: Dual::variable(0.0, 2),
            lift: false,
            pull: self.pull_size().into(),
        }
    }

    fn price(&self) -> Result<OptionValue> {
        if self.days == 0 {
            return self.last();
        }
        let source = self.shifted();
        let outcome = self.solve(&source)?;
        let quantity = self.contract.units();
        let total = outcome.value * self.initial(&source)? * quantity;
        let scale = quantity * self.initial(&self.plain())?;
        let [rho, dividend_rho, vega] = total.slopes();
        Ok(OptionValue {
            npv: total.value(),
            delta: scale * outcome.delta,
            gamma: scale * outcome.gamma,
            vega,
            theta: scale * self.theta(&outcome)?,
            rho,
            dividend_rho,
        })
    }

    /// Change over time of the value of one unit, from the equation that it solves.
    fn theta(&self, outcome: &Outcome<Dual<3>>) -> Result<f64> {
        if outcome.settled {
            return Ok(0.0);
        }
        let (source, spot) = (self.plain(), self.underlying.spot());
        let day = f64::from(self.days);
        let years = self
            .market
            .volatility_years(&self.contract.underlying, self.contract.expiry);
        // Rates apply up to delivery and volatility up to expiry.
        let start = self.underlying.spot_date(self.market)?;
        let end = self.underlying.settlement(self.contract.expiry)?;
        let share = day / f64::from(end.unix_days() - start.unix_days()).max(1.0);
        let carry = ln(self.growth(&source, day)?);
        let interest = -ln(self.discount(&source, 2, day)?);
        let known = self.known(&source)?;
        let (rest, floor) = self.split(&known, 1.0, 0.0, true);
        if self.is_random() {
            let rates = carry * spot * outcome.delta - interest * outcome.value.value();
            return Ok(-(rates * share / years + outcome.aging));
        }
        let variance = if self.uses_local() && !self.known.is_empty() {
            let smiles = self.smiles(&source, &known)?;
            smiles.at(self.years(1.0)?, ln((spot - floor) / rest)) / self.years(1.0)?
        } else if self.uses_local() {
            // The local volatility of this moment is that of the shortest options.
            let first = self
                .market
                .volatility_years(&self.contract.underlying, self.date(1)?);
            self.variances_on(&source, 1, &[spot])?[0] / first
        } else {
            self.variances_on(&source, self.days, &[self.strike.unwrap_or(spot)])?[0] / years
        };
        let (delta, gamma) = outcome.held.unwrap_or((outcome.delta, outcome.gamma));
        let rates = (carry * spot * delta - interest * outcome.value.value()) * share;
        let pull = source.pull * (variance / years).sqrt() * (spot - floor) * delta;
        Ok(pull - (rates / years + 0.5 * variance * (spot - floor).powi(2) * gamma))
    }

    pub(crate) fn pull_size(&self) -> f64 {
        self.pull.map_or(0.0, |p| p.size())
    }

    fn quanto_risk(&self) -> Result<QuantoRisk> {
        let Some(pull) = self.pull.filter(|_| self.days > 0) else {
            return Ok(QuantoRisk::default());
        };
        let rate = self.underlying.dividend_yield().unwrap_or(0.0);
        let total = self.total::<Dual<1>>(&Source {
            discount: Box::new(|i, time| {
                let curve = self.market.curve(self.curves[i])?;
                curve.discount_at(time).map(Dual::from)
            }),
            kept: Box::new(move |years| exp(-rate * years).into()),
            quotes: self.surface.values().iter().map(|&q| q.into()).collect(),
            shift: 0.0.into(),
            lift: false,
            pull: Dual::variable(pull.size(), 0),
        })?;
        Ok(QuantoRisk::new(&pull, total.derivative(0)))
    }

    fn quote_sensitivities(&self, curve: &str) -> Result<Vec<f64>> {
        let rate = self.underlying.dividend_yield().unwrap_or(0.0);
        gradient(self.market, curve, self.curves, |views| {
            self.total::<Dual<WIDTH>>(&Source {
                discount: Box::new(|i, time| View::discount(&views[i], time)),
                kept: Box::new(move |years| exp(-rate * years).into()),
                quotes: self.surface.values().iter().map(|&q| q.into()).collect(),
                shift: 0.0.into(),
                lift: true,
                pull: self.pull_size().into(),
            })
        })
    }

    fn volatility_sensitivities(&self) -> Result<Vec<f64>> {
        let rate = self.underlying.dividend_yield().unwrap_or(0.0);
        let values = self.surface.values();
        let mut result = Vec::with_capacity(values.len() + WIDTH);
        for first in (0..values.len()).step_by(WIDTH) {
            let lift = |(i, &q): (usize, &f64)| match i.checked_sub(first) {
                Some(k) if k < WIDTH => Dual::variable(q, k),
                _ => Dual::from(q),
            };
            let total = self.total::<Dual<WIDTH>>(&Source {
                discount: Box::new(|i, time| {
                    let curve = self.market.curve(self.curves[i])?;
                    curve.discount_at(time).map(Dual::from)
                }),
                kept: Box::new(move |years| exp(-rate * years).into()),
                quotes: values.iter().enumerate().map(lift).collect(),
                shift: 0.0.into(),
                lift: true,
                pull: self.pull_size().into(),
            })?;
            result.extend(total.slopes());
        }
        result.truncate(values.len());
        Ok(result)
    }
}

/// An amount at each node by which the price falls, given the part of the price above a
/// floor that does not vary.
fn pulled<T: Real>(mesh: &Mesh, floor: T, one: impl Fn(usize, T) -> T) -> Vec<T> {
    let at = |(i, &price): (usize, &f64)| {
        let rest = -floor + price;
        if rest.value() > 0.0 {
            one(i, rest)
        } else {
            0.0.into()
        }
    };
    mesh.prices.iter().enumerate().map(at).collect()
}

/// Weights of the fine and the coarse solution.
const SHARES: [f64; 2] = [4.0 / 3.0, -1.0 / 3.0];

/// How far to move a level to see what that changes, in deviations of one day.
const NUDGE: f64 = 0.35;

/// Adds what the highest or lowest price gains beyond a level: the chance to touch each
/// price beyond it.
fn add_extreme<T: Real>(
    outcome: &mut Outcome<T>,
    share: f64,
    extreme: &Extreme,
    levels: &[(f64, f64)],
    mesh: &Mesh,
    steps: &[Step<T>],
) {
    let (spot, side) = (mesh.spot, extreme.side);
    let mut discount = T::from(1.0);
    for step in steps {
        discount *= step.discount;
    }
    let mut nodes: Vec<usize> = levels.iter().map(|l| mesh.nearest(l.0)).collect();
    // How much is lost if the level itself moves.
    let moves = extreme.trails && extreme.daily;
    if moves {
        nodes.push(spot);
    }
    let all = untouched(mesh, steps, side, extreme.daily, &nodes);
    let last = mesh.len() - 1;
    let slopes = |k: usize| {
        let plain: Vec<f64> = all[k].iter().map(|x| x.value()).collect();
        // Beyond a level that always counts, values follow another line.
        let range = match (extreme.daily, side > 0.0) {
            (true, _) => (0, last),
            (false, true) => (0, nodes[k]),
            (false, false) => (nodes[k], last),
        };
        mesh.slopes(&plain, range)
    };
    let (mut value, mut delta, mut gamma) = (T::from(0.0), 0.0, 0.0);
    for (k, &(_, weight)) in levels.iter().enumerate() {
        let (first, second) = slopes(k);
        value += (discount - all[k][spot]) * weight;
        delta -= first * weight;
        gamma -= second * weight;
    }
    outcome.value += value * share;
    let held = outcome.held.unwrap_or((outcome.delta, outcome.gamma));
    outcome.delta += delta * share;
    outcome.gamma += gamma * share;
    if extreme.trails && !levels.is_empty() {
        // The parts are linear, so they add nothing to these.
        outcome.held = Some((held.0 + delta * share, held.1 + gamma * share));
        let point = |k: usize| (levels[k].0, all[k][spot].value());
        if moves {
            let k = levels.len();
            outcome.delta += side * all[k][spot].value() * share;
            let (low, high) = (point(k - 2), point(k - 1));
            let along = 2.0 * slopes(k).0 + (high.1 - low.1) / (high.0 - low.0);
            outcome.gamma += side * along * share;
        } else {
            // At the level itself, a move of both changes nothing.
            let near: Vec<_> = (0..POINTS).map(point).collect();
            outcome.gamma -= side * slope_at(extreme.level, 0.0, &near) * share;
        }
    }
}

/// Net present value only.
pub(crate) fn npv(
    option: &impl Gridded,
    contract: &Contract,
    engine: FiniteDifferenceEngine,
    market: &Market,
) -> Result<f64> {
    if contract.expiry < market.as_of() {
        return Ok(0.0);
    }
    let job = Job::new(option, contract, engine, market)?;
    job.total(&job.plain())
}

/// Value and Greeks.
pub(crate) fn price(
    option: &impl Gridded,
    contract: &Contract,
    engine: FiniteDifferenceEngine,
    market: &Market,
) -> Result<OptionValue> {
    if contract.expiry < market.as_of() {
        return Ok(OptionValue::default());
    }
    Job::new(option, contract, engine, market)?.price()
}

pub(crate) fn quote_sensitivities(
    option: &impl Gridded,
    contract: &Contract,
    engine: FiniteDifferenceEngine,
    market: &Market,
    curve: &str,
) -> Result<Vec<f64>> {
    if contract.expiry < market.as_of() {
        return Ok(vec![0.0; market.quote_count(curve)?]);
    }
    let job = Job::new(option, contract, engine, market)?;
    let mut slopes = job.quote_sensitivities(curve)?;
    contract.follow_fx(&mut slopes, market, curve, || job.quanto_risk())?;
    Ok(slopes)
}

pub(crate) fn quanto_risk(
    option: &impl Gridded,
    contract: &Contract,
    engine: FiniteDifferenceEngine,
    market: &Market,
) -> Result<QuantoRisk> {
    if contract.expiry < market.as_of() {
        return Ok(QuantoRisk::default());
    }
    Job::new(option, contract, engine, market)?.quanto_risk()
}

pub(crate) fn volatility_sensitivities(
    option: &impl Gridded,
    contract: &Contract,
    engine: FiniteDifferenceEngine,
    market: &Market,
) -> Result<Vec<f64>> {
    let surface = market.volatility_surface(&contract.underlying)?;
    if surface.is_custom() {
        return Err(no_quotes(&contract.underlying));
    }
    if contract.expiry < market.as_of() {
        return Ok(vec![0.0; surface.values().len()]);
    }
    Job::new(option, contract, engine, market)?.volatility_sensitivities()
}

/// The moments and those half way between them.
fn halves(moments: &[(f64, Event)]) -> Vec<(f64, Event)> {
    let mut start = 0.0;
    let both = |&(day, event): &(f64, Event)| {
        let middle = 0.5 * (start + day);
        start = day;
        [(middle, Event::default()), (day, event)]
    };
    moments.iter().flat_map(both).collect()
}

/// An error for what has no value under a model here.
fn check_model(surface: &Volatility, contract: &Contract) -> Result<()> {
    let refuse = |what: &str| {
        Err(Error::Unsupported(format!(
            "{:?} has the volatility of a Heston model, under which {what}",
            contract.underlying
        )))
    };
    if contract.quanto.is_some() {
        return refuse("payouts in another currency have no value here");
    }
    if surface.is_model() && surface.values().get(CALM).is_some_and(|x| *x > 0.0) {
        return refuse(
            "jumps are only supported for options that depend on nothing but the price at \
             expiry; fit a model without jumps",
        );
    }
    Ok(())
}

/// An error if quotes contradict each other up to the option's expiry. Local volatility
/// would then miss some of them without saying so.
fn refuse_arbitrage(market: &Market, contract: &Contract) -> Result<()> {
    let name = &contract.underlying;
    let surface = market.volatility_surface(name)?;
    if surface.is_custom() {
        return Ok(());
    }
    let end = surface.expiries().find(|&d| d >= contract.expiry);
    let checks = market.arbitrage_checks(name, surface.values(), false)?;
    let relevant = |date: Date| end.is_none_or(|end| date <= end);
    match checks
        .iter()
        .find(|c| c.fails() && relevant(c.place.expiry))
    {
        Some(found) => Err(Error::invalid(format!(
            "no local volatility fits the volatilities of {name:?}, because they allow {} \
             arbitrage up to {} at a strike of {}; Market::volatility_arbitrage lists all \
             such places, and with_arbitrage_removed changes the quotes as little as possible",
            found.place.kind, found.place.expiry, found.place.strike
        ))),
        None => Ok(()),
    }
}

pub(crate) fn no_quotes(name: &str) -> Error {
    Error::Unsupported(format!(
        "the volatility of {name:?} comes from user code, so it has no quotes"
    ))
}

/// The one volatility at which one option, bought, is worth a price.
pub(crate) fn implied_volatility(
    option: &impl Gridded,
    contract: &Contract,
    engine: FiniteDifferenceEngine,
    market: &Market,
    price: f64,
) -> Result<f64> {
    if contract.expiry <= market.as_of() {
        return Err(Error::OutOfRange(format!(
            "the option expired on {}, so its price implies no volatility",
            contract.expiry
        )));
    }
    if !price.is_finite() {
        return Err(Error::invalid(format!("price must be finite, got {price}")));
    }
    let name = &contract.underlying;
    let day_count = market
        .volatility_surface(name)
        .map(Volatility::day_count)
        .unwrap_or(DayCount::Actual365Fixed);
    let years = market.volatility_years(name, contract.expiry);
    let one = Contract {
        quantity: 1.0,
        ..contract.clone()
    };
    let has_smile = market
        .volatility_surface(name)
        .is_ok_and(Volatility::has_smile);
    let quoted = option.single_strike().filter(|_| has_smile);
    let engine = FiniteDifferenceEngine {
        local: false,
        ..engine
    };
    let value = |deviation: f64| -> Result<f64> {
        let volatility = deviation / years.sqrt();
        let flat = match quoted {
            // Read as the market's own volatilities are.
            Some(strike) => {
                Volatility::by_strike(&[(contract.expiry, vec![(strike, volatility)])])?
            }
            None => Volatility::flat(volatility)?,
        };
        let flat = flat.with_day_count(day_count)?;
        npv(
            option,
            &one,
            engine,
            &market.with_volatility(name.as_str(), flat)?,
        )
    };
    let least = value(LEAST_DEVIATION)?;
    if price <= least {
        return Err(Error::ImpossiblePrice(format!(
            "price {price} is not above {least}, the value without any volatility"
        )));
    }
    let mut high = 0.5;
    while value(high)? < price {
        high *= 2.0;
        if high > 16.0 {
            return Err(Error::ImpossiblePrice(format!(
                "price {price} is above what this option can be worth"
            )));
        }
    }
    let gap = |deviation| Ok::<_, Error>(value(deviation)? - price);
    let deviation = brent(gap, LEAST_DEVIATION, high, 1e-10).map_err(|e| match e {
        oxi_ito_math::SolverError::Function(e) => e,
        other => Error::NoConvergence(other.to_string()),
    })?;
    Ok(deviation / years.sqrt())
}

/// A deviation so small that a grid cannot tell it from none.
const LEAST_DEVIATION: f64 = 1e-3;
