// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! A Rust port of QuantLib for parallel, Python-driven pricing.

mod batch;
mod bootstrap;
mod curve;
mod engine;
mod error;
mod index;
mod market;
mod plan;
mod swap;

pub use batch::{price_many, scenarios};
pub use bootstrap::{CurveInput, OisCurve};
pub use curve::{CustomCurve, DiscountCurve};
pub use engine::{DiscountingEngine, PricingEngine, SwapValue};
pub use error::{Error, Result};
pub use index::OvernightIndex;
pub use market::Market;
pub use swap::{OvernightSwap, Side};

pub use oxi_ito_time::{
    Calendar, Convention, Date, DateError, DayCount, Schedule, Tenor, TimeUnit,
};

// Every public type can be shared between threads.
const _: () = {
    const fn shared<T: Send + Sync + 'static>() {}
    shared::<Market>();
    shared::<DiscountCurve>();
    shared::<OvernightSwap>();
    shared::<OisCurve>();
    shared::<SwapValue>();
    shared::<DiscountingEngine>();
    shared::<Schedule>();
    shared::<Error>();
};
