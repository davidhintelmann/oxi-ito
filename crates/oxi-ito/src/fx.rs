// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation. Dates follow the market rules in I. J. Clark,
// "Foreign Exchange Option Pricing" (2010), chapter 1, as summarised at
// https://en.wikipedia.org/wiki/Foreign_exchange_date_conventions. Deltas follow
// D. Reiswich and U. Wystup, "FX volatility smile construction" (2009), sections
// 1.3 and 1.4: https://hdl.handle.net/10419/40186

use oxi_ito_math::{exp, ln};
use std::fmt;
use std::str::FromStr;

use oxi_ito_math::{Real, brent, inverse_normal_cdf, normal_cdf, normal_density};
use oxi_ito_time::{Calendar, Convention, Date, Tenor, TimeUnit};

use crate::{Currency, Error, OptionKind, Result};

/// Two currencies in the order in which the market quotes them, such as EURUSD:
/// the price of one unit of the base currency (EUR) in the quote currency (USD).
///
/// ```
/// use oxi_ito::{Currency, Date, FxPair};
///
/// let pair: FxPair = "EURUSD".parse()?;
/// assert_eq!(pair.premium_currency(), Currency::Usd);
/// let today = Date::new(2026, 3, 16)?;
/// assert_eq!(pair.spot_date(today)?, Date::new(2026, 3, 18)?);
/// assert_eq!(pair.expiry_date(today, "1M".parse()?)?, Date::new(2026, 4, 16)?);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FxPair {
    base: Currency,
    quote: Currency,
}

/// Position of the currency when choosing which one is the base.
fn quoting_rank(currency: Currency) -> u32 {
    match currency {
        Currency::Eur => 0,
        Currency::Gbp => 1,
        Currency::Usd => 2,
        Currency::Cad => 3,
        Currency::Chf => 4,
        Currency::Jpy => 5,
    }
}

/// Position of the currency when choosing which one premiums are paid in.
fn premium_rank(currency: Currency) -> u32 {
    match currency {
        Currency::Usd => 0,
        Currency::Eur => 1,
        Currency::Gbp => 2,
        Currency::Cad => 3,
        Currency::Chf => 4,
        Currency::Jpy => 5,
    }
}

/// Days on which payments in a currency settle.
fn payments(currency: Currency) -> Calendar {
    match currency {
        Currency::Eur => Calendar::Target,
        Currency::Usd => Calendar::UsFederalReserve,
        Currency::Gbp => Calendar::Uk,
        Currency::Jpy => Calendar::Japan,
        Currency::Chf => Calendar::Switzerland,
        Currency::Cad => Calendar::CanadaSettlement,
    }
}

impl FxPair {
    /// A pair in the market's own order. The reverse order is an error.
    pub fn new(base: Currency, quote: Currency) -> Result<Self> {
        if base == quote {
            return Err(Error::invalid(format!("{base}{quote} is not a pair")));
        }
        if quoting_rank(base) > quoting_rank(quote) {
            return Err(Error::invalid(format!(
                "the market quotes {quote}{base}, not {base}{quote}"
            )));
        }
        Ok(Self { base, quote })
    }

    /// The currency that is bought and sold.
    pub fn base(self) -> Currency {
        self.base
    }

    /// The currency in which it is priced.
    pub fn quote(self) -> Currency {
        self.quote
    }

    /// The currency in which option premiums are usually paid.
    ///
    /// USD comes first, then EUR, GBP, CAD, CHF and JPY.
    pub fn premium_currency(self) -> Currency {
        if premium_rank(self.base) < premium_rank(self.quote) {
            self.base
        } else {
            self.quote
        }
    }

    /// Days on which both currencies settle, and US dollars too: the market does
    /// not use US holidays as spot dates even for pairs without the dollar.
    pub fn settlement_calendar(self) -> Calendar {
        Calendar::joint(&[
            payments(self.base),
            payments(self.quote),
            Calendar::UsFederalReserve,
        ])
    }

    /// Day on which currencies bought on `trade_date` are exchanged.
    ///
    /// Two business days later, or one for USDCAD. A US holiday on the day in
    /// between does not count, but one on the spot date itself moves it.
    pub fn spot_date(self, trade_date: Date) -> Result<Date> {
        let near = self.base == Currency::Usd && self.quote == Currency::Cad;
        let mut spot = trade_date;
        if near {
            spot = trade_date.add_days(1)?;
        } else {
            for currency in [self.base, self.quote] {
                if currency != Currency::Usd {
                    spot = spot.max(payments(currency).add_business_days(trade_date, 2)?);
                }
            }
        }
        Ok(self
            .settlement_calendar()
            .adjust(spot, Convention::Following)?)
    }

    /// Expiry date of an option quoted for a tenor, such as `1W` or `3M`.
    ///
    /// Days and weeks count from the trade date. Months and years count from the
    /// spot date to the delivery date, and the option expires on the last day
    /// whose spot date is not after it. An option can expire on a holiday, but
    /// not on a weekend or on 1 January.
    pub fn expiry_date(self, trade_date: Date, tenor: Tenor) -> Result<Date> {
        if tenor.count() <= 0 {
            return Err(Error::invalid(format!(
                "an option cannot expire after {tenor}"
            )));
        }
        let open = |d: Date| d.weekday() < 5 && !matches!(d.ymd(), (_, 1, 1));
        if matches!(tenor.unit(), TimeUnit::Days | TimeUnit::Weeks) {
            let mut expiry = trade_date.add_tenor(tenor)?;
            while !open(expiry) {
                expiry = expiry.add_days(1)?;
            }
            return Ok(expiry);
        }
        let spot = self.spot_date(trade_date)?;
        let delivery =
            self.settlement_calendar()
                .advance(spot, tenor, Convention::ModifiedFollowing, true)?;
        let mut expiry = delivery.add_days(-1)?;
        while !open(expiry) || self.spot_date(expiry)? > delivery {
            expiry = expiry.add_days(-1)?;
        }
        Ok(expiry)
    }

    /// The delta in which the market quotes volatilities for an expiry.
    ///
    /// Spot deltas up to one year and forward deltas after that. They are
    /// adjusted for the premium if it is paid in the base currency.
    pub fn delta_convention(self, trade_date: Date, expiry: Date) -> Result<DeltaConvention> {
        let adjusted = self.premium_currency() == self.base;
        let one_year = self.expiry_date(trade_date, Tenor::new(1, TimeUnit::Years))?;
        Ok(match (expiry <= one_year, adjusted) {
            (true, false) => DeltaConvention::Spot,
            (true, true) => DeltaConvention::SpotPremiumAdjusted,
            (false, false) => DeltaConvention::Forward,
            (false, true) => DeltaConvention::ForwardPremiumAdjusted,
        })
    }
}

impl fmt::Display for FxPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.base, self.quote)
    }
}

impl FromStr for FxPair {
    type Err = Error;

    /// Reads six letters, such as `EURUSD`.
    fn from_str(text: &str) -> Result<Self> {
        match (text.get(..3), text.get(3..)) {
            (Some(base), Some(quote)) if quote.len() == 3 => {
                Self::new(base.parse()?, quote.parse()?)
            }
            _ => Err(Error::invalid(format!(
                "a currency pair is written like EURUSD, not {text:?}"
            ))),
        }
    }
}

/// How the hedge of an option is measured when quoting volatility.
///
/// With $F$ the forward, $P_b$ the base currency's discount factor from the spot
/// date to delivery, and $\phi$ 1 for calls and -1 for puts:
///
/// | Convention | Delta |
/// |---|---|
/// | `Spot` | $\phi P_b \Phi(\phi d_1)$ |
/// | `Forward` | $\phi \Phi(\phi d_1)$ |
/// | `SpotPremiumAdjusted` | $\phi P_b \frac{K}{F} \Phi(\phi d_2)$ |
/// | `ForwardPremiumAdjusted` | $\phi \frac{K}{F} \Phi(\phi d_2)$ |
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeltaConvention {
    /// Hedge with a spot trade.
    Spot,
    /// Hedge with a forward.
    Forward,
    /// Hedge with a spot trade, less a premium received in the base currency.
    SpotPremiumAdjusted,
    /// Hedge with a forward, less a premium received in the base currency.
    ForwardPremiumAdjusted,
}

impl DeltaConvention {
    const NAMES: [(Self, &str); 4] = [
        (Self::Spot, "spot"),
        (Self::Forward, "forward"),
        (Self::SpotPremiumAdjusted, "spot_premium_adjusted"),
        (Self::ForwardPremiumAdjusted, "forward_premium_adjusted"),
    ];

    pub(crate) fn is_spot(self) -> bool {
        matches!(self, Self::Spot | Self::SpotPremiumAdjusted)
    }

    pub(crate) fn is_adjusted(self) -> bool {
        matches!(
            self,
            Self::SpotPremiumAdjusted | Self::ForwardPremiumAdjusted
        )
    }

    /// Delta at a strike `forward * exp(x)`, for a standard deviation above zero
    /// and the base currency's discount factor from spot to delivery.
    pub(crate) fn delta<T: Real>(self, kind: OptionKind, x: T, deviation: T, kept: T) -> T {
        let sign = kind.sign();
        let scale = if self.is_spot() { kept } else { T::from(1.0) };
        let middle = -x / deviation;
        let share = if self.is_adjusted() {
            x.exp() * ((middle - deviation * 0.5) * sign).normal_cdf()
        } else {
            ((middle + deviation * 0.5) * sign).normal_cdf()
        };
        share * scale * sign
    }

    /// The `x` whose strike `forward * exp(x)` has a delta of the given size.
    ///
    /// Premium-adjusted deltas of calls first rise with the strike and then
    /// fall. As in the market, the strike is taken from where they fall.
    pub(crate) fn strike<T: Real>(
        self,
        kind: OptionKind,
        size: f64,
        deviation: T,
        kept: T,
    ) -> Result<T> {
        let (s, scale) = (
            deviation.value(),
            if self.is_spot() { kept.value() } else { 1.0 },
        );
        let sign = kind.sign();
        let target = size / scale;
        let none = || {
            Error::invalid(format!(
                "no strike gives a {kind} a delta of {size} with this convention"
            ))
        };
        if !(target > 0.0 && target < 1.0 && s > 0.0) {
            return Err(none());
        }
        let plain = -sign * inverse_normal_cdf(target) * s + 0.5 * s * s;
        let x = if self.is_adjusted() {
            let share = |x: f64| exp(x) * normal_cdf(sign * (-x / s - 0.5 * s));
            let low = match kind {
                OptionKind::Put => ln(target),
                OptionKind::Call => {
                    let slope = |d: f64| Ok::<_, Error>(s * normal_cdf(d) - normal_density(d));
                    let top = brent(slope, -s, 40.0, 1e-15).map_err(|_| none())?;
                    -s * (top + 0.5 * s)
                }
            };
            let gap = |x: f64| Ok::<_, Error>(share(x) - target);
            brent(gap, low.min(plain), plain, 1e-15).map_err(|_| none())?
        } else {
            plain
        };
        // One Newton step removes the last rounding and carries derivatives.
        let (d1, d2) = (-x / s + 0.5 * s, -x / s - 0.5 * s);
        let slope = if self.is_adjusted() {
            exp(x) * (sign * normal_cdf(sign * d2) - normal_density(d2) / s)
        } else {
            -normal_density(d1) / s
        };
        let gap = self.delta(kind, x.into(), deviation, kept) - sign * size;
        Ok(-gap / (slope * scale) + x)
    }

    /// Logarithm of strike over forward at which a call and a put have opposite
    /// deltas.
    pub(crate) fn neutral<T: Real>(self, deviation: T) -> T {
        let half = deviation * deviation * 0.5;
        if self.is_adjusted() { -half } else { half }
    }
}

impl fmt::Display for DeltaConvention {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = Self::NAMES.iter().find(|n| n.0 == *self);
        f.write_str(name.map_or("", |n| n.1))
    }
}

impl FromStr for DeltaConvention {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let found = Self::NAMES.iter().find(|n| n.1 == text);
        found.map(|n| n.0).ok_or_else(|| {
            let names: Vec<&str> = Self::NAMES.iter().map(|n| n.1).collect();
            Error::invalid(format!(
                "unknown delta convention {text:?}; use one of {}",
                names.join(", ")
            ))
        })
    }
}
