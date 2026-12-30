// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! How the forward and one volatility of an underlying move with quotes.

use oxi_ito_math::{Dual, Real};
use oxi_ito_time::Date;

use crate::bootstrap::WIDTH;
use crate::curve::View;
use crate::engine::gradient;
use crate::finite_difference::no_quotes;
use crate::underlying::Dividends;
use crate::{Error, Market, Result};

/// Derivatives with respect to the quotes of a curve, given those with respect to the
/// logarithm of the forward and to the volatility at a strike, or at the forward.
pub(crate) fn follow_curve(
    market: &Market,
    name: &str,
    expiry: Date,
    strike: Option<f64>,
    (by_forward, by_volatility): (f64, f64),
    curve: &str,
) -> Result<Vec<f64>> {
    let underlying = market.underlying(name)?;
    let growth = underlying.discount_curve();
    let dividends = match underlying.dividends() {
        Dividends::Yield(_) => growth,
        Dividends::Curve(name) => name,
    };
    let names = [growth, dividends];
    let start = underlying.spot_date(market)?;
    let time = |i: usize, date: Date| Ok::<_, Error>(market.curve(names[i])?.time(date));
    // Contracts that expire today need no volatility.
    let quotes: Vec<Dual<WIDTH>> = if by_volatility == 0.0 {
        Vec::new()
    } else {
        let values = market.volatility_surface(name)?.values();
        values.iter().map(|&q| q.into()).collect()
    };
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
        let forward = || -> Result<Dual<WIDTH>> {
            let growth = |date: Date| {
                Ok::<_, Error>(kept(date)? / from_spot(0, underlying.settlement(date)?)?)
            };
            let whole = growth(expiry)?;
            let mut forward = whole * underlying.spot();
            for (paid, amount) in underlying.cash_dividends_between(market.as_of(), expiry) {
                forward = forward - whole / growth(paid)? * amount;
            }
            Ok(forward)
        };
        // Only the slopes of the result count.
        let mut total = Dual::from(0.0);
        if by_forward != 0.0 {
            total += forward()?.ln() * by_forward;
        }
        if by_volatility != 0.0 {
            total += market.volatility_in(name, expiry, strike, &quotes, true, &forward, &kept)?
                * by_volatility;
        }
        Ok(total)
    })
}

/// Derivatives with respect to the volatility quotes of an underlying, given that with
/// respect to its volatility at a strike, or at the forward.
pub(crate) fn follow_quotes(
    market: &Market,
    name: &str,
    expiry: Date,
    strike: Option<f64>,
    by_volatility: f64,
) -> Result<Vec<f64>> {
    let surface = market.volatility_surface(name)?;
    if surface.is_custom() {
        return Err(no_quotes(name));
    }
    let values = surface.values();
    if by_volatility == 0.0 {
        return Ok(vec![0.0; values.len()]);
    }
    let forward = || Ok(market.option_forward(name, expiry)?.into());
    let kept = |expiry: Date| Ok(market.kept(name)(expiry)?.into());
    let mut result = Vec::with_capacity(values.len() + WIDTH);
    for first in (0..values.len()).step_by(WIDTH) {
        let lift = |(i, &q): (usize, &f64)| match i.checked_sub(first) {
            Some(k) if k < WIDTH => Dual::variable(q, k),
            _ => Dual::from(q),
        };
        let quotes: Vec<Dual<WIDTH>> = values.iter().enumerate().map(lift).collect();
        let found = market.volatility_in(name, expiry, strike, &quotes, true, &forward, &kept)?;
        result.extend((found * by_volatility).slopes());
    }
    result.truncate(values.len());
    Ok(result)
}
