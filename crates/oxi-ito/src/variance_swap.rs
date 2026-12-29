// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation of the replication in K. Demeterfi, E. Derman, M. Kamal and
// J. Zou, "A guide to volatility and variance swaps" (1999), with an integral over all
// strikes instead of a sum over given ones.

use std::sync::OnceLock;

use oxi_ito_math::gauss_legendre;
use oxi_ito_time::Date;

use crate::average::black_slopes;
use crate::contract::{Contract, check_level};
use crate::error::finite;
use crate::path::{self, Outlook, Path, Point, path_methods};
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
}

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
        })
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

    /// Squared returns so far, with their number and the last price that is known.
    fn realised(&self, market: &Market) -> Result<(f64, usize, Option<f64>)> {
        let mut last: Option<f64> = None;
        let (mut total, mut count) = (0.0, 0);
        for &date in self.dates.iter().take_while(|&&d| d <= market.as_of()) {
            let Some(price) = market.past_price(&self.contract.underlying, date)? else {
                break;
            };
            if let Some(before) = last {
                total += (price / before).ln().powi(2);
                count += 1;
            }
            last = Some(price);
        }
        Ok((total, count, last))
    }

    /// Volatility of the returns between past prices, or `None` before there are any.
    pub fn realised_volatility(&self, market: &Market) -> Result<Option<f64>> {
        let (total, count, _) = self.realised(market)?;
        Ok((count > 0).then(|| (total * self.annual_days / count as f64).sqrt()))
    }

    /// The strike at which the swap is worth nothing, given the prices so far.
    pub fn fair_strike(&self, market: &Market) -> Result<f64> {
        let expiry = self.contract.expiry;
        if expiry < market.as_of() {
            return Err(Error::OutOfRange(format!("the swap expired on {expiry}")));
        }
        let underlying = market.underlying(&self.contract.underlying)?;
        self.contract.refuse_cash(market, underlying)?;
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
        let scale = self.annual_days / (self.dates.len() - 1) as f64;
        let mut result = Outlook {
            value: realised * scale - self.strike * self.strike,
            ..Outlook::default()
        };
        if count + 1 == self.dates.len() {
            return Ok(result);
        }
        let name = &self.contract.underlying;
        if let Some(last) = last {
            // The return that has begun.
            let started = (market.underlying(name)?.spot() / last).ln();
            result.value += scale * started * started;
            result.spot += scale * 2.0 * started;
            result.curvature += scale * 2.0 * (1.0 - started);
        }
        let as_of = market.as_of();
        for (date, sign) in [(self.contract.expiry, scale), (self.dates[0], -scale)] {
            if date > as_of {
                expected_variance(market, name, date, sign, &mut result)?;
            }
        }
        Ok(result)
    }
}

/// Points in each panel of the integral.
const POINTS: usize = 8;

/// Adds `scale` times the variance expected up to a date, which is worth options at all
/// strikes, each over the square of its strike.
fn expected_variance(
    market: &Market,
    name: &str,
    date: Date,
    scale: f64,
    result: &mut Outlook,
) -> Result<()> {
    static RULE: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
    let rule = RULE.get_or_init(|| gauss_legendre(POINTS));
    let quotes = market.volatility_surface(name)?.values();
    let forward = market.option_forward(name, date)?;
    let kept = market.kept(name);
    let slice = market.volatility_slice(name, date, quotes, false, &|| Ok(forward), &kept)?;
    let years = market.volatility_years(name, date);
    let width = 0.75 * slice.at(forward)? * years.sqrt();
    if width <= 0.0 {
        return Ok(());
    }
    let mut bends = slice.bends();
    bends.iter_mut().for_each(|k| *k = (*k / forward).ln());
    let (mut variance, mut curvature) = (0.0, -2.0);
    for side in [1.0, -1.0] {
        // Panels run from the forward outwards and end wherever the smile bends.
        let mut stops: Vec<f64> = bends.iter().map(|k| k * side).collect();
        stops.sort_by(f64::total_cmp);
        let mut stops = stops.into_iter().filter(|&k| k > 1e-9).peekable();
        let mut from = 0.0;
        let mut panels = 0;
        loop {
            let mut to = from + width;
            if let Some(stop) = stops.next_if(|&k| k < to) {
                to = stop;
            }
            let half = 0.5 * (to - from);
            let mut added = 0.0;
            for &(x, weight) in rule {
                let strike = forward * (side * (from + half * (1.0 + x))).exp();
                let volatility = slice.at(strike)?;
                let share = 2.0 * half * weight / strike;
                let [value, delta, vega, gamma] =
                    black_slopes(side, forward, strike, volatility * volatility * years);
                added += share * value;
                curvature += share * gamma * forward * forward;
                result.points.push(Point {
                    date,
                    strike,
                    carry: scale * share * delta * forward,
                    variance: scale * share * vega,
                    volatility,
                });
            }
            variance += added;
            from = to;
            panels += 1;
            if from > 4.0 * width && added <= 1e-13 * variance {
                break;
            }
            if panels == 400 {
                return Err(Error::NoConvergence(format!(
                    "volatilities of {name:?} for {date} rise so much away from the forward \
                     that the expected variance has no limit"
                )));
            }
        }
    }
    result.value += scale * variance;
    result.curvature += scale * curvature;
    Ok(())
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
/// - Prices do not jump. A crash realises more variance than the options pay for.
/// - The squares of expected returns are left out. They matter little for daily prices, but
///   add up for monthly ones.
/// - The far wings of the smile count. They come from the way
///   [`Volatility`](crate::Volatility) continues beyond its last quotes.
/// - There is no cap on the variance, though swaps on single shares often have one.
/// - Cash dividends before expiry are not supported.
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
