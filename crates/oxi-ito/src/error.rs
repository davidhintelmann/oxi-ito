// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

use oxi_ito_time::{Date, DateError};

/// Anything that can go wrong while building a market or pricing.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// An argument is malformed or contradicts another.
    #[error("{0}")]
    InvalidInput(String),
    /// The market has no curve with this name.
    #[error("the market has no {0:?} curve")]
    MissingCurve(String),
    /// The curve or volatility has no quote with this label.
    #[error("{curve:?} has no {quote:?} quote")]
    MissingQuote {
        /// Name of the curve, or of the underlying whose volatility it is.
        curve: String,
        /// Quote label.
        quote: String,
    },
    /// A past fixing or price is needed but was not supplied.
    #[error("missing {index} fixing for {date}")]
    MissingFixing {
        /// Name of the index or underlying.
        index: String,
        /// Fixing date.
        date: Date,
    },
    /// The market has no underlying with this name.
    #[error("the market has no underlying {0:?}")]
    MissingUnderlying(String),
    /// The market has no volatility for this underlying.
    #[error("the market has no volatility for {0:?}")]
    MissingVolatility(String),
    /// The market has no correlation between these two underlyings.
    #[error("the market has no correlation between {first:?} and {second:?}")]
    MissingCorrelation {
        /// Name of one underlying.
        first: String,
        /// Name of the other.
        second: String,
    },
    /// No volatility gives this option price.
    #[error("{0}")]
    ImpossiblePrice(String),
    /// A date or time lies outside what a curve covers.
    #[error("{0}")]
    OutOfRange(String),
    /// A numerical method did not reach an answer.
    #[error("{0}")]
    NoConvergence(String),
    /// The combination asked for is not implemented.
    #[error("{0}")]
    Unsupported(String),
}

/// Shorthand for results in this crate.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// A number for this kind of error that will not change between versions.
    pub fn code(&self) -> i32 {
        match self {
            Self::InvalidInput(_) => 1,
            Self::MissingCurve(_) => 2,
            Self::MissingQuote { .. } => 3,
            Self::MissingFixing { .. } => 4,
            Self::OutOfRange(_) => 5,
            Self::NoConvergence(_) => 6,
            Self::Unsupported(_) => 7,
            Self::MissingUnderlying(_) => 8,
            Self::MissingVolatility(_) => 9,
            Self::ImpossiblePrice(_) => 10,
            Self::MissingCorrelation { .. } => 11,
        }
    }

    /// Says where a calculation failed, for errors that are only text.
    pub(crate) fn within(self, place: &str) -> Self {
        let add = |text: String| format!("{place}: {text}");
        match self {
            Self::InvalidInput(t) => Self::InvalidInput(add(t)),
            Self::ImpossiblePrice(t) => Self::ImpossiblePrice(add(t)),
            Self::OutOfRange(t) => Self::OutOfRange(add(t)),
            Self::NoConvergence(t) => Self::NoConvergence(add(t)),
            Self::Unsupported(t) => Self::Unsupported(add(t)),
            other => other,
        }
    }

    pub(crate) fn invalid(text: impl ToString) -> Self {
        Self::InvalidInput(text.to_string())
    }
}

impl From<DateError> for Error {
    fn from(e: DateError) -> Self {
        Self::invalid(e)
    }
}

/// Rejects NaN and infinities in user input.
pub(crate) fn finite(name: &str, x: f64) -> Result<f64> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err(Error::invalid(format!("{name} must be finite, got {x}")))
    }
}
