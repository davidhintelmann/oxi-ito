// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. Expected values come from fixtures/*.json.

//! Comparison with QuantLib's calendars and schedules.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;

use oxi_ito_time::{Calendar, Convention, Date, Schedule};
use proptest::prelude::*;
use serde_json::Value;

fn load(text: &str) -> Value {
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["quantlib_version"], "1.44.1");
    file["data"].clone()
}

fn date(v: &Value) -> Date {
    v.as_str().unwrap().parse().unwrap()
}

fn dates(v: &Value) -> Vec<Date> {
    v.as_array().unwrap().iter().map(date).collect()
}

#[test]
fn target_matches_every_day() {
    let data = load(include_str!("../../../fixtures/calendar.json"));
    let holidays: BTreeSet<Date> = dates(&data["weekday_holidays"]).into_iter().collect();
    let (mut day, to) = (date(&data["from"]), date(&data["to"]));
    while day <= to {
        let open = day.weekday() < 5 && !holidays.contains(&day);
        assert_eq!(Calendar::Target.is_business_day(day), open, "{day}");
        day = day.add_days(1).unwrap();
    }
}

#[test]
fn schedules_match() {
    let data = load(include_str!("../../../fixtures/schedules.json"));
    for case in data.as_array().unwrap() {
        let schedule = Schedule::backward(
            date(&case["start"]),
            date(&case["end"]),
            case["step"].as_str().unwrap().parse().unwrap(),
            Calendar::Target,
            Convention::ModifiedFollowing,
            case["end_of_month"].as_bool().unwrap(),
        )
        .unwrap();
        assert_eq!(schedule.dates(), dates(&case["dates"]), "{case}");
    }
}

proptest! {
    #[test]
    fn schedules_are_ordered_business_days(start in 0i64..60_000, len in 1i32..12_000, months in 1i32..24) {
        let start = Date::from_unix_days(start).unwrap();
        let end = start.add_days(len).unwrap();
        let step = format!("{months}M").parse().unwrap();
        if let Ok(s) = Schedule::backward(start, end, step, Calendar::Target, Convention::ModifiedFollowing, true) {
            prop_assert!(s.periods().all(|(a, b)| a < b));
            prop_assert!(s.dates().iter().all(|d| Calendar::Target.is_business_day(*d)));
        }
    }
}
