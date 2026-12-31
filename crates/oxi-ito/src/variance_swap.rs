// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation of the replication in K. Demeterfi, E. Derman, M. Kamal and
// J. Zou, "A guide to volatility and variance swaps" (1999), with an integral over all
// strikes instead of a sum over given ones.

use oxi_ito_math::{exp, exp_m1, ln, ln_1p};
use std::sync::OnceLock;

use oxi_ito_math::gauss_legendre;
use oxi_ito_time::Date;

use crate::average::black_slopes;
use crate::contract::{Contract, check_level};
use crate::error::finite;
use crate::heston::expected_variance;
use crate::path::{self, Fall, Forward, Outlook, Path, Point, growth, path_methods};
use crate::{Error, Market, OptionValue, PricingEngine, Result};

/// A swap of the variance that prices turn out to have against a fixed one.
///
/// At expiry, each unit pays the realised variance less the square of the strike. With
/// closes $S_0$ to $S_N$ on the given dates and 252 days in a year, the realised variance
/// is
///
/// $$ \frac{252}{N} \sum_{i=1}^{N} \ln^2 \frac{S_i}{S_{i-1}} $$
///
/// Past prices come from [`Market::with_past_prices`].
///
/// ```
/// use oxi_ito::{Calendar, Date, DayCount, DiscountCurve, Market, Underlying, VarianceSwap};
/// use oxi_ito::Volatility;
///
/// let today = Date::new(2026, 3, 16)?;
/// let expiry = Date::new(2026, 12, 18)?;
/// let smile = [(80.0, 0.31), (100.0, 0.25), (120.0, 0.22)];
/// let market = Market::new(today)
///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
///     .with_volatility("ACME", Volatility::by_strike(&[(expiry, smile.to_vec())])?)?;
///
/// let dates: Vec<Date> = Calendar::Nyse.business_days(today, expiry).collect();
/// let swap = VarianceSwap::new("ACME", 0.25, &dates)?;
/// // Strikes on both sides count, so a smile raises the fair strike.
/// let fair = swap.fair_strike(&market)?;
/// assert!(fair > 0.26 && fair < 0.27);
/// assert!(VarianceSwap::new("ACME", fair, &dates)?.price(&market)?.npv.abs() < 1e-12);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct VarianceSwap {
    contract: Contract,
    strike: f64,
    dates: Vec<Date>,
    annual_days: f64,
    dividends_count: bool,
    /// Level as a volatility, and volatility of variance.
    cap: Option<(f64, f64)>,
    /// Logarithm of the price after a jump over that before, and jumps per year.
    jumps: Option<(f64, f64)>,
    quoted: Option<f64>,
}

/// Squared returns so far, with their number and the last price that is known.
type Realised = (f64, usize, Option<(Date, f64)>);

impl VarianceSwap {
    /// A swap that receives realised variance and pays the square of `strike`, which is a
    /// volatility.
    ///
    /// Each date is one on which a price is taken. The first starts the first return, and
    /// the last is the expiry.
    pub fn new(underlying: impl Into<String>, strike: f64, dates: &[Date]) -> Result<Self> {
        let expiry = match dates {
            [_, .., last] => *last,
            _ => return Err(Error::invalid("a variance swap needs at least two dates")),
        };
        if let Some(pair) = dates.windows(2).find(|p| p[0] >= p[1]) {
            return Err(Error::invalid(format!(
                "dates must ascend, but {} is followed by {}",
                pair[0], pair[1]
            )));
        }
        if !(strike >= 0.0 && strike.is_finite()) {
            return Err(Error::invalid(format!(
                "strike must be a volatility of at least zero, got {strike}"
            )));
        }
        Ok(Self {
            contract: Contract::new(underlying, expiry),
            strike,
            dates: dates.to_vec(),
            annual_days: 252.0,
            dividends_count: false,
            cap: None,
            jumps: None,
            quoted: None,
        })
    }

    /// Lets the fall of the price by a cash dividend count as a return, as is usual for
    /// swaps on an index.
    ///
    /// Without this, the price before the ex-date is lowered by the dividend first, as is
    /// usual for single shares. The underlying must then also list
    /// [cash dividends](crate::Underlying::with_cash_dividends) already paid since the
    /// first date.
    pub fn with_dividends_in_returns(mut self) -> Self {
        self.dividends_count = true;
        self
    }

    /// Limits the realised variance to the square of a volatility. For swaps on single
    /// shares, this is often 2.5 times the strike.
    ///
    /// What a cap is worth depends on how much the expected variance itself moves, which
    /// option prices do not say. `volatility_of_variance` is the annual volatility of the
    /// variance expected at any moment.
    pub fn with_cap(mut self, level: f64, volatility_of_variance: f64) -> Result<Self> {
        let level = check_level("cap", level)?;
        if !(volatility_of_variance >= 0.0 && volatility_of_variance.is_finite()) {
            return Err(Error::invalid(format!(
                "volatility of variance must be at least zero, got {volatility_of_variance}"
            )));
        }
        self.cap = Some((level, volatility_of_variance));
        Ok(self)
    }

    /// Adds the variance that jumps realise beyond what the options pay for.
    ///
    /// `size` is the return of a jump, such as -0.2 for a crash by a fifth, and `per_year`
    /// how many to expect. Option prices do not tell these numbers apart from ordinary
    /// volatility, so they are yours to choose.
    pub fn with_jumps(mut self, size: f64, per_year: f64) -> Result<Self> {
        if !(size > -1.0 && size.is_finite()) {
            return Err(Error::invalid(format!(
                "a jump must be a return above -1, got {size}"
            )));
        }
        if !(per_year >= 0.0 && per_year.is_finite()) {
            return Err(Error::invalid(format!(
                "the number of jumps per year must be at least zero, got {per_year}"
            )));
        }
        self.jumps = Some((ln_1p(size), per_year));
        Ok(self)
    }

    /// Uses a quoted swap level for the returns still to come, instead of options.
    ///
    /// `volatility` is the fair strike in the market of a swap without a cap over the
    /// remaining dates. The value then no longer depends on the volatility surface, and vega
    /// is with respect to this quote.
    pub fn with_quoted_volatility(mut self, volatility: f64) -> Result<Self> {
        self.quoted = Some(check_level("quoted volatility", volatility)?);
        Ok(self)
    }

    /// Sets the quantity as a vega notional: the approximate gain for each percentage
    /// point by which realised volatility ends above the strike.
    ///
    /// That is a [quantity](Self::with_quantity) of 100 times the notional over twice the
    /// strike.
    pub fn with_vega_notional(self, notional: f64) -> Result<Self> {
        if self.strike == 0.0 {
            return Err(Error::invalid("a vega notional needs a strike above zero"));
        }
        let quantity = finite("vega notional", notional)? * 50.0 / self.strike;
        self.with_quantity(quantity)
    }

    /// Sets the number of days in a year that turns daily variance into annual variance.
    pub fn with_annual_days(mut self, days: f64) -> Result<Self> {
        self.annual_days = check_level("number of days in a year", days)?;
        Ok(self)
    }

    /// The strike, as a volatility.
    pub fn strike(&self) -> f64 {
        self.strike
    }

    /// The dates on which prices are taken.
    pub fn dates(&self) -> &[Date] {
        &self.dates
    }

    /// Number of days in a year.
    pub fn annual_days(&self) -> f64 {
        self.annual_days
    }

    /// Whether the fall of the price by a cash dividend counts as a return.
    pub fn has_dividends_in_returns(&self) -> bool {
        self.dividends_count
    }

    /// The highest variance that counts, as a volatility.
    pub fn cap(&self) -> Option<f64> {
        self.cap.map(|c| c.0)
    }

    /// The logarithmic return from one price to a later one, less dividends.
    fn step(&self, market: &Market, from: (Date, f64), to: (Date, f64)) -> Result<f64> {
        let mut before = from.1;
        if !self.dividends_count {
            let underlying = market.underlying(&self.contract.underlying)?;
            let paid = underlying.cash_dividends_between(from.0, to.0);
            before -= paid.map(|p| p.1).sum::<f64>();
        }
        if before <= 0.0 {
            return Err(Error::invalid(format!(
                "the price of {:?} on {} is lower than the dividends paid by {}",
                self.contract.underlying, from.0, to.0
            )));
        }
        Ok(ln(to.1 / before))
    }

    /// Squared returns so far, with their number and the last price that is known.
    fn realised(&self, market: &Market) -> Result<Realised> {
        let mut last: Option<(Date, f64)> = None;
        let (mut total, mut count) = (0.0, 0);
        for &date in self.dates.iter().take_while(|&&d| d <= market.as_of()) {
            let Some(price) = market.past_price(&self.contract.underlying, date)? else {
                break;
            };
            if let Some(before) = last {
                total += self.step(market, before, (date, price))?.powi(2);
                count += 1;
            }
            last = Some((date, price));
        }
        Ok((total, count, last))
    }

    /// Volatility of the returns between past prices, or `None` before there are any.
    pub fn realised_volatility(&self, market: &Market) -> Result<Option<f64>> {
        let (total, count, _) = self.realised(market)?;
        Ok((count > 0).then(|| (total * self.annual_days / count as f64).sqrt()))
    }

    /// The strike at which the swap is worth nothing, given the prices so far and the
    /// [cap](Self::with_cap), if there is one.
    pub fn fair_strike(&self, market: &Market) -> Result<f64> {
        let expiry = self.contract.expiry;
        if expiry < market.as_of() {
            return Err(Error::OutOfRange(format!("the swap expired on {expiry}")));
        }
        let value = self.outlook(market)?.value;
        Ok((value + self.strike * self.strike).max(0.0).sqrt())
    }
}

path_methods!(VarianceSwap, "[`VarianceSwapEngine`]");

impl Path for VarianceSwap {
    fn contract(&self) -> &Contract {
        &self.contract
    }

    fn outlook(&self, market: &Market) -> Result<Outlook> {
        let (realised, count, last) = self.realised(market)?;
        let returns = (self.dates.len() - 1) as f64;
        let scale = self.annual_days / returns;
        let mut known = Outlook {
            value: realised * scale,
            ..Outlook::default()
        };
        let as_of = market.as_of();
        let mut rest = Outlook::default();
        let mut spread = 0.0;
        let mut calms = 0.0;
        if count + 1 < self.dates.len() {
            let name = &self.contract.underlying;
            if let Some(last) = last {
                // The return that has begun.
                let spot = market.underlying(name)?.spot();
                let started = self.step(market, last, (as_of, spot))?;
                known.value += scale * started * started;
                known.spot = scale * 2.0 * started;
                known.curvature = scale * 2.0 * (1.0 - started);
            }
            let years = |date: Date| market.volatility_years(name, date);
            let first = years(self.dates[0].max(as_of));
            let length = years(self.contract.expiry) - first;
            let has_begun = self.dates[0] <= as_of;
            if let Some(level) = self.quoted {
                let share = (returns - count as f64) / returns;
                rest.value = level * level * share;
                rest.vega = 2.0 * level * share;
                if has_begun && length > 0.0 {
                    rest.theta = -rest.value / length;
                }
            } else {
                for (date, sign) in [(self.contract.expiry, scale), (self.dates[0], -scale)] {
                    if date > as_of {
                        self.expected(market, date, sign, &mut rest)?;
                    }
                }
                if let Some((size, per_year)) = self.jumps {
                    let each = size * size - 2.0 * (exp_m1(size) - size);
                    rest.value += scale * per_year * length * each;
                    if has_begun {
                        rest.theta -= scale * per_year * each;
                    }
                }
            }
            if let Some((_, moves)) = self.cap {
                // The variance expected on average over the swap moves with all news before
                // it starts, and with a third of that of its own length.
                let square = moves * moves;
                spread = square * (first + length / 3.0);
                calms = if has_begun { square / 3.0 } else { square };
            }
        }
        let mut total = match self.cap {
            Some((level, _)) => capped(&known, rest, level * level, spread, calms),
            None => {
                rest.value += known.value;
                rest.spot += known.spot;
                rest.curvature += known.curvature;
                rest
            }
        };
        total.value -= self.strike * self.strike;
        Ok(total)
    }
}

/// The lower of a limit and a known variance plus one still to come, which is lognormal with
/// variance `spread` of its logarithm. That falls by `calms` each year.
fn capped(known: &Outlook, mut rest: Outlook, limit: f64, spread: f64, calms: f64) -> Outlook {
    let left = limit - known.value;
    let mean = rest.value;
    let (above, slope, by_spread, bend, by_known) = if left <= 0.0 || mean <= 0.0 {
        // The limit is passed for certain, or never.
        let is_above = f64::from(u8::from(known.value + mean > limit));
        ((mean - left) * is_above, is_above, 0.0, 0.0, is_above)
    } else {
        let [value, slope, by_spread, bend] = black_slopes(1.0, mean, left, spread);
        (value, slope, by_spread, bend, (slope * mean - value) / left)
    };
    let move_of_mean = rest.spot + rest.points.iter().map(|p| p.carry).sum::<f64>();
    let along = if bend == 0.0 {
        0.0
    } else {
        bend * (move_of_mean + mean * known.spot / left).powi(2)
    };
    rest.value += known.value - above;
    let (keep, keep_known) = (1.0 - slope, 1.0 - by_known);
    rest.spot = keep * rest.spot + keep_known * known.spot;
    rest.curvature = keep * rest.curvature + keep_known * known.curvature - along;
    rest.vega *= keep;
    rest.theta = keep * rest.theta + by_spread * calms;
    for p in &mut rest.points {
        p.carry *= keep;
        p.variance *= keep;
    }
    for (_, scale) in &mut rest.expected {
        *scale *= keep;
    }
    for fall in &mut rest.falls {
        fall.scale *= keep;
    }
    rest
}

impl VarianceSwap {
    /// Adds `scale` times the variance expected up to a date.
    fn expected(&self, market: &Market, date: Date, scale: f64, to: &mut Outlook) -> Result<()> {
        let name = &self.contract.underlying;
        let underlying = market.underlying(name)?;
        let paid: Vec<_> = underlying
            .cash_dividends_between(market.as_of(), date)
            .collect();
        let surface = market.volatility_surface(name)?;
        if surface.is_model() {
            if self.jumps.is_some() && surface.heston_model().is_some_and(|m| m.jumps.is_some()) {
                return Err(Error::invalid(format!(
                    "jumps are given twice: for the swap and in the model of {name:?}"
                )));
            }
            let years = market.volatility_years(name, date);
            to.value += scale * expected_variance(surface.values(), years);
            to.expected.push((date, scale));
            if paid.is_empty() {
                return Ok(());
            }
            // The model describes the price without the known value of these dividends, which
            // does not vary. So the variance of the whole price is lower.
            let from_spot = Forward::new(market, name, date)?;
            let start = underlying.spot() * growth(market, underlying, date)?;
            to.value += scale * 2.0 * ln(start / from_spot.value);
            to.curvature += scale * 2.0 * (from_spot.lever * from_spot.lever - 1.0);
            from_spot.pass_on(-2.0 * scale, &mut to.points);
            for (ex, amount) in paid {
                let from_spot = Forward::new(market, name, ex)?;
                let fall = Fall {
                    date: ex,
                    forward: from_spot.value,
                    amount,
                    line: 2.0,
                    square: f64::from(u8::from(self.dividends_count)),
                    scale,
                };
                let years = market.volatility_years(name, ex);
                let [value, first, second] = fall.averages(surface.values(), years)?;
                to.value += scale * value;
                to.curvature += scale * (second - first) * from_spot.lever * from_spot.lever;
                to.points.push(Point::growth(ex, scale * first));
                from_spot.pass_on(scale * first, &mut to.points);
                to.falls.push(fall);
            }
            return Ok(());
        }
        let has_smile = market.volatility_surface(name)?.has_smile();
        if !paid.is_empty() && !has_smile {
            // The volatility is that of the price between ex-dates.
            let volatility = market.volatility(name, date, None)?;
            let variance = volatility * volatility * market.volatility_years(name, date);
            to.value += scale * variance;
            to.points.push(Point {
                date,
                strike: market.option_forward(name, date)?,
                carry: 0.0,
                variance: scale,
                volatility,
            });
        } else {
            let all = Claim {
                bend: &|k| 2.0 / (k * k),
                value: &|f| -2.0 * ln(f),
                slope: &|f| -2.0 / f,
            };
            // Expected growth less that of the logarithm is half the variance.
            all.add(market, name, date, scale, to)?;
            let start = underlying.spot();
            to.value += scale * 2.0 * ln(start * growth(market, underlying, date)?);
            to.curvature -= scale * 2.0;
            to.points.push(Point::growth(date, scale * 2.0));
        }
        for (ex, amount) in paid {
            // How the logarithm falls on the ex-date, by the price after it.
            let fall = |s: f64| -ln_1p(amount / s);
            let first = |s: f64| amount / (s * (s + amount));
            let second = |s: f64| -amount * (2.0 * s + amount) / (s * (s + amount)).powi(2);
            let (own, square) = (
                f64::from(u8::from(has_smile)) * 2.0,
                f64::from(u8::from(self.dividends_count)),
            );
            if own == 0.0 && square == 0.0 {
                continue;
            }
            let claim = Claim {
                value: &|s| own * fall(s) + square * fall(s).powi(2),
                slope: &|s| (own + square * 2.0 * fall(s)) * first(s),
                bend: &|s| {
                    (own + square * 2.0 * fall(s)) * second(s) + square * 2.0 * first(s).powi(2)
                },
            };
            claim.add(market, name, ex, scale, to)?;
        }
        Ok(())
    }
}

/// Points in each panel of the integral.
const POINTS: usize = 8;

/// A payment that is any smooth function of the price on a date, which is worth options
/// at all strikes.
struct Claim<'a> {
    value: &'a dyn Fn(f64) -> f64,
    slope: &'a dyn Fn(f64) -> f64,
    /// Second derivative.
    bend: &'a dyn Fn(f64) -> f64,
}

impl Claim<'_> {
    /// Adds `scale` times the expected payment on a date.
    fn add(
        &self,
        market: &Market,
        name: &str,
        date: Date,
        scale: f64,
        result: &mut Outlook,
    ) -> Result<()> {
        static RULE: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
        let rule = RULE.get_or_init(|| gauss_legendre(POINTS));
        let quotes = market.volatility_surface(name)?.values();
        let from_spot = Forward::new(market, name, date)?;
        let forward = from_spot.value;
        let kept = market.kept(name);
        let slice = market.volatility_slice(name, date, quotes, false, &|| Ok(forward), &kept)?;
        let years = market.volatility_years(name, date);
        let width = 0.75 * slice.at(forward)? * years.sqrt();

        let mut total = (self.value)(forward);
        let mut carry = (self.slope)(forward) * forward;
        let mut curvature = 0.0;
        let mut bends = slice.bends();
        bends.iter_mut().for_each(|k| *k = ln(*k / forward));
        for side in [1.0, -1.0].into_iter().filter(|_| width > 0.0) {
            // Panels run from the forward outwards and end wherever the smile bends.
            let mut stops: Vec<f64> = bends.iter().map(|k| k * side).collect();
            stops.sort_by(f64::total_cmp);
            let mut stops = stops.into_iter().filter(|&k| k > 1e-9).peekable();
            let (mut from, mut panels, mut sum) = (0.0, 0, 0.0);
            loop {
                let mut to = from + width;
                if let Some(stop) = stops.next_if(|&k| k < to) {
                    to = stop;
                }
                let half = 0.5 * (to - from);
                let mut added = 0.0;
                for &(x, weight) in rule {
                    let strike = forward * exp(side * (from + half * (1.0 + x)));
                    let volatility = slice.at(strike)?;
                    let share = half * weight * strike * (self.bend)(strike);
                    let [value, delta, vega, gamma] =
                        black_slopes(side, forward, strike, volatility * volatility * years);
                    added += share * value;
                    curvature += share * gamma * forward * forward;
                    let own = share * delta * forward;
                    carry += own;
                    result.points.push(Point {
                        date,
                        strike,
                        carry: scale * own,
                        variance: scale * share * vega,
                        volatility,
                    });
                }
                sum += added;
                from = to;
                panels += 1;
                if from > 4.0 * width && added.abs() <= 1e-13 * sum.abs() {
                    break;
                }
                if panels == 400 {
                    return Err(Error::NoConvergence(format!(
                        "volatilities of {name:?} for {date} rise so much away from the forward \
                         that the expected variance has no limit"
                    )));
                }
            }
            total += sum;
        }
        // The second derivative at the forward itself is that of options on both sides.
        let own = (self.slope)(forward) * forward;
        result.points.push(Point::growth(date, scale * own));
        from_spot.pass_on(scale * carry, &mut result.points);
        result.value += scale * total;
        result.curvature += scale * curvature * from_spot.lever.powi(2);
        Ok(())
    }
}

/// Values variance swaps from the options at all strikes.
///
/// # Model
///
/// If the price moves without jumps, whatever its volatility does, the variance expected up
/// to $T$ is worth options out of the money at all strikes $K$ around the forward $F$:
///
/// $$ 2 \int_0^F \frac{P(K)}{K^2}\,dK + 2 \int_F^\infty \frac{C(K)}{K^2}\,dK $$
///
/// where $P$ and $C$ are undiscounted values of puts and calls. To this come the squared
/// returns so far, and that of today's price since the last one taken. A swap that starts
/// later is worth the variance up to its end less that up to its start.
///
/// # Assumptions
///
/// - Prices do not jump, unless [`with_jumps`](VarianceSwap::with_jumps) says so. A crash
///   by $J$ in the logarithm realises $J^2 - 2(e^J - 1 - J)$ more variance than the options
///   pay for.
/// - Under a [Heston model](crate::Heston), the expected variance is that of the model,
///   with the squares of its jumps. The volatility of variance for a cap is still its own.
///   Cash dividends lower it a little, because their known value does not vary.
/// - The squares of expected returns are left out. They matter little for daily prices, but
///   add up for monthly ones.
/// - The far wings of the smile count. They come from the way
///   [`Volatility`](crate::Volatility) continues beyond its last quotes.
/// - Up to a [cap](VarianceSwap::with_cap), the variance still to come is lognormal. If the
///   variance expected at each moment has a volatility $\nu$, that of the average over a
///   time $T$ from now has a total variance of $\nu^2 T / 3$.
/// - A cash dividend adds a payment that depends on the price on its ex-date, which is also
///   worth options at all strikes. At one volatility for all strikes, that is the volatility
///   of the price between ex-dates.
///
/// # Tolerance
///
/// The integral is exact to 1e-9 relative. At one volatility for all strikes, the variance
/// is its square.
///
/// # References
///
/// Demeterfi, Derman, Kamal and Zou (1999), "A guide to volatility and variance swaps".
/// QuantLib's counterpart is `ReplicatingVarianceSwapEngine`, which sums over strikes that
/// you give it.
///
/// # Example
///
/// See [`VarianceSwap`].
#[derive(Debug, Clone, Copy, Default)]
pub struct VarianceSwapEngine;

impl PricingEngine<VarianceSwap> for VarianceSwapEngine {
    type Output = OptionValue;

    fn price(&self, swap: &VarianceSwap, market: &Market) -> Result<OptionValue> {
        path::price(swap, market)
    }
}
