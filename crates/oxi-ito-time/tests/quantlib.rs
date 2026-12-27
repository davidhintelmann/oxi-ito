// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. Expected values come from fixtures/*.json.

//! Comparison with QuantLib's calendars, day counts and schedules.
#![allow(clippy::unwrap_used)]

use oxi_ito_time::{Calendar, Convention, Date, DateError, DayCount, Schedule};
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

fn read<T: std::str::FromStr<Err = DateError>>(v: &Value) -> T {
    v.as_str().unwrap().parse().unwrap()
}

/// Years in which QuantLib differs from official sources. They are checked by
/// `calendars_match_official_sources` and listed in docs/DIVERGENCES.md.
fn corrected(name: &str, year: i32) -> bool {
    match name {
        "DE" | "FRANKFURT" | "XETRA" | "EUWAX" | "FR" | "PARIS" => true,
        "EUREX" => year == 2015,
        "JP" => !(2007..=2099).contains(&year),
        "US" | "US+UK" => matches!(year, 1983..=1985 | 2021),
        "US-FED" => year <= 1970 || matches!(year, 1983..=1985),
        "US-GOVT" | "US-SOFR" => matches!(year, 1983..=1985),
        _ => false,
    }
}

/// Every supported day, 1901 to 2199, on every calendar.
#[test]
fn calendars_match_every_day() {
    let data = load(include_str!("../../../fixtures/calendars.json"));
    let data = data.as_object().unwrap();
    assert_eq!(data.len(), 19);
    for (name, years) in data {
        let calendar: Calendar = name.parse().unwrap();
        assert_eq!(&calendar.to_string(), name);
        for (year, expected) in years.as_object().unwrap() {
            let year = year.parse().unwrap();
            if corrected(name, year) {
                continue;
            }
            let start = Date::new(year, 1, 1).unwrap();
            let end = Date::new(year, 12, 31).unwrap();
            let closed: Vec<String> = calendar
                .holidays(start, end)
                .map(|d| format!("{:02}{:02}", d.ymd().1, d.ymd().2))
                .collect();
            assert_eq!(
                closed.join(" "),
                expected.as_str().unwrap(),
                "{name} {year}"
            );
        }
    }
}

/// Holidays announced by governments and exchanges, and the days on which central
/// banks published rates.
#[test]
fn calendars_match_official_sources() {
    let text = include_str!("../../../fixtures/official_calendars.json");
    let file: Value = serde_json::from_str(text).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for entry in file["data"].as_array().unwrap() {
        let name = entry["calendar"].as_str().unwrap();
        let calendar: Calendar = name.parse().unwrap();
        let exceptions = entry["exceptions"].as_object().unwrap();
        let ours: Vec<String> = calendar
            .holidays(date(&entry["from"]), date(&entry["to"]))
            .map(|d| d.to_string())
            .filter(|d| !exceptions.contains_key(d))
            .collect();
        let mut official = Vec::new();
        for (year, days) in entry["closed"].as_object().unwrap() {
            for d in days.as_str().unwrap().split_whitespace() {
                official.push(format!("{year}-{}-{}", &d[..2], &d[2..]));
            }
        }
        assert_eq!(ours, official, "{name}, {}", entry["source"]);
        seen.insert(name);
    }
    // EUWAX is missing: its exchange's site cannot be read by a program.
    assert_eq!(seen.len(), 17);
}

#[test]
fn historical_changes_are_followed() {
    let open = |calendar: Calendar, y, m, d| calendar.is_business_day(Date::new(y, m, d).unwrap());
    // 8 May was not a holiday in France from 1959 to 1981.
    let victory = |y| !open(Calendar::FranceSettlement, y, 5, 8);
    assert!(victory(1958) && !victory(1959) && !victory(1981) && victory(1984));
    // Reserve Banks stay open on the Friday before a Saturday holiday.
    for (y, m, d) in [(2026, 7, 3), (2027, 12, 24), (2027, 12, 31), (2028, 11, 10)] {
        assert!(open(Calendar::UsFederalReserve, y, m, d));
        assert!(!open(Calendar::UsSettlement, y, m, d));
    }
    assert!(!open(Calendar::UsFederalReserve, 2027, 7, 5)); // for Sunday the 4th
    // The spring equinox, which QuantLib puts two days early after 2100.
    assert!(!open(Calendar::Japan, 2101, 3, 21));
}

#[test]
fn advances_match() {
    let data = load(include_str!("../../../fixtures/advances.json"));
    for case in data.as_array().unwrap() {
        let calendar: Calendar = read(&case[0]);
        let end_of_month = case[4].as_bool().unwrap();
        let moved = calendar.advance(read(&case[1]), read(&case[2]), read(&case[3]), end_of_month);
        assert_eq!(moved, Ok(read(&case[5])), "{case}");
    }
}

#[test]
fn joint_calendars_are_sets() {
    use Calendar::{Japan, None, Target, Uk};
    assert_eq!(Calendar::joint(&[]), None);
    assert_eq!(Calendar::joint(&[None, Uk, Uk]), Uk);
    let pair = Calendar::joint(&[Uk, Target]);
    assert_eq!(pair, Calendar::joint(&[Target, Uk]));
    assert_eq!(Calendar::joint(&[pair, Japan]).to_string(), "TARGET+UK+JP");
    for bad in ["", "+", "US+", "MARS"] {
        assert!(bad.parse::<Calendar>().is_err(), "{bad}");
    }
}

#[test]
fn day_counts_match() {
    let data = load(include_str!("../../../fixtures/day_counts.json"));
    for case in data["plain"].as_array().unwrap() {
        let (a, b) = (date(&case[0]), date(&case[1]));
        for (name, expected) in case[2].as_object().unwrap() {
            let day_count: DayCount = name.parse().unwrap();
            assert_eq!(&day_count.to_string(), name);
            let years = day_count.year_fraction(a, b);
            let error = (years - expected.as_f64().unwrap()).abs();
            assert!(error <= 1e-14, "{name} {a} {b}: {years}, {expected}");
        }
    }
    for case in data["referenced"].as_array().unwrap() {
        let period = (date(&case[2]), date(&case[3]));
        let (start, end) = (date(&case[0]), date(&case[1]));
        let isma = |a, b| DayCount::ActualActualIsma.year_fraction_in(a, b, period);
        let years = isma(start, end);
        match case[4].as_f64() {
            Some(expected) => assert!((years.unwrap() - expected).abs() <= 1e-14, "{case}"),
            // QuantLib refuses dates on both sides of the period; here they add up.
            None if start < period.0 && end > period.1 => {
                let parts = isma(start, period.0).unwrap() + isma(period.0, end).unwrap();
                assert_eq!(years.unwrap(), parts, "{case}");
            }
            None => assert!(
                matches!(years, Err(DateError::ReferencePeriod(_))),
                "{case}"
            ),
        }
    }
}

#[test]
fn schedules_match() {
    let data = load(include_str!("../../../fixtures/schedules.json"));
    for case in data.as_array().unwrap() {
        let schedule = Schedule::builder(
            date(&case["start"]),
            date(&case["end"]),
            read(&case["step"]),
        )
        .with_calendar(Calendar::Target, Convention::ModifiedFollowing)
        .with_end_of_month(case["end_of_month"].as_bool().unwrap())
        .build()
        .unwrap();
        assert_eq!(schedule.dates(), dates(&case["dates"]), "{case}");
    }
}

#[test]
fn general_schedules_match() {
    let data = load(include_str!("../../../fixtures/general_schedules.json"));
    let mut rejected = 0;
    for case in data.as_array().unwrap() {
        let mut builder = Schedule::builder(
            date(&case["start"]),
            date(&case["end"]),
            read(&case["step"]),
        )
        .with_calendar(read(&case["calendar"]), read(&case["convention"]))
        .with_end_convention(read(&case["end_convention"]))
        .with_end_of_month(case["end_of_month"].as_bool().unwrap());
        if case["direction"] == "forward" {
            builder = builder.forward();
        }
        if !case["first"].is_null() {
            builder = builder.with_first_date(date(&case["first"]));
        }
        if !case["next_to_last"].is_null() {
            builder = builder.with_next_to_last_date(date(&case["next_to_last"]));
        }
        let expected: Vec<Date> = case["dates"]
            .as_str()
            .unwrap()
            .split(' ')
            .map(|d| d.parse().unwrap())
            .collect();
        // QuantLib can return dates out of order; oxi-ito reports an error.
        if expected.windows(2).any(|w| w[0] >= w[1]) {
            assert!(
                matches!(builder.build(), Err(DateError::Schedule(_))),
                "{case}"
            );
            rejected += 1;
            continue;
        }
        let schedule = builder.build().unwrap();
        assert_eq!(schedule.dates(), expected, "{case}");
        let regular: String = schedule
            .regular()
            .iter()
            .map(|&r| if r { 'y' } else { 'n' })
            .collect();
        assert_eq!(regular, case["regular"].as_str().unwrap(), "{case}");
    }
    assert!(rejected < 10, "{rejected}");
}

#[test]
fn bad_schedules_are_errors() {
    let day = |d| Date::new(2024, 1, d).unwrap();
    let builder = Schedule::builder(day(1), day(31), "1W".parse().unwrap());
    assert!(builder.build().is_ok());
    assert!(
        builder
            .with_first_date(Date::new(2025, 1, 1).unwrap())
            .build()
            .is_err()
    );
    assert!(
        builder
            .with_next_to_last_date(Date::new(2023, 1, 1).unwrap())
            .build()
            .is_err()
    );
    let crossed = builder
        .with_first_date(day(20))
        .with_next_to_last_date(day(10));
    assert!(crossed.build().is_err());
    assert!(
        Schedule::builder(day(2), day(2), "1W".parse().unwrap())
            .build()
            .is_err()
    );
    assert!(
        Schedule::builder(day(1), day(9), "0D".parse().unwrap())
            .build()
            .is_err()
    );
    assert!(Schedule::from_dates(vec![day(1)]).is_err());
    assert!(Schedule::from_dates(vec![day(2), day(1)]).is_err());
}

proptest! {
    #[test]
    fn schedules_are_ordered_business_days(
        start in 0i64..60_000,
        len in 1i32..12_000,
        months in 1i32..24,
        forward: bool,
        stub in 1i32..400,
    ) {
        let start = Date::from_unix_days(start).unwrap();
        let end = start.add_days(len).unwrap();
        let step = format!("{months}M").parse().unwrap();
        let calendar = Calendar::joint(&[Calendar::Japan, Calendar::UsSettlement]);
        let mut builder = Schedule::builder(start, end, step)
            .with_calendar(calendar, Convention::ModifiedFollowing)
            .with_end_of_month(true)
            .with_first_date(start.add_days(stub).unwrap());
        if forward {
            builder = builder.forward();
        }
        if let Ok(s) = builder.build() {
            prop_assert!(s.periods().all(|(a, b)| a < b));
            prop_assert!(s.dates().iter().all(|d| calendar.is_business_day(*d)));
            prop_assert_eq!(s.regular().len() + 1, s.dates().len());
        }
    }

    #[test]
    fn day_counts_change_sign(a in 0i64..60_000, b in 0i64..60_000) {
        let (a, b) = (Date::from_unix_days(a).unwrap(), Date::from_unix_days(b).unwrap());
        for name in ["ACT/360", "ACT/365F", "ACT/ACT ISDA", "ACT/ACT ISMA", "30E/360"] {
            let day_count: DayCount = name.parse().unwrap();
            prop_assert_eq!(day_count.year_fraction(a, b), -day_count.year_fraction(b, a));
        }
    }
}
