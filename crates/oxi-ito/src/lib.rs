// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

#![cfg_attr(test, allow(clippy::disallowed_methods))]
//! Fast, thread-safe derivatives pricing: a Rust port of
//! [QuantLib](https://github.com/lballabio/QuantLib), independent of and not
//! endorsed by the QuantLib project.
//!
//! # Summary
//!
//! - **Markets are immutable.** A [`Market`] holds the evaluation date, curves
//!   and fixings. Changing a quote returns a new market, so any number of
//!   scenarios can exist side by side and be used from any thread.
//! - **Sensitivities are exact.** Curve code runs on dual numbers, so quote
//!   sensitivities need no bumping.
//! - **Results are checked against QuantLib 1.44.1**, within stated tolerances.
//!
//! It prices overnight indexed swaps in EUR, USD, GBP, JPY, CHF and CAD,
//! EURIBOR swaps, bonds, deposits, forward rate agreements and futures, on one or
//! several curves, caps, floors, swaptions and callable bonds, and European, American, Bermudan, digital, touch, barrier,
//! Asian and lookback options and variance swaps on shares, indices and currencies, with
//! volatility by expiry, strike or delta. Options can also depend on several underlyings,
//! or be paid in another currency at a fixed rate. A [`Heston`] model gives prices a
//! random variance and, for European and digital options and variance swaps, [`Jumps`]; a
//! [`HestonCalibration`] fits it to quotes, or [`Market::with_random_variance`] scales it to
//! them. A
//! [`FiniteDifferenceEngine`] adds cash
//! dividends, local volatility and payoffs of your own, and a [`MonteCarloEngine`] values
//! options by simulation, also those on several underlyings that can be exercised early, with
//! the same result on every platform. A [`Sabr`] model describes the smile of an interest rate,
//! and a [`SabrCalibration`] fits it to quotes. A [`HullWhite`] model moves a whole curve, and a
//! [`HullWhiteCalibration`] fits it to swaptions and caps.
//!
//! # Usage
//!
//! ```
//! use oxi_ito::{Date, Market, OvernightIndex::Estr, OvernightSwap};
//!
//! let today = Date::new(2009, 2, 5)?;
//! let market = Market::new(today)
//!     .with_ois_curve(Estr, &[("1Y", 0.0115), ("5Y", 0.0252), ("10Y", 0.0338)])?;
//! let swap = OvernightSwap::new(Estr, today, "10Y".parse()?)?.with_fixed_rate(0.03)?;
//!
//! let value = swap.price(&market)?;
//! println!("{} {:?}", value.npv, value.fair_rate);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Guides
//!
//! - [Getting started](guide::getting_started)
//! - [Scenarios and sensitivities](guide::risk)
//! - [Best practices](guide::best_practices)
//!
//! # Features
//!
//! - `parallel`: run [`price_many`], [`scenarios`], [`ladder`] and [`rate_ladder`] on several threads.

/// Tutorials and advice.
pub mod guide {
    #[doc = include_str!("../guides/getting_started.md")]
    pub mod getting_started {}
    #[doc = include_str!("../guides/risk.md")]
    pub mod risk {}
    #[doc = include_str!("../guides/best_practices.md")]
    pub mod best_practices {}
}

mod accrual;
mod american;
mod arbitrage;
mod asian;
mod average;
mod bachelier;
mod barrier;
mod basket;
mod batch;
mod bermudan;
mod bermudan_swaption;
mod black;
mod bond;
mod bootstrap;
mod bridge;
mod calibration;
mod callable_bond;
mod cap_floor;
mod cap_quotes;
mod caplet_volatility;
mod claim;
mod complex;
mod contract;
mod correlation;
mod course;
mod currency;
mod curve;
mod digital;
mod early_exercise;
mod engine;
mod error;
mod exercise;
mod exponentials;
mod finite_difference;
mod follow;
mod fx;
mod grid;
mod heston;
mod hull_white;
mod hull_white_early;
mod hull_white_fit;
mod index;
mod joint;
mod least_squares;
mod lookback;
mod market;
mod money_market;
mod option;
mod path;
mod path_option;
mod payoff;
mod plan;
mod plane;
mod quanto;
mod repair;
mod rest;
mod route;
mod sabr;
mod sabr_fit;
mod sabr_grid;
mod simulation;
mod smile;
mod spec;
mod stopping;
mod swap;
mod swaption;
mod swaption_volatility;
mod swing;
mod term_swap;
mod underlying;
mod variance_swap;
mod volatility;
mod walk;

pub use accrual::{Averaging, OvernightAccrual};
pub use american::{AmericanEngine, AmericanOption};
pub use arbitrage::{Arbitrage, ArbitrageKind};
pub use asian::{AsianEngine, AsianOption};
pub use bachelier::{bachelier_price, bachelier_volatility};
pub use barrier::{Barrier, BarrierEngine, BarrierOption, Knock, TouchOption};
pub use basket::{
    BasketOption, BasketValue, PairRisk, RainbowOption, SpreadEngine, SpreadOption, UnderlyingRisk,
};
pub use batch::{Instrument, Scenarios, ladder, price_many, rate_ladder, scenarios};
pub use bermudan::BermudanOption;
pub use bermudan_swaption::BermudanSwaption;
pub use black::{OptionKind, black_price, black_volatility};
pub use bond::{Bond, BondRisk, BondValue, Compounding, FloatingRateBond};
pub use calibration::{FitWeights, FittedQuote, HestonCalibration, HestonFit};
pub use callable_bond::{CallableBond, CallableBondValue};
pub use cap_floor::{CapFloor, CapFloorEngine, CapFloorValue, CapletValue, RateLimits};
pub use cap_quotes::{CapQuotes, CapStrike, UnusualQuote};
pub use caplet_volatility::{CapletVolatility, VolatilityKind};
pub use currency::Currency;
pub use curve::{CustomCurve, DiscountCurve};
pub use digital::{DigitalEngine, DigitalOption, Payout};
pub use engine::{DiscountingEngine, PricingEngine, SwapValue};
pub use error::{Error, Result};
pub use finite_difference::{CustomPayoff, FiniteDifferenceEngine};
pub use fx::{DeltaConvention, FxPair};
pub use heston::{Heston, Jumps};
pub use hull_white::{HullWhite, HullWhiteOption, HullWhiteValue};
pub use hull_white_fit::{FittedOption, HullWhiteCalibration, HullWhiteFit, RateOption};
pub use index::{OvernightIndex, RateIndex, TermIndex};
pub use lookback::{LookbackEngine, LookbackOption};
pub use market::Market;
pub use money_market::{Deposit, DepositValue, Fra, FraValue, FutureValue, RateFuture};
pub use option::{BlackScholesEngine, EuropeanOption, OptionValue};
pub use path_option::{PathOption, PathPayoff, Paths};
pub use payoff::PayoffOption;
pub use quanto::QuantoRisk;
pub use sabr::{NegativeProbability, Sabr, SabrMethod};
pub use sabr_fit::{FittedStrike, SabrCalibration, SabrFit, SabrMarketFit};
pub use simulation::{MonteCarloEngine, SimulatedGreeks, SimulatedValue};
pub use smile::{Butterfly, DeltaSmile};
pub use spec::{CurveInput, CurveSpec, OisCurve, TermCurve};
pub use swap::{OvernightSwap, Side};
pub use swaption::{RateSwap, Swaption, SwaptionEngine, SwaptionSettlement, SwaptionValue};
pub use swaption_volatility::{SwaptionExpiry, SwaptionStrike, SwaptionVolatility};
pub use term_swap::{TermSwap, TermSwapValue};
pub use underlying::Underlying;
pub use variance_swap::{VarianceSwap, VarianceSwapEngine};
pub use volatility::{CustomVolatility, Volatility};

pub use oxi_ito_math::{Interpolation, UnknownInterpolation};

pub use oxi_ito_time::{
    Calendar, CalendarSet, Convention, Date, DateError, DayCount, Schedule, ScheduleBuilder, Tenor,
    TimeUnit,
};

// Every public type can be shared between threads.
const _: () = {
    const fn shared<T: Send + Sync + 'static>() {}
    shared::<Market>();
    shared::<DiscountCurve>();
    shared::<OvernightSwap>();
    shared::<TermSwap>();
    shared::<CurveSpec>();
    shared::<SwapValue>();
    shared::<TermSwapValue>();
    shared::<DiscountingEngine>();
    shared::<Bond>();
    shared::<FloatingRateBond>();
    shared::<BondValue>();
    shared::<Deposit>();
    shared::<Fra>();
    shared::<RateFuture>();
    shared::<EuropeanOption>();
    shared::<AmericanOption>();
    shared::<DigitalOption>();
    shared::<BarrierOption>();
    shared::<TouchOption>();
    shared::<BermudanOption>();
    shared::<PayoffOption>();
    shared::<PathOption>();
    shared::<AsianOption>();
    shared::<LookbackOption>();
    shared::<VarianceSwap>();
    shared::<Heston>();
    shared::<HestonCalibration>();
    shared::<HestonFit>();
    shared::<FiniteDifferenceEngine>();
    shared::<MonteCarloEngine>();
    shared::<SimulatedValue>();
    shared::<OptionValue>();
    shared::<QuantoRisk>();
    shared::<RainbowOption>();
    shared::<SpreadOption>();
    shared::<BasketOption>();
    shared::<BasketValue>();
    shared::<Scenarios<'static>>();
    shared::<Underlying>();
    shared::<Volatility>();
    shared::<CapFloor>();
    shared::<CapFloorValue>();
    shared::<CapletVolatility>();
    shared::<Swaption>();
    shared::<SwaptionValue>();
    shared::<SwaptionVolatility>();
    shared::<BermudanSwaption>();
    shared::<CallableBond>();
    shared::<CallableBondValue>();
    shared::<HullWhite>();
    shared::<HullWhiteValue>();
    shared::<HullWhiteCalibration>();
    shared::<HullWhiteFit>();
    shared::<Sabr>();
    shared::<SabrCalibration>();
    shared::<SabrFit>();
    shared::<SabrMarketFit>();
    shared::<FxPair>();
    shared::<DeltaSmile>();
    shared::<Arbitrage>();
    shared::<Schedule>();
    shared::<Error>();
};
