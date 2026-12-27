// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Dates, calendars, day counts and schedules for oxi-ito.
//!
//! ```
//! use oxi_ito_time::{Calendar, Convention, Date, DayCount, Tenor};
//!
//! let trade = Date::new(2009, 2, 5)?;
//! let spot = Calendar::Target.add_business_days(trade, 2)?;
//! assert_eq!(spot.to_string(), "2009-02-09");
//!
//! let end = Calendar::Target.advance(spot, "1Y".parse::<Tenor>()?, Convention::ModifiedFollowing, false)?;
//! assert_eq!(DayCount::Actual360.year_fraction(spot, end), 365.0 / 360.0);
//! # Ok::<(), oxi_ito_time::DateError>(())
//! ```

mod calendar;
mod date;
mod daycount;
mod holidays;
mod schedule;
mod tenor;

pub use calendar::{Calendar, CalendarSet, Convention};
pub use date::{Date, DateError};
pub use daycount::DayCount;
pub use schedule::{Schedule, ScheduleBuilder};
pub use tenor::{Tenor, TimeUnit};
