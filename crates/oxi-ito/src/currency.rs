// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from the ISO 4217 code list.

use std::fmt;
use std::str::FromStr;

use crate::Error;

/// A currency, written as its ISO 4217 code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Currency {
    /// Euro.
    Eur,
    /// United States dollar.
    Usd,
    /// Pound sterling.
    Gbp,
    /// Japanese yen.
    Jpy,
    /// Swiss franc.
    Chf,
    /// Canadian dollar.
    Cad,
}

impl Currency {
    const ALL: [Self; 6] = [
        Self::Eur,
        Self::Usd,
        Self::Gbp,
        Self::Jpy,
        Self::Chf,
        Self::Cad,
    ];

    /// Three-letter code.
    pub fn code(self) -> &'static str {
        match self {
            Self::Eur => "EUR",
            Self::Usd => "USD",
            Self::Gbp => "GBP",
            Self::Jpy => "JPY",
            Self::Chf => "CHF",
            Self::Cad => "CAD",
        }
    }

    /// Digits after the decimal point in an amount of money.
    pub fn decimals(self) -> u32 {
        match self {
            Self::Jpy => 0,
            _ => 2,
        }
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl FromStr for Currency {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let wanted = text.to_ascii_uppercase();
        let mut all = Self::ALL.into_iter();
        all.find(|c| c.code() == wanted)
            .ok_or_else(|| Error::Unsupported(format!("unknown currency {text:?}")))
    }
}
