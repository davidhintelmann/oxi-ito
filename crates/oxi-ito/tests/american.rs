// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/americanoption.cpp
// Copyright (C) 2003, 2004 Ferdinando Ametrano
// Copyright (C) 2005, 2007 StatPro Italia srl
// Copyright (C) 2005 Joseph Wang
// Other cases read their expected values from fixtures/american_options.json.

//! American options.
//!
//! Cases of QuantLib's suite left out, with the reason:
//!
//! - Barone-Adesi and Whaley, Bjerksund and Stensland, and Ju: less accurate than the
//!   method used here
//! - `testFdValues` for grids, `testFdAmericanGreeks`, `testTodayIsDividendDate`,
//!   `testFdEarliestExerciseDate`: covered by tests/finite_differences.rs
//! - `testEscrowedVsSpot...`: the escrowed model for dividends is not implemented
//! - Shout options: not part of this milestone
//! - `testQdPlusBoundary...`, `testQdFpIterationScheme`, `testBulkQdFp...`,
//!   `testQdEngineStandardExample`, `testQdEngineWithLobattoIntegral`: they test
//!   parts and settings of QuantLib's engine
//! - `testAndersenLakeHighPrecisionExample`: in src/early_exercise.rs
//! - Random cases of `testQdAmericanEngines`: replaced by the fixture
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    AmericanEngine, AmericanOption, Barrier, BarrierOption, Date, DayCount, DiscountCurve, Error,
    EuropeanOption, FxPair, Instrument, Knock, Market, OptionKind, OptionValue, OvernightIndex,
    PricingEngine, Underlying, Volatility, price_many,
};
use proptest::prelude::*;
use serde_json::Value;

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn flat(date: Date, rate: f64, day_count: DayCount) -> DiscountCurve {
    DiscountCurve::flat(date, rate, day_count).unwrap()
}

fn market(spot: f64, r: f64, q: f64, v: f64) -> Market {
    market_in(DayCount::Actual365Fixed, spot, r, q, v)
}

fn market_in(dc: DayCount, spot: f64, r: f64, q: f64, v: f64) -> Market {
    let today = d("2026-03-16");
    Market::new(today)
        .with_curve("r", flat(today, r, dc))
        .with_curve("q", flat(today, q, dc))
        .with_underlying(
            "S",
            Underlying::new(spot, "r").unwrap().with_dividend_curve("q"),
        )
        .with_volatility(
            "S",
            Volatility::flat(v).unwrap().with_day_count(dc).unwrap(),
        )
        .unwrap()
}

fn after(days: i32) -> Date {
    d("2026-03-16").add_days(days).unwrap()
}

fn american(kind: OptionKind, strike: f64, expiry: Date) -> AmericanOption {
    AmericanOption::new("S", kind, strike, expiry).unwrap()
}

#[test]
fn values_match_quantlib() {
    let text = include_str!("../../../fixtures/american_options.json");
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["quantlib_version"], "1.44.1");
    let cases = file["data"]["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 252);
    let compare = &|cases: &[Value]| {
        let mut worst = [0.0f64; 2];
        for case in cases {
            let get = |name: &str| num(&case[name]);
            let (rate, income) = (get("rate"), get("dividend_yield"));
            let market = market(100.0, rate, income, get("volatility"));
            let expiry = d(case["expiry"].as_str().unwrap());
            for (name, kind) in [("call", Call), ("put", Put)] {
                let option = american(kind, get("strike"), expiry);
                let engines = [AmericanEngine::default(), AmericanEngine::precise()];
                for (engine, worst) in engines.into_iter().zip(&mut worst) {
                    let npv = engine.price(&option, &market).unwrap().npv;
                    *worst = worst.max((npv - get(name)).abs() / get("strike"));
                }
            }
        }
        worst
    };
    let parts = std::thread::scope(|scope| {
        let start = |part| scope.spawn(move || compare(part));
        let threads: Vec<_> = cases.chunks(cases.len().div_ceil(4)).map(start).collect();
        let results = threads.into_iter().map(|t| t.join().unwrap());
        results.collect::<Vec<_>>()
    });
    let [worst, worst_precise] = parts
        .into_iter()
        .fold([0.0f64; 2], |a, b| [a[0].max(b[0]), a[1].max(b[1])]);
    assert!(worst < 3e-7, "{worst:e}");
    assert!(worst_precise < 2e-9, "{worst_precise:e}");
}

type Published = (OptionKind, f64, f64, f64, f64, f64, f64, f64);

const JU: [Published; 47] = [
    (Put, 35.0, 40.0, 0.0, 0.0488, 0.0833, 0.2, 0.006),
    (Put, 35.0, 40.0, 0.0, 0.0488, 0.3333, 0.2, 0.201),
    (Put, 35.0, 40.0, 0.0, 0.0488, 0.5833, 0.2, 0.433),
    (Put, 40.0, 40.0, 0.0, 0.0488, 0.0833, 0.2, 0.851),
    (Put, 40.0, 40.0, 0.0, 0.0488, 0.3333, 0.2, 1.576),
    (Put, 40.0, 40.0, 0.0, 0.0488, 0.5833, 0.2, 1.984),
    (Put, 45.0, 40.0, 0.0, 0.0488, 0.0833, 0.2, 5.0),
    (Put, 45.0, 40.0, 0.0, 0.0488, 0.3333, 0.2, 5.084),
    (Put, 45.0, 40.0, 0.0, 0.0488, 0.5833, 0.2, 5.26),
    (Put, 35.0, 40.0, 0.0, 0.0488, 0.0833, 0.3, 0.078),
    (Put, 35.0, 40.0, 0.0, 0.0488, 0.3333, 0.3, 0.697),
    (Put, 35.0, 40.0, 0.0, 0.0488, 0.5833, 0.3, 1.218),
    (Put, 40.0, 40.0, 0.0, 0.0488, 0.0833, 0.3, 1.309),
    (Put, 40.0, 40.0, 0.0, 0.0488, 0.3333, 0.3, 2.477),
    (Put, 40.0, 40.0, 0.0, 0.0488, 0.5833, 0.3, 3.161),
    (Put, 45.0, 40.0, 0.0, 0.0488, 0.0833, 0.3, 5.059),
    (Put, 45.0, 40.0, 0.0, 0.0488, 0.3333, 0.3, 5.699),
    (Put, 45.0, 40.0, 0.0, 0.0488, 0.5833, 0.3, 6.231),
    (Put, 35.0, 40.0, 0.0, 0.0488, 0.0833, 0.4, 0.247),
    (Put, 35.0, 40.0, 0.0, 0.0488, 0.3333, 0.4, 1.344),
    (Put, 35.0, 40.0, 0.0, 0.0488, 0.5833, 0.4, 2.15),
    (Put, 40.0, 40.0, 0.0, 0.0488, 0.0833, 0.4, 1.767),
    (Put, 40.0, 40.0, 0.0, 0.0488, 0.3333, 0.4, 3.381),
    (Put, 40.0, 40.0, 0.0, 0.0488, 0.5833, 0.4, 4.342),
    (Put, 45.0, 40.0, 0.0, 0.0488, 0.0833, 0.4, 5.288),
    (Put, 45.0, 40.0, 0.0, 0.0488, 0.3333, 0.4, 6.501),
    (Put, 45.0, 40.0, 0.0, 0.0488, 0.5833, 0.4, 7.367),
    (Call, 100.0, 80.0, 0.07, 0.03, 3.0, 0.2, 2.605),
    (Call, 100.0, 90.0, 0.07, 0.03, 3.0, 0.2, 5.182),
    (Call, 100.0, 100.0, 0.07, 0.03, 3.0, 0.2, 9.065),
    (Call, 100.0, 110.0, 0.07, 0.03, 3.0, 0.2, 14.43),
    (Call, 100.0, 120.0, 0.07, 0.03, 3.0, 0.2, 21.398),
    (Call, 100.0, 80.0, 0.07, 0.03, 3.0, 0.4, 11.336),
    (Call, 100.0, 90.0, 0.07, 0.03, 3.0, 0.4, 15.711),
    (Call, 100.0, 100.0, 0.07, 0.03, 3.0, 0.4, 20.76),
    (Call, 100.0, 110.0, 0.07, 0.03, 3.0, 0.4, 26.44),
    (Call, 100.0, 120.0, 0.07, 0.03, 3.0, 0.4, 32.709),
    (Call, 100.0, 80.0, 0.07, 1e-5, 3.0, 0.3, 5.552),
    (Call, 100.0, 90.0, 0.07, 1e-5, 3.0, 0.3, 8.868),
    (Call, 100.0, 100.0, 0.07, 1e-5, 3.0, 0.3, 13.158),
    (Call, 100.0, 110.0, 0.07, 1e-5, 3.0, 0.3, 18.458),
    (Call, 100.0, 120.0, 0.07, 1e-5, 3.0, 0.3, 24.786),
    (Call, 100.0, 80.0, 0.03, 0.07, 3.0, 0.3, 12.177),
    (Call, 100.0, 90.0, 0.03, 0.07, 3.0, 0.3, 17.411),
    (Call, 100.0, 100.0, 0.03, 0.07, 3.0, 0.3, 23.402),
    (Call, 100.0, 110.0, 0.03, 0.07, 3.0, 0.3, 30.028),
    (Call, 100.0, 120.0, 0.03, 0.07, 3.0, 0.3, 37.177),
];
/// `testFdValues`: N. Ju, "Pricing an American option by approximating its early
/// exercise boundary as a multipiece exponential function" (1998). These come from an
/// approximation: QuantLib allows a difference of 0.08, as here.
#[test]
fn published_values() {
    for (kind, strike, spot, q, r, years, v, expected) in JU {
        let option = american(kind, strike, after((years * 360.0f64).round() as i32));
        let npv = option
            .price(&market_in(DayCount::Actual360, spot, r, q, v))
            .unwrap()
            .npv;
        assert!(
            (npv - expected).abs() < 8e-2,
            "{npv} is not {expected}: {option:?} {v}"
        );
    }
}

/// The edge cases of `testQdAmericanEngines`, except for prices, strikes and times of
/// zero, which are not allowed here.
#[test]
fn extreme_values() {
    let text = include_str!("../../../fixtures/american_options.json");
    let file: Value = serde_json::from_str(text).unwrap();
    let cases = file["data"]["extremes"].as_array().unwrap();
    assert_eq!(cases.len(), 23);
    for case in cases {
        let get = |name: &str| num(&case[name]);
        let (spot, strike) = (get("spot"), get("strike"));
        let market = market(spot, get("rate"), get("dividend_yield"), get("volatility"));
        let kind = case["kind"].as_str().unwrap().parse().unwrap();
        let option = american(kind, strike, after(get("days") as i32));
        let ours = option.price(&market).unwrap();
        let precise = AmericanEngine::precise().price(&option, &market).unwrap();
        let gap = |value: OptionValue| (value.npv - get("npv")).abs();
        let rounding = 1e-15 * spot;
        assert!(
            gap(ours) < 5e-6 * strike.min(spot) + rounding,
            "{ours:?} {case}"
        );
        assert!(
            gap(precise) < 2e-8 * strike.min(spot) + rounding,
            "{precise:?} {case}"
        );
        assert!(ours.delta.is_finite() && ours.vega.is_finite() && ours.theta.is_finite());
    }
}

/// `testBaroneAdesiWhaleyValuesAtNonPositiveRate`: waiting is then best.
#[test]
fn nothing_is_gained_early_without_interest() {
    for r in [0.0, -1e-10, -0.05] {
        for q in [0.0, 0.04] {
            for spot in [70.0, 85.0, 100.0, 115.0, 130.0] {
                let market = market(spot, r, q, 0.3);
                let european = EuropeanOption::new("S", Put, 100.0, after(365)).unwrap();
                let ours = american(Put, 100.0, after(365)).price(&market).unwrap();
                let theirs = european.price(&market).unwrap();
                assert!((ours.npv - theirs.npv).abs() < 1e-12);
                assert!((ours.theta - theirs.theta).abs() < 1e-12);
            }
        }
    }
}

/// `testQdEnginesNotBelowExerciseValue`.
#[test]
fn never_below_the_exercise_value() {
    let cases = [
        (Call, 60.0, -0.10, 0.06, 0.4),
        (Call, 80.0, -0.05, 0.06, 0.2),
        (Put, 140.0, 0.06, 0.0, 0.2),
    ];
    for (kind, strike, r, q, v) in cases {
        let value = american(kind, strike, after(3653))
            .price(&market(100.0, r, q, v))
            .unwrap();
        assert!(
            value.npv >= 40.0f64.min((100.0 - strike).abs()),
            "{value:?}"
        );
    }
    // Deep in the money, exercise is best now.
    let value = american(Put, 140.0, after(365))
        .price(&market(50.0, 0.06, 0.0, 0.2))
        .unwrap();
    assert_eq!(
        (value.npv, value.delta, value.gamma, value.vega),
        (90.0, -1.0, 0.0, 0.0)
    );
    assert_eq!((value.theta, value.rho), (0.0, 0.0));
}

/// Rates at which exercise is best only between two prices. The option itself then uses
/// finite differences.
#[test]
fn two_boundaries_are_left_to_a_grid() {
    let market = market(100.0, -0.01, -0.03, 0.2);
    let option = american(Put, 100.0, after(365));
    let put = AmericanEngine::default().price(&option, &market);
    assert!(matches!(put, Err(Error::Unsupported(_))), "{put:?}");
    let tree = on_a_tree(Put, 100.0, 365, [-0.01, -0.03, -0.01, 0.2]);
    let npv = option.npv(&market).unwrap();
    assert!((npv - tree).abs() < 0.01, "{npv} is not {tree}");
    let call = american(Call, 100.0, after(365)).price(&market).unwrap();
    let european = EuropeanOption::new("S", Call, 100.0, after(365)).unwrap();
    assert!((call.npv - european.price(&market).unwrap().npv).abs() < 1e-12);
}

fn kinds() -> impl Strategy<Value = OptionKind> {
    prop_oneof![Just(Call), Just(Put)]
}

/// Value on a tree of prices, with the average of two trees to smooth it.
fn on_a_tree(kind: OptionKind, strike: f64, days: i32, [r, q, c, v]: [f64; 4]) -> f64 {
    let years = f64::from(days) / 365.0;
    let sign = if kind == Call { 1.0 } else { -1.0 };
    let tree = |n: i32| {
        let step = years / f64::from(n);
        let up = (v * step.sqrt()).exp();
        let chance = (((r - q) * step).exp() - 1.0 / up) / (up - 1.0 / up);
        let keep = (-c * step).exp();
        let gain = |i: i32, j: i32| sign * (100.0 * up.powi(2 * j - i) - strike);
        let mut values: Vec<f64> = (0..=n).map(|j| gain(n, j).max(0.0)).collect();
        for i in (0..n).rev() {
            for j in 0..=i {
                let k = j as usize;
                let wait = keep * (chance * values[k + 1] + (1.0 - chance) * values[k]);
                values[k] = wait.max(gain(i, j));
            }
        }
        values[0]
    };
    0.5 * (tree(250) + tree(251))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(60))]

    /// Also with a discount curve of its own, which QuantLib does not offer.
    #[test]
    fn values_match_a_tree(
        kind in kinds(), strike in 70.0f64..140.0, days in 30i32..1500, r in 0.0f64..0.1,
        q in 0.0f64..0.1, c in 0.0f64..0.1, v in 0.15f64..0.6,
    ) {
        let market = market(100.0, r, q, v);
        let today = market.as_of();
        let market = market.with_curve("c", flat(today, c, DayCount::Actual365Fixed));
        let option = american(kind, strike, after(days)).with_discount_curve("c");
        let npv = option.price(&market).unwrap().npv;
        let tree = on_a_tree(kind, strike, days, [r, q, c, v]);
        prop_assert!((npv - tree).abs() < 0.05, "{} is not {}", npv, tree);
    }

    #[test]
    fn greeks_match_differences(
        kind in kinds(), strike in 60.0f64..160.0, days in 5i32..2000, q in 0.0f64..0.08,
        r in 0.001f64..0.08, v in 0.08f64..0.8,
    ) {
        let today = d("2026-03-16");
        let option = american(kind, strike, after(days)).with_quantity(-1.0).unwrap();
        let price = |ds: f64, dv: f64, dr: f64, dq: f64| {
            let underlying = Underlying::new(100.0 + ds, "USD").unwrap();
            let market = Market::new(today)
                .with_curve("USD", flat(today, r + dr, DayCount::Actual365Fixed))
                .with_underlying("S", underlying.with_dividend_yield(q + dq).unwrap())
                .with_volatility("S", Volatility::flat(v + dv).unwrap()).unwrap();
            (option.price(&market).unwrap(), option.npv(&market).unwrap())
        };
        let (base, alone) = price(0.0, 0.0, 0.0, 0.0);
        prop_assert_eq!(base.npv, alone);
        // Greeks jump where exercise becomes best.
        let intrinsic = if kind == Call { 100.0 - strike } else { strike - 100.0 };
        prop_assume!(-base.npv - intrinsic > 1e-3);
        // Two forms of the boundary equation take over from each other where rates are this far
        // apart. Values then differ by about 1e-7, which a difference over a tiny move inflates.
        let variance = v * v * f64::from(days) / 365.0;
        let apart = (r - q).abs() * f64::from(days) / 365.0;
        prop_assume!((apart - 0.02 * variance).abs() > 1e-4 * f64::from(days) / 365.0);
        // The grid gives no exact derivative of its own iteration.
        let close = |ours: f64, up: f64, down: f64, h: f64, size: f64| {
            (ours - (up - down) / (2.0 * h)).abs() < 1e-4 * size
        };
        let (up, down) = (price(1e-3, 0.0, 0.0, 0.0).0, price(-1e-3, 0.0, 0.0, 0.0).0);
        prop_assert!(close(base.delta, up.npv, down.npv, 1e-3, 1.0), "delta");
        prop_assert!(close(base.gamma, up.delta, down.delta, 1e-3, 1.0), "gamma");
        let h = 1e-5;
        let (up, down) = (price(0.0, h, 0.0, 0.0).0.npv, price(0.0, -h, 0.0, 0.0).0.npv);
        prop_assert!(close(base.vega, up, down, h, 100.0), "vega {} {}", base.vega, (up - down) / (2.0 * h));
        let (up, down) = (price(0.0, 0.0, h, 0.0).0.npv, price(0.0, 0.0, -h, 0.0).0.npv);
        prop_assert!(close(base.rho, up, down, h, 100.0), "rho {} {}", base.rho, (up - down) / (2.0 * h));
        let (up, down) = (price(0.0, 0.0, 0.0, h).0.npv, price(0.0, 0.0, 0.0, -h).0.npv);
        prop_assert!(close(base.dividend_rho, up, down, h, 100.0), "dividend_rho");
    }

    /// A day less to expiry changes the value by a day of theta.
    #[test]
    fn theta_is_the_passing_of_time(
        kind in kinds(), strike in 80.0f64..125.0, days in 300i32..2000, v in 0.15f64..0.5,
    ) {
        let market = market(100.0, 0.04, 0.03, v);
        let at = |days| american(kind, strike, after(days)).price(&market).unwrap();
        let change = (at(days - 1).npv - at(days + 1).npv) / 2.0;
        let base = at(days);
        prop_assert!((base.theta / 365.0 - change).abs() < 1e-5, "{} {}", base.theta / 365.0, change);
    }

    #[test]
    fn volatility_is_recovered(
        kind in kinds(), strike in 70.0f64..140.0, days in 10i32..1500, v in 0.08f64..0.9,
        r in 0.0f64..0.08, q in 0.0f64..0.08,
    ) {
        let market = market(100.0, r, q, v);
        let option = american(kind, strike, after(days));
        let value = option.price(&market).unwrap();
        prop_assume!(value.vega > 0.1);
        let found = option.implied_volatility(&market, value.npv).unwrap();
        prop_assert!((found - v).abs() < 1e-9, "{} is not {}", found, v);
    }
}

#[test]
fn impossible_prices_are_errors() {
    let market = market(100.0, 0.05, 0.0, 0.2);
    let put = american(Put, 110.0, after(365));
    let implied = |price| put.implied_volatility(&market, price);
    for price in [-1.0, 5.0, 10.0, 110.5] {
        let failed = implied(price).unwrap_err();
        assert!(
            matches!(failed, Error::ImpossiblePrice(_)),
            "{price}: {failed}"
        );
    }
    assert!(matches!(implied(f64::NAN), Err(Error::InvalidInput(_))));
    let expired = american(Put, 110.0, market.as_of()).implied_volatility(&market, 11.0);
    assert!(matches!(expired, Err(Error::OutOfRange(_))));
    assert!(AmericanOption::new("S", Put, 0.0, after(1)).is_err());
}

/// Exercise of a currency option is settled on a spot date.
#[test]
fn currencies_and_curves_built_from_quotes() {
    let today = d("2026-03-16");
    let pair: FxPair = "EURUSD".parse().unwrap();
    let quotes = [
        ("1M", 0.0364),
        ("6M", 0.0361),
        ("1Y", 0.0355),
        ("2Y", 0.0348),
    ];
    let smile = [
        (
            d("2026-06-16"),
            vec![(1.1, 0.082), (1.17, 0.074), (1.25, 0.079)],
        ),
        (
            d("2027-03-16"),
            vec![(1.1, 0.085), (1.17, 0.077), (1.25, 0.081)],
        ),
    ];
    let market = Market::new(today)
        .with_ois_curve(OvernightIndex::Sofr, &quotes)
        .unwrap()
        .with_curve("EUR", flat(today, 0.021, DayCount::Actual365Fixed))
        .with_underlying("EURUSD", Underlying::fx(pair, 1.17, "EUR", "SOFR").unwrap())
        .with_volatility("EURUSD", Volatility::by_strike(&smile).unwrap())
        .unwrap();
    let expiry = d("2026-12-16");
    let option = AmericanOption::new("EURUSD", Put, 1.2, expiry).unwrap();
    let european = EuropeanOption::new("EURUSD", Put, 1.2, expiry).unwrap();
    let value = option.price(&market).unwrap();
    assert!(value.npv > european.price(&market).unwrap().npv + 1e-5);

    // Worth exercising now, for dollars on the spot date.
    let deep = AmericanOption::new("EURUSD", Put, 1.9, expiry)
        .unwrap()
        .price(&market)
        .unwrap();
    let start = pair.spot_date(today).unwrap();
    let discount = market.curve("SOFR").unwrap().discount(start).unwrap();
    assert!((deep.npv - discount * 0.73).abs() < 1e-14);

    for ((label, quote), slope) in quotes
        .into_iter()
        .zip(option.quote_sensitivities(&market, "SOFR").unwrap())
    {
        let moved = |by: f64| {
            option
                .npv(&market.with_quote("SOFR", label, quote + by).unwrap())
                .unwrap()
        };
        let difference = (moved(1e-5) - moved(-1e-5)) / 2e-5;
        assert!(
            (slope - difference).abs() < 1e-5,
            "{label}: {slope} is not {difference}"
        );
    }
    let vegas = option.volatility_sensitivities(&market).unwrap();
    assert!((vegas.iter().sum::<f64>() - value.vega).abs() < 0.02 * value.vega);
    let quotes = market.volatility_surface("EURUSD").unwrap().quotes();
    for ((label, quote), slope) in quotes.into_iter().zip(vegas) {
        let moved = |by: f64| {
            option
                .npv(
                    &market
                        .with_volatility_quote("EURUSD", &label, quote + by)
                        .unwrap(),
                )
                .unwrap()
        };
        let difference = (moved(1e-5) - moved(-1e-5)) / 2e-5;
        assert!(
            (slope - difference).abs() < 1e-5,
            "{label}: {slope} is not {difference}"
        );
    }
    let book = [option.clone(), option.with_quantity(-2.0).unwrap()];
    assert_eq!(
        price_many(&book, &market).unwrap(),
        [value.npv, -2.0 * value.npv]
    );
}

#[test]
fn the_last_day_and_the_days_after() {
    let market = market(100.0, 0.05, 0.0, 0.2);
    let today = market.as_of();
    let last = american(Put, 110.0, today).price(&market).unwrap();
    assert!((last.npv - 10.0).abs() < 1e-13 && last.theta == 0.0);
    assert_eq!(
        american(Call, 110.0, today).price(&market).unwrap().npv,
        0.0
    );
    let before = today.add_days(-1).unwrap();
    assert_eq!(
        american(Put, 110.0, before).price(&market).unwrap(),
        OptionValue::default()
    );
}

/// A forward equal to the strike is no special case.
#[test]
fn greeks_are_smooth_at_the_money() {
    let expiry = after(365);
    for kind in [Call, Put] {
        let option = american(kind, 100.0, expiry);
        let knock = Barrier::below(80.0).unwrap();
        let starts = BarrierOption::new("S", kind, 100.0, expiry, Knock::In, knock).unwrap();
        let delta = |spot| {
            let market = market(spot, 0.04, 0.04, 0.2);
            [
                option.price(&market).unwrap().delta,
                starts.price(&market).unwrap().delta,
            ]
        };
        let (at, above) = (delta(100.0), delta(100.0 + 1e-6));
        for (a, b) in at.into_iter().zip(above) {
            assert!((a - b).abs() < 1e-6, "{a} is not {b}");
        }
    }
}
