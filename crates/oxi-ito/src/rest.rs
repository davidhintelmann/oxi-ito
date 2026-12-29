// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. The split of the price follows H. Buehler, "Volatility and
// dividends II: consistent cash dividends".

//! A price with cash dividends, split into their known value and the rest.
//!
//! The value today of dividends still to come is certain, and falls by each dividend on
//! its date. The rest of the price has no jumps. Volatilities quoted for the price are
//! turned into those of the rest, which can be joined over time.

use oxi_ito_math::Real;
use oxi_ito_time::Date;

use crate::black::{black, black_volatility, slopes};
use crate::{Error, Market, OptionKind, Result};

/// Values below this share of the forward do not determine a volatility.
const FAINT: f64 = 1e-13;

/// Total variance of the rest of the price over its own forward, `risky`, at which an
/// option is worth what it is worth at a total variance of the whole price. `floor` is the
/// known part. There is none if the option is worth too little or its strike is
/// below the known part.
pub(crate) fn rest_variance<T: Real>(risky: T, floor: T, strike: T, variance: T) -> Option<T> {
    if floor.value() == 0.0 {
        return Some(variance);
    }
    let own = (strike - floor) / risky;
    if own.value() <= 0.0 || variance.value() <= 0.0 {
        return None;
    }
    let kind = if own.value() > 1.0 {
        OptionKind::Call
    } else {
        OptionKind::Put
    };
    let one = T::from(1.0);
    let whole = (risky + floor) / strike;
    let price = strike * black(kind, whole, 1.0, variance.sqrt(), one) / risky;
    if price.value() < FAINT {
        return None;
    }
    let found = black_volatility(kind, price.value(), 1.0, own.value(), 1.0, 1.0).ok()?;
    // One more step of Newton's method carries the derivatives.
    let slope = slopes(kind, 1.0, own.value(), found, 1.0).deviation;
    let missing = price - own * black(kind, one / own, 1.0, found.into(), one);
    let deviation = missing / slope + found;
    Some(deviation * deviation)
}

impl Market {
    /// The forward price for an expiry, as the rest and the known part. Dividends count
    /// up to `last`.
    pub(crate) fn split(&self, underlying: &str, expiry: Date, last: Date) -> Result<(f64, f64)> {
        let found = self.underlying(underlying)?;
        let mut paid = found
            .cash_dividends_between(self.as_of(), last.max(expiry))
            .peekable();
        if paid.peek().is_none() {
            return Ok((self.option_forward(underlying, expiry)?, 0.0));
        }
        let growth = |date| -> Result<f64> {
            let discount = found.discount_from_spot(self, found.discount_curve(), date)?;
            Ok(found.dividend_discount(self, date)? / discount)
        };
        let whole = growth(expiry)?;
        let (mut risky, mut floor) = (found.spot() * whole, 0.0);
        for (date, amount) in paid {
            let value = amount * whole / growth(date)?;
            risky -= value;
            if date > expiry {
                floor += value;
            }
        }
        if risky <= 0.0 {
            return Err(too_much(underlying));
        }
        Ok((risky, floor))
    }
}

pub(crate) fn too_much(underlying: &str) -> Error {
    Error::invalid(format!(
        "the cash dividends of {underlying:?} are worth more than its price"
    ))
}
