// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! The step from a formula to a value with its sensitivities, for contracts that depend
//! on several dates or strikes: averages and variance.

use std::sync::OnceLock;

use oxi_ito_math::{Dual, Real, exp, gauss_legendre, ln, ln_1p};
use oxi_ito_time::Date;

use crate::bootstrap::WIDTH;
use crate::contract::Contract;
use crate::curve::View;
use crate::engine::gradient;
use crate::finite_difference::no_quotes;
use crate::heston::{self, expected_variance};
use crate::underlying::Dividends;
use crate::{Error, Market, OptionValue, Result, Underlying};

/// The forward to a date and the total variance up to it at a strike, and how much an
/// undiscounted value moves with them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Point {
    pub(crate) date: Date,
    pub(crate) strike: f64,
    /// Derivative with respect to the logarithm of the growth up to the date. Without cash
    /// dividends, that is the one with respect to the forward, times the forward.
    pub(crate) carry: f64,
    /// Derivative with respect to the total variance.
    pub(crate) variance: f64,
    /// Volatility at the strike.
    pub(crate) volatility: f64,
}

/// An undiscounted value for one unit and its derivatives.
#[derive(Debug, Clone, Default)]
pub(crate) struct Outlook {
    pub(crate) value: f64,
    /// Derivative with respect to the spot price at constant forwards, times the spot
    /// price.
    pub(crate) spot: f64,
    /// Second derivative with respect to the spot price, times its square.
    pub(crate) curvature: f64,
    /// Vega and theta that do not come from points.
    pub(crate) vega: f64,
    pub(crate) theta: f64,
    pub(crate) points: Vec<Point>,
    /// Derivatives with respect to the variance that a model expects up to some dates.
    pub(crate) expected: Vec<(Date, f64)>,
    /// What cash dividends add under a model.
    pub(crate) falls: Vec<Fall>,
}

/// How a cash dividend changes a variance, under a model of the price after it.
///
/// With $L$ for the logarithm of the price after the dividend over that before it, this is
/// `line * L + square * L * L`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Fall {
    pub(crate) date: Date,
    /// Of the price after the dividend.
    pub(crate) forward: f64,
    pub(crate) amount: f64,
    pub(crate) line: f64,
    pub(crate) square: f64,
    /// Factor for the result.
    pub(crate) scale: f64,
}

impl Fall {
    /// The function at a price after the dividend, and its first three derivatives by the
    /// logarithm of that price.
    fn slopes(&self, price: f64) -> [f64; 4] {
        let share = self.amount / (price + self.amount);
        let fall = ln_1p(-share);
        let first = self.line + 2.0 * self.square * fall;
        let (left, twice) = (share * (1.0 - share), 2.0 * self.square * share);
        [
            (self.line + self.square * fall) * fall,
            first * share,
            twice * share - first * left,
            first * left * (1.0 - 2.0 * share) - 3.0 * twice * left,
        ]
    }

    /// Averages of the function and of its first two derivatives.
    ///
    /// The average of a function is its value at the forward, and its slope times the
    /// probability of getting further, at all prices.
    pub(crate) fn averages<T: Real>(&self, quotes: &[T], years: T) -> Result<[T; 3]> {
        static RULE: OnceLock<Vec<(f64, f64)>> = OnceLock::new();
        const PANELS: usize = 200;
        let rule = RULE.get_or_init(|| gauss_legendre(8));
        let [value, first, second, _] = self.slopes(self.forward);
        let mut total = [value, first, second].map(T::from);
        let width = 0.75 * expected_variance(quotes, years).value().max(0.0).sqrt();
        for side in [1.0, -1.0].into_iter().filter(|_| width > 0.0) {
            for panel in 0..PANELS {
                let mut added = 0.0_f64;
                for &(x, weight) in rule {
                    let place = side * width * (panel as f64 + 0.5 * (1.0 + x));
                    let law = heston::law(quotes, years, T::from(place))?;
                    let chance = law.slope * (-side * exp(-place));
                    let [_, a, b, c] = self.slopes(self.forward * exp(place));
                    let share = side * 0.5 * width * weight;
                    for (sum, slope) in total.iter_mut().zip([a, b, c]) {
                        *sum += chance * (share * slope);
                    }
                    added += chance.value().abs() * width * weight;
                }
                if panel > 3 && added < 1e-13 {
                    break;
                }
            }
        }
        Ok(total)
    }
}

/// A forward and the cash dividends that lower it.
pub(crate) struct Forward {
    pub(crate) value: f64,
    /// Relative change of the forward for one of the spot price.
    pub(crate) lever: f64,
    /// Ex-dates, with the relative change of the forward for one in the growth up to them.
    pub(crate) paid: Vec<(Date, f64)>,
}

impl Forward {
    pub(crate) fn new(market: &Market, name: &str, date: Date) -> Result<Self> {
        let value = market.option_forward(name, date)?;
        let underlying = market.underlying(name)?;
        let paid: Vec<_> = underlying
            .cash_dividends_between(market.as_of(), date)
            .collect();
        if paid.is_empty() {
            return Ok(Self {
                value,
                lever: 1.0,
                paid: Vec::new(),
            });
        }
        let growth = |date| growth(market, underlying, date);
        let whole = growth(date)?;
        let mut shares = Vec::with_capacity(paid.len());
        for (date, amount) in paid {
            shares.push((date, amount * whole / (growth(date)? * value)));
        }
        Ok(Self {
            value,
            lever: underlying.spot() * whole / value,
            paid: shares,
        })
    }

    /// Adds points for what the dividends make of a derivative with respect to the
    /// forward, times the forward. That on its own date is left to the caller.
    pub(crate) fn pass_on(&self, carry: f64, points: &mut Vec<Point>) {
        let one = |&(date, share): &(Date, f64)| Point::growth(date, carry * share);
        points.extend(self.paid.iter().map(one));
    }
}

/// Growth of the price from the spot date to the settlement of an expiry, without cash
/// dividends.
pub(crate) fn growth(market: &Market, underlying: &Underlying, expiry: Date) -> Result<f64> {
    let date = underlying.settlement(expiry)?;
    let discount = underlying.discount_from_spot(market, underlying.discount_curve(), date)?;
    Ok(underlying.dividend_discount(market, date)? / discount)
}

impl Point {
    /// A point that only depends on the growth up to a date.
    pub(crate) fn growth(date: Date, carry: f64) -> Self {
        Self {
            date,
            strike: 0.0,
            carry,
            variance: 0.0,
            volatility: 0.0,
        }
    }
}

/// A contract that depends on several dates or strikes.
pub(crate) trait Path {
    fn contract(&self) -> &Contract;

    /// Called with a market whose date is no later than expiry.
    fn outlook(&self, market: &Market) -> Result<Outlook>;
}

/// Everything the functions below need, or nothing after expiry.
struct Set<'a> {
    outlook: Outlook,
    underlying: &'a Underlying,
    /// Day on which the contract is settled.
    end: Date,
    /// Quantity times the discount factor to that day.
    scale: f64,
}

fn prepare<'a>(path: &impl Path, market: &'a Market) -> Result<Option<Set<'a>>> {
    let contract = path.contract();
    let underlying = market.underlying(&contract.underlying)?;
    if contract.expiry < market.as_of() {
        return Ok(None);
    }
    let end = underlying.settlement(contract.expiry)?;
    let discount = market.curve(contract.curve_name(market, underlying)?)?;
    Ok(Some(Set {
        outlook: path.outlook(market)?,
        underlying,
        end,
        scale: contract.quantity * discount.discount(end)?,
    }))
}

pub(crate) fn npv(path: &impl Path, market: &Market) -> Result<f64> {
    let set = prepare(path, market)?;
    Ok(set.map_or(0.0, |set| set.scale * set.outlook.value))
}

/// What points add to sensitivities.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Moves {
    pub(crate) carry: f64,
    pub(crate) vega: f64,
    pub(crate) theta: f64,
    pub(crate) rho: f64,
    pub(crate) dividend_rho: f64,
}

impl Moves {
    pub(crate) fn new(market: &Market, name: &str, points: &[Point]) -> Result<Self> {
        let underlying = market.underlying(name)?;
        let growth = underlying.discount_curve();
        let (as_of, start) = (market.as_of(), underlying.spot_date(market)?);
        let mut sum = Self::default();
        // Points often share a date.
        let mut last: Option<(Date, [f64; 4])> = None;
        for p in points {
            sum.carry += p.carry;
            if p.date <= as_of {
                continue;
            }
            let shared = match last {
                Some((date, found)) if date == p.date => found,
                _ => {
                    let settled = underlying.settlement(p.date)?;
                    let grown = underlying.discount_from_spot(market, growth, settled)?;
                    let carry = ln(underlying.dividend_discount(market, settled)? / grown);
                    // Rates apply up to delivery and volatility up to the date.
                    let share = days(as_of, p.date) / days(start, settled).max(1.0);
                    let years = market.volatility_years(name, p.date);
                    [
                        if years > 0.0 {
                            carry * share / years
                        } else {
                            0.0
                        },
                        underlying.years_from_spot(market, growth, settled)?,
                        underlying.dividend_years(market, settled)?,
                        years,
                    ]
                }
            };
            last = Some((p.date, shared));
            let [drift, growth_years, dividend_years, years] = shared;
            let square = p.volatility * p.volatility;
            sum.theta -= p.carry * drift + p.variance * square;
            sum.vega += p.variance * 2.0 * p.volatility * years;
            sum.rho += p.carry * growth_years;
            sum.dividend_rho -= p.carry * dividend_years;
        }
        Ok(sum)
    }
}

/// Days from one date to another.
fn days(from: Date, to: Date) -> f64 {
    f64::from(to.unix_days() - from.unix_days())
}

pub(crate) fn price(path: &impl Path, market: &Market) -> Result<OptionValue> {
    let Some(set) = prepare(path, market)? else {
        return Ok(OptionValue::default());
    };
    let (contract, underlying, scale) = (path.contract(), set.underlying, set.scale);
    let (name, as_of) = (&contract.underlying, market.as_of());
    let start = underlying.spot_date(market)?;
    let Outlook {
        value,
        spot: direct,
        curvature,
        mut vega,
        mut theta,
        points,
        expected,
        falls,
    } = set.outlook;
    let moves = Moves::new(market, name, &points)?;
    let delta = direct + moves.carry;
    theta += moves.theta;
    vega += moves.vega;
    if !expected.is_empty() {
        let quotes = market.volatility_surface(name)?.values();
        let quotes = heston::shift(quotes, Dual::<2>::variable(0.0, 0));
        for (date, scale) in expected {
            let years = Dual::variable(market.volatility_years(name, date), 1);
            let [shift, aging] = (expected_variance(&quotes, years) * scale).slopes();
            vega += shift;
            theta -= aging;
        }
        for fall in falls {
            let years = Dual::variable(market.volatility_years(name, fall.date), 1);
            let [value, ..] = fall.averages(&quotes, years)?;
            let [shift, aging] = (value * fall.scale).slopes();
            vega += shift;
            theta -= aging;
        }
    }
    let curve = market.curve(contract.curve_name(market, underlying)?)?;
    let years = market.volatility_years(name, contract.expiry);
    if years > 0.0 {
        let whole = curve.discount(set.end)? / curve.discount(start)?;
        let share = days(as_of, contract.expiry) / days(start, set.end).max(1.0);
        theta -= value * ln(whole) * share / years;
    }
    let spot = underlying.spot();
    Ok(OptionValue {
        npv: scale * value,
        delta: scale * delta / spot,
        gamma: scale * curvature / (spot * spot),
        vega: scale * vega,
        theta: scale * theta,
        rho: scale * (moves.rho - value * curve.time(set.end)),
        dividend_rho: scale * moves.dividend_rho,
    })
}

pub(crate) fn quote_sensitivities(
    path: &impl Path,
    market: &Market,
    curve: &str,
) -> Result<Vec<f64>> {
    let Some(set) = prepare(path, market)? else {
        return Ok(vec![0.0; market.quote_count(curve)?]);
    };
    let (contract, underlying) = (path.contract(), set.underlying);
    let name = &contract.underlying;
    // Contracts whose outcome is certain need no volatility.
    let surface = market.volatility_surface(name).ok();
    let moving = surface.filter(|s| s.follows_forward());
    let growth = underlying.discount_curve();
    let dividends = match underlying.dividends() {
        Dividends::Yield(_) => growth,
        Dividends::Curve(name) => name,
    };
    let names = [growth, dividends, contract.curve_name(market, underlying)?];
    let time = |i: usize, date: Date| Ok::<_, Error>(market.curve(names[i])?.time(date));
    let start = underlying.spot_date(market)?;
    let groups = by_date(&set.outlook.points);
    gradient(market, curve, names, |views| {
        let from_spot = |i: usize, date: Date| -> Result<Dual<WIDTH>> {
            let whole = View::discount(&views[i], time(i, date)?)?;
            Ok(match underlying.pair() {
                None => whole,
                Some(_) => whole / View::discount(&views[i], time(i, start)?)?,
            })
        };
        let kept = |expiry: Date| {
            let date = underlying.settlement(expiry)?;
            match underlying.dividends() {
                Dividends::Yield(_) => underlying.dividend_discount(market, date).map(Dual::from),
                Dividends::Curve(_) => from_spot(1, date),
            }
        };
        // Only the slopes of the result count.
        let discount = View::discount(&views[2], time(2, set.end)?)?;
        let mut total = discount * (set.outlook.value / discount.value());
        for group in &groups {
            let date = group[0].date;
            let ratio = kept(date)? / from_spot(0, underlying.settlement(date)?)?;
            let carry: f64 = group.iter().map(|p| p.carry).sum();
            total += ratio * (carry / ratio.value());
            if let Some(surface) = moving
                && date > market.as_of()
            {
                let quotes: Vec<_> = surface.values().iter().map(|&q| Dual::from(q)).collect();
                let forward = || Ok(ratio * underlying.spot());
                total += weighted(market, name, group, &quotes, &forward, &kept)?;
            }
        }
        Ok(total * set.scale)
    })
}

pub(crate) fn volatility_sensitivities(path: &impl Path, market: &Market) -> Result<Vec<f64>> {
    let name = &path.contract().underlying;
    let surface = market.volatility_surface(name)?;
    if surface.is_custom() {
        return Err(no_quotes(name));
    }
    let values = surface.values();
    let mut result = Vec::with_capacity(values.len() + WIDTH);
    if let Some(set) = prepare(path, market)? {
        let groups = by_date(&set.outlook.points);
        let kept = |expiry: Date| -> Result<Dual<WIDTH>> {
            let date = set.underlying.settlement(expiry)?;
            Ok(set.underlying.dividend_discount(market, date)?.into())
        };
        for first in (0..values.len()).step_by(WIDTH) {
            let lift = |(i, &q): (usize, &f64)| match i.checked_sub(first) {
                Some(k) if k < WIDTH => Dual::variable(q, k),
                _ => Dual::from(q),
            };
            let quotes: Vec<_> = values.iter().enumerate().map(lift).collect();
            let mut total = Dual::from(0.0);
            for group in groups.iter().filter(|g| g[0].date > market.as_of()) {
                let forward = || Ok(market.option_forward(name, group[0].date)?.into());
                total += weighted(market, name, group, &quotes, &forward, &kept)?;
            }
            for &(date, scale) in &set.outlook.expected {
                let years = market.volatility_years(name, date).into();
                total += expected_variance(&quotes, years) * scale;
            }
            for fall in &set.outlook.falls {
                let years = market.volatility_years(name, fall.date).into();
                let [value, ..] = fall.averages(&quotes, years)?;
                total += value * fall.scale;
            }
            result.extend((total * set.scale).slopes());
        }
    }
    result.resize(values.len(), 0.0);
    Ok(result)
}

/// Neighbours that share a date.
fn by_date(points: &[Point]) -> Vec<&[Point]> {
    points.chunk_by(|a, b| a.date == b.date).collect()
}

/// Volatilities at points of one date, each times the derivative with respect to it.
fn weighted<T: Real>(
    market: &Market,
    name: &str,
    points: &[Point],
    quotes: &[T],
    forward: &dyn Fn() -> Result<T>,
    kept: &dyn Fn(Date) -> Result<T>,
) -> Result<T> {
    let date = points[0].date;
    let years = market.volatility_years(name, date);
    let slice = market.volatility_slice(name, date, quotes, true, forward, kept)?;
    let mut total = T::from(0.0);
    for p in points.iter().filter(|p| p.variance != 0.0) {
        total += slice.at(p.strike)? * (p.variance * 2.0 * p.volatility * years);
    }
    Ok(total)
}

/// The methods of a contract that is a [`Path`].
macro_rules! path_methods {
    ($name:ident, grid, $engine:literal) => {
        crate::contract::contract_terms!($name);
        crate::contract::option_values!(
            $name,
            grid,
            |x: &$name, market: &Market| crate::path::price(x, market),
            |x: &$name, market: &Market| crate::path::npv(x, market),
            |x: &$name, market: &Market, curve: &str| {
                crate::path::quote_sensitivities(x, market, curve)
            },
            |x: &$name, market: &Market| crate::path::volatility_sensitivities(x, market),
            $engine
        );
    };
    ($name:ident, $engine:literal) => {
        crate::contract::common_terms!($name);
        crate::contract::values!(
            $name,
            |x: &$name, market: &Market| crate::path::price(x, market),
            |x: &$name, market: &Market| crate::path::npv(x, market),
            |x: &$name, market: &Market, curve: &str| {
                crate::path::quote_sensitivities(x, market, curve)
            },
            |x: &$name, market: &Market| crate::path::volatility_sensitivities(x, market),
            $engine
        );
    };
}

pub(crate) use path_methods;
