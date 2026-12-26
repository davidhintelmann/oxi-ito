// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/indexes/ibor/estr.cpp
// Copyright (C) 2021 Magnus Mencke

use std::fmt;
use std::str::FromStr;

use oxi_ito_time::{Calendar, DayCount};

use crate::Error;

/// A published overnight interest rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum OvernightIndex {
    /// The euro short-term rate, €STR.
    Estr,
}

impl OvernightIndex {
    /// Name used for its curve and fixings in a [`Market`](crate::Market).
    pub fn name(self) -> &'static str {
        match self {
            Self::Estr => "ESTR",
        }
    }

    /// Calendar on which the rate is published.
    pub fn calendar(self) -> Calendar {
        match self {
            Self::Estr => Calendar::Target,
        }
    }

    /// Day count used to accrue the rate.
    pub fn day_count(self) -> DayCount {
        match self {
            Self::Estr => DayCount::Actual360,
        }
    }

    /// Business days from trade date to the usual swap start.
    pub fn spot_days(self) -> i32 {
        match self {
            Self::Estr => 2,
        }
    }
}

impl fmt::Display for OvernightIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for OvernightIndex {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        match text.to_ascii_uppercase().as_str() {
            "ESTR" => Ok(Self::Estr),
            _ => Err(Error::Unsupported(format!(
                "unknown overnight index {text:?}; supported: ESTR"
            ))),
        }
    }
}
