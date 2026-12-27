// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Indexes, and every way of averaging overnight rates.
#![allow(clippy::unwrap_used, clippy::panic)]

use oxi_ito::{
    Averaging, Currency, Date, DayCount, DiscountCurve, Error, Market, OisCurve, OvernightAccrual,
    OvernightIndex, OvernightSwap, RateIndex, TermIndex, price_many,
};
use serde_json::Value;

fn load(text: &str) -> Value {
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["quantlib_version"], "1.44.1");
    file["data"].clone()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn date(v: &Value) -> Date {
    text(v).parse().unwrap()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn list(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap()
}

fn days(v: &Value) -> i32 {
    v.as_i64().unwrap() as i32
}

fn rules(averaging: Averaging, lookback: i32, lockout: i32, shift: bool) -> OvernightAccrual {
    let rules = match averaging {
        Averaging::Compounded => OvernightAccrual::compounded(),
        Averaging::Simple => OvernightAccrual::simple(),
    };
    let rules = rules.with_lookback(lookback).unwrap();
    let rules = rules.with_lockout(lockout).unwrap();
    if shift {
        rules.with_observation_shift()
    } else {
        rules
    }
}

fn accrual(v: &Value) -> OvernightAccrual {
    let averaging = match text(&v["averaging"]) {
        "simple" => Averaging::Simple,
        _ => Averaging::Compounded,
    };
    let shift = v["observation_shift"].as_bool().unwrap();
    rules(averaging, days(&v["lookback"]), days(&v["lockout"]), shift)
}

fn market(as_of: Date, m: &Value) -> Market {
    let index: OvernightIndex = text(&m["index"]).parse().unwrap();
    let quotes = list(&m["quotes"]);
    let inputs = quotes.iter().map(|q| text(&q[0]).parse().unwrap());
    let spec = OisCurve::new(index, inputs.collect())
        .unwrap()
        .with_payment_lag(days(&m["payment_lag"]))
        .unwrap()
        .with_step(text(&m["step"]).parse().unwrap())
        .with_accrual(accrual(&m["accrual"]));
    let fixings: Vec<_> = list(&m["fixings"])
        .iter()
        .map(|f| (date(&f[0]), num(&f[1])))
        .collect();
    Market::new(as_of)
        .with_quoted_curve(
            index.name(),
            spec,
            quotes.iter().map(|q| num(&q[1])).collect(),
        )
        .unwrap()
        .with_fixings(index, &fixings)
        .unwrap()
}

fn swap(m: &Value, case: &Value) -> OvernightSwap {
    let index = text(&m["index"]).parse().unwrap();
    let tenor = text(&case["tenor"]).parse().unwrap();
    OvernightSwap::starting(index, date(&case["start"]), tenor)
        .unwrap()
        .with_step(text(&m["step"]).parse().unwrap())
        .unwrap()
        .with_accrual(accrual(&case["accrual"]))
        .with_payment_lag(days(&m["payment_lag"]))
        .unwrap()
        .with_fixed_rate(num(&m["fixed_rate"]))
        .unwrap()
        .with_spread(num(&m["spread"]))
        .unwrap()
        .with_notional(1e6)
        .unwrap()
}

#[test]
fn indexes_match_quantlib() {
    let data = load(include_str!("../../../fixtures/indexes.json"));
    let as_of = date(&data["as_of"]);
    let rate = num(&data["curve_rate"]);
    let indexes = data["indexes"].as_object().unwrap();
    assert_eq!(indexes.len(), 11);
    for (name, expected) in indexes {
        let index: RateIndex = name.to_lowercase().parse().unwrap();
        assert_eq!(index.to_string(), *name);
        assert_eq!(index.currency().code(), expected["currency"]);
        assert_eq!(index.day_count().to_string(), expected["day_count"]);
        let curve = DiscountCurve::flat(as_of, rate, DayCount::Actual365Fixed).unwrap();
        let market = Market::new(as_of).with_curve(name, curve);
        for day in list(&expected["dates"]) {
            let fixing = date(&day[0]);
            let start = index.value_date(fixing).unwrap();
            assert_eq!(start, date(&day[1]), "{name} {fixing}");
            assert_eq!(index.fixing_date(start).unwrap(), fixing);
            let end = index.maturity_date(start).unwrap();
            assert_eq!(end, date(&day[2]), "{name} {fixing}");
            let forecast = market.rate(index, fixing).unwrap();
            assert!((forecast - num(&day[3])).abs() < 1e-12, "{name} {fixing}");
        }
    }
}

#[test]
fn curves_and_swaps_match_quantlib() {
    let data = load(include_str!("../../../fixtures/overnight.json"));
    let as_of = date(&data["as_of"]);
    let mut compared = 0;
    for m in list(&data["markets"]) {
        let market = market(as_of, m);
        let name = text(&m["index"]);
        let curve = market.curve(name).unwrap();
        for node in list(&m["nodes"]) {
            let (ours, theirs) = (curve.discount(date(&node[0])).unwrap(), num(&node[1]));
            assert!(
                (ours - theirs).abs() < 1e-11,
                "{name} {node}: {ours}, {}",
                m["accrual"]
            );
        }
        for case in list(&m["swaps"]) {
            let ours = swap(m, case).price(&market).unwrap();
            let theirs = &case["result"];
            for (key, ours, tolerance) in [
                ("npv", ours.npv, 1e-4),
                ("fixed_leg_npv", ours.fixed_leg_npv, 1e-4),
                ("overnight_leg_npv", ours.overnight_leg_npv, 1e-4),
                ("fair_rate", ours.fair_rate.unwrap(), 1e-10),
                ("fair_spread", ours.fair_spread.unwrap(), 1e-10),
            ] {
                let theirs = num(&theirs[key]);
                assert!(
                    (ours - theirs).abs() < tolerance,
                    "{name} {key}: {ours} against {theirs} for {case}"
                );
            }
            compared += 1;
        }
    }
    assert_eq!(compared, 6 * 7 * 3 + 6 * 3);
}

/// QuantLib refuses simple averaging with a lookback or lockout, so every
/// combination is also checked against the definition, one day at a time.
#[test]
fn every_combination_follows_its_definition() {
    let data = load(include_str!("../../../fixtures/overnight.json"));
    let m = list(&data["markets"])
        .iter()
        .find(|m| m["index"] == "SOFR")
        .unwrap();
    let market = market(date(&data["as_of"]), m);
    let (index, calendar) = (OvernightIndex::Sofr, OvernightIndex::Sofr.calendar());
    let years = |a, b| index.day_count().year_fraction(a, b);
    for start in ["2025-11-14", "2026-03-18"] {
        let start: Date = start.parse().unwrap();
        for averaging in [Averaging::Compounded, Averaging::Simple] {
            for (lookback, lockout, shift) in [0, 1, 5].into_iter().flat_map(|k| {
                [0, 1, 4]
                    .into_iter()
                    .flat_map(move |l| [(k, l, false), (k, l, true)])
            }) {
                let swap = OvernightSwap::starting(index, start, "6M".parse().unwrap())
                    .unwrap()
                    .with_accrual(rules(averaging, lookback, lockout, shift));
                let end = *swap.schedule().dates().last().unwrap();
                let applied: Vec<Date> = calendar.business_days(start, end).collect();
                let count = applied.len() - 1;
                let back = |d| calendar.add_business_days(d, -lookback).unwrap();
                let (mut growth, mut sum, mut observed) = (1.0, 0.0, 0.0);
                for i in 0..count {
                    let rate = market
                        .rate(index, back(applied[i.min(count - 1 - lockout as usize)]))
                        .unwrap();
                    let weight = if shift {
                        years(back(applied[i]), back(applied[i + 1]))
                    } else {
                        years(applied[i], applied[i + 1])
                    };
                    growth *= 1.0 + rate * weight;
                    sum += rate * weight;
                    observed += weight;
                }
                let interest = match averaging {
                    Averaging::Compounded => growth - 1.0,
                    Averaging::Simple => sum,
                };
                let expected = interest / observed;
                let fair = swap.price(&market).unwrap().fair_rate.unwrap();
                assert!(
                    (fair - expected).abs() < 1e-12,
                    "{averaging:?} {lookback} {lockout} {shift}: {fair} against {expected}"
                );
            }
        }
    }
}

#[test]
fn sensitivities_match_central_differences() {
    let data = load(include_str!("../../../fixtures/overnight.json"));
    let as_of = date(&data["as_of"]);
    for m in list(&data["markets"]) {
        let market = market(as_of, m);
        let name = text(&m["index"]);
        let quotes = market.quotes(name).unwrap();
        for case in list(&m["swaps"]) {
            let swap = swap(m, case);
            let exact = swap.quote_sensitivities(&market, name).unwrap();
            let scale = exact.iter().fold(0.0f64, |a, x| a.max(x.abs()));
            for ((label, rate), exact) in quotes.iter().zip(exact) {
                let at = |r| {
                    let moved = market.with_quote(name, label, r).unwrap();
                    swap.price(&moved).unwrap().npv
                };
                let bumped = (at(rate + 1e-5) - at(rate - 1e-5)) / 2e-5;
                assert!(
                    (exact - bumped).abs() < 1e-6 * scale,
                    "{name} {label}: {exact} against {bumped}"
                );
            }
        }
    }
}

#[test]
fn mixed_books_price_together() {
    let data = load(include_str!("../../../fixtures/overnight.json"));
    let m = &list(&data["markets"])[1];
    let market = market(date(&data["as_of"]), m);
    let swaps: Vec<_> = list(&m["swaps"]).iter().map(|c| swap(m, c)).collect();
    let single: Vec<f64> = swaps
        .iter()
        .map(|s| s.price(&market).unwrap().npv)
        .collect();
    assert_eq!(price_many(&swaps, &market).unwrap(), single);
}

#[test]
fn rates_come_from_fixings_then_the_curve() {
    let today: Date = "2026-03-16".parse().unwrap();
    let before: Date = "2026-03-13".parse().unwrap();
    let index = TermIndex::Euribor3M;
    let curve = DiscountCurve::flat(today, 0.02, DayCount::Actual365Fixed).unwrap();
    let market = Market::new(today).with_curve("EURIBOR-3M", curve);
    assert!(matches!(
        market.rate(index, before),
        Err(Error::MissingFixing { .. })
    ));
    let forecast = market.rate(index, today).unwrap();
    let fixed = market
        .with_fixings(index, &[(before, 0.021), (today, 0.022)])
        .unwrap();
    assert_eq!(fixed.rate(index, before), Ok(0.021));
    assert_eq!(fixed.rate(index, today), Ok(0.022));
    assert!((forecast - 0.022).abs() > 1e-4);
    let sunday = "2026-03-15".parse().unwrap();
    assert!(matches!(
        fixed.rate(index, sunday),
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(
        Market::new(today).rate(index, today),
        Err(Error::MissingCurve("EURIBOR-3M".into()))
    );
}

#[test]
fn bad_input_gives_errors() {
    assert!(OvernightAccrual::simple().with_lookback(-1).is_err());
    assert!(OvernightAccrual::simple().with_lockout(31).is_err());
    // Discontinued and never-published tenors
    for name in ["EURIBOR-2M", "EURIBOR-9M", "EURIBOR", "LIBOR"] {
        assert!(matches!(
            name.parse::<RateIndex>(),
            Err(Error::Unsupported(_))
        ));
    }
    assert_eq!("cad".parse(), Ok(Currency::Cad));
    assert_eq!(Currency::Jpy.decimals(), 0);
    assert!("XXX".parse::<Currency>().is_err());

    let today: Date = "2026-03-16".parse().unwrap();
    let curve = DiscountCurve::flat(today, 0.02, DayCount::Actual365Fixed).unwrap();
    let market = Market::new(today).with_curve("SOFR", curve);
    let week = OvernightSwap::new(OvernightIndex::Sofr, today, "1W".parse().unwrap()).unwrap();
    let locked = |n| {
        let rules = OvernightAccrual::compounded().with_lockout(n).unwrap();
        week.clone().with_accrual(rules).price(&market)
    };
    assert!(locked(4).is_ok());
    assert!(matches!(locked(5), Err(Error::InvalidInput(_))));
    assert!(week.clone().with_step("0D".parse().unwrap()).is_err());
}
