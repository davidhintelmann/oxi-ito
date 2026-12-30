// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/barrieroption.cpp,
// test-suite/doublebarrieroption.cpp and test-suite/digitaloption.cpp
// Copyright (C) 2003 Neil Firth
// Copyright (C) 2003 RiskMap srl
// Copyright (C) 2003, 2004 Ferdinando Ametrano
// Copyright (C) 2003, 2004, 2005, 2007, 2008 StatPro Italia srl
// Copyright (C) 2013 Yue Tian
// Copyright (C) 2014, 2015 Thema Consulting SA
// Other cases read their expected values from
// fixtures/digital_and_barrier_options.json.

//! Digital, touch and barrier options.
//!
//! Cases of QuantLib's suites left out, with the reason:
//!
//! - American exercise, `testDividendBarrierOption`,
//!   `testDividendBarrierOptionWithDividendsPastMaturity`: finite differences and cash
//!   dividends come later in this milestone
//! - `testLocalVolAndHestonComparison`: local volatility comes later in this
//!   milestone, and Heston's model in the next
//! - `testVannaVolga...`, `testPerturbativeOrder...`: methods not covered
//! - Binomial and Monte Carlo engines, `testMCCashAtHit`: not part of this milestone
//! - `testImpliedVolatility`: a barrier option can have the same price at two
//!   volatilities, so none is offered
//! - `testGapEuropeanValues`: a gap option is an ordinary and a digital option
//! - `AnalyticDoubleBarrierBinaryEngine` with one level that pays and one that ends
//!   the option: only the sum of both is offered, as a touch option with two levels
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use std::sync::Arc;

use oxi_ito::Knock::{In, Out};
use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    Barrier, BarrierOption, CustomVolatility, Date, DayCount, DigitalOption, DiscountCurve,
    EuropeanOption, FiniteDifferenceEngine, FxPair, Instrument, Knock, Market, OptionKind,
    OptionValue, OvernightIndex, Payout, PricingEngine, TouchOption, Underlying, Volatility,
    price_many,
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

fn market(spot: f64, r: f64, q: f64, v: f64, dc: DayCount) -> Market {
    let today = d("2026-03-16");
    let volatility = Volatility::flat(v).unwrap().with_day_count(dc).unwrap();
    Market::new(today)
        .with_curve("r", flat(today, r, dc))
        .with_curve("q", flat(today, q, dc))
        .with_underlying(
            "S",
            Underlying::new(spot, "r").unwrap().with_dividend_curve("q"),
        )
        .with_volatility("S", volatility)
        .unwrap()
}

/// As in QuantLib's tests: every time in ACT/360, rounded to whole days.
fn after(years: f64) -> Date {
    d("2026-03-16")
        .add_days((years * 360.0).round() as i32)
        .unwrap()
}

fn levels(lower: Option<f64>, upper: Option<f64>) -> Barrier {
    match (lower, upper) {
        (Some(l), Some(u)) => Barrier::outside(l, u),
        (Some(l), None) => Barrier::below(l),
        (None, Some(u)) => Barrier::above(u),
        (None, None) => unreachable!("no level"),
    }
    .unwrap()
}

#[test]
fn values_match_quantlib() {
    let text = include_str!("../../../fixtures/digital_and_barrier_options.json");
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["quantlib_version"], "1.44.1");
    let data = &file["data"];
    let rows = |name: &str| data[name].as_array().unwrap();
    let markets: Vec<Market> = rows("markets")
        .iter()
        .map(|m| {
            let get = |name: &str| num(&m[name]);
            let (r, q, v) = (get("rate"), get("dividend_yield"), get("volatility"));
            market(100.0, r, q, v, DayCount::Actual365Fixed)
        })
        .collect();
    let at = |case: &Value| &markets[case["market"].as_u64().unwrap() as usize];
    let expiry = |case: &Value| d(case["expiry"].as_str().unwrap());
    let kind = |case: &Value| case["kind"].as_str().unwrap().parse().unwrap();
    let payout = |case: &Value| case["payout"].as_f64().map_or(Payout::Asset, Payout::Cash);
    let barrier = |case: &Value| levels(case["lower"].as_f64(), case["upper"].as_f64());
    let check = |case: &Value, name: &str, ours: f64, size: f64| {
        let theirs = num(&case[name]);
        let gap = (ours - theirs).abs();
        assert!(
            gap <= 1e-12 * size,
            "{name}: {ours} is not {theirs} in {case}"
        );
    };

    assert_eq!(rows("digitals").len(), 144);
    for case in rows("digitals") {
        let (strike, payout) = (num(&case["strike"]), payout(case));
        let option = DigitalOption::new("S", kind(case), strike, expiry(case), payout).unwrap();
        let value = option.price(at(case)).unwrap();
        check(case, "npv", value.npv, 100.0);
        check(case, "delta", value.delta, 10.0);
        check(case, "gamma", value.gamma, 10.0);
        check(case, "vega", value.vega, 1000.0);
        check(case, "theta", value.theta, 1000.0);
        check(case, "rho", value.rho, 1000.0);
        check(case, "dividend_rho", value.dividend_rho, 1000.0);
    }
    assert_eq!(rows("touches").len(), 132);
    let mut missing = 0;
    for case in rows("touches") {
        let (barrier, expiry, payout) = (barrier(case), expiry(case), payout(case));
        let one = TouchOption::one_touch("S", barrier, expiry, payout).unwrap();
        let none = TouchOption::no_touch("S", barrier, expiry, payout).unwrap();
        let npv = |option: &TouchOption| option.price(at(case)).unwrap().npv;
        if case["one_touch"].is_null() {
            // QuantLib has no value here. The interest is small, so the value lies
            // close to that of a payment at expiry, and below it at a negative rate.
            missing += 1;
            let later = npv(&one.clone().paid_at_expiry());
            assert!(npv(&one) <= later && npv(&one) > 0.98 * later, "{case}");
        } else {
            // QuantLib stops its series for two levels before it is as precise.
            let two = case["lower"].is_f64() && case["upper"].is_f64();
            check(case, "one_touch", npv(&one), if two { 1e4 } else { 100.0 });
        }
        check(
            case,
            "one_touch_at_expiry",
            npv(&one.paid_at_expiry()),
            100.0,
        );
        check(case, "no_touch", npv(&none), 100.0);
    }
    assert_eq!(missing, 16);
    assert_eq!(rows("barriers").len(), 1440);
    for case in rows("barriers") {
        let knock = case["knock"].as_str().unwrap().parse().unwrap();
        let strike = num(&case["strike"]);
        let option =
            BarrierOption::new("S", kind(case), strike, expiry(case), knock, barrier(case));
        let option = option.unwrap().with_rebate(num(&case["rebate"])).unwrap();
        check(case, "npv", option.price(at(case)).unwrap().npv, 100.0);
    }
}

/// Barrier, below the spot price or not, rebate, kind, strike, volatility and value.
const HAUG: [(Knock, f64, bool, OptionKind, f64, f64, f64); 72] = [
    (Out, 95.0, true, Call, 90.0, 0.25, 9.0246),
    (Out, 95.0, true, Call, 100.0, 0.25, 6.7924),
    (Out, 95.0, true, Call, 110.0, 0.25, 4.8759),
    (Out, 100.0, true, Call, 90.0, 0.25, 3.0),
    (Out, 100.0, true, Call, 100.0, 0.25, 3.0),
    (Out, 100.0, true, Call, 110.0, 0.25, 3.0),
    (Out, 105.0, false, Call, 90.0, 0.25, 2.6789),
    (Out, 105.0, false, Call, 100.0, 0.25, 2.358),
    (Out, 105.0, false, Call, 110.0, 0.25, 2.3453),
    (In, 95.0, true, Call, 90.0, 0.25, 7.7627),
    (In, 95.0, true, Call, 100.0, 0.25, 4.0109),
    (In, 95.0, true, Call, 110.0, 0.25, 2.0576),
    (In, 100.0, true, Call, 90.0, 0.25, 13.8333),
    (In, 100.0, true, Call, 100.0, 0.25, 7.8494),
    (In, 100.0, true, Call, 110.0, 0.25, 3.9795),
    (In, 105.0, false, Call, 90.0, 0.25, 14.1112),
    (In, 105.0, false, Call, 100.0, 0.25, 8.4482),
    (In, 105.0, false, Call, 110.0, 0.25, 4.591),
    (Out, 95.0, true, Call, 90.0, 0.3, 8.8334),
    (Out, 95.0, true, Call, 100.0, 0.3, 7.0285),
    (Out, 95.0, true, Call, 110.0, 0.3, 5.4137),
    (Out, 100.0, true, Call, 90.0, 0.3, 3.0),
    (Out, 100.0, true, Call, 100.0, 0.3, 3.0),
    (Out, 100.0, true, Call, 110.0, 0.3, 3.0),
    (Out, 105.0, false, Call, 90.0, 0.3, 2.6341),
    (Out, 105.0, false, Call, 100.0, 0.3, 2.4389),
    (Out, 105.0, false, Call, 110.0, 0.3, 2.4315),
    (In, 95.0, true, Call, 90.0, 0.3, 9.0093),
    (In, 95.0, true, Call, 100.0, 0.3, 5.137),
    (In, 95.0, true, Call, 110.0, 0.3, 2.8517),
    (In, 100.0, true, Call, 90.0, 0.3, 14.8816),
    (In, 100.0, true, Call, 100.0, 0.3, 9.2045),
    (In, 100.0, true, Call, 110.0, 0.3, 5.3043),
    (In, 105.0, false, Call, 90.0, 0.3, 15.2098),
    (In, 105.0, false, Call, 100.0, 0.3, 9.7278),
    (In, 105.0, false, Call, 110.0, 0.3, 5.835),
    (Out, 95.0, true, Put, 90.0, 0.25, 2.2798),
    (Out, 95.0, true, Put, 100.0, 0.25, 2.2947),
    (Out, 95.0, true, Put, 110.0, 0.25, 2.6252),
    (Out, 100.0, true, Put, 90.0, 0.25, 3.0),
    (Out, 100.0, true, Put, 100.0, 0.25, 3.0),
    (Out, 100.0, true, Put, 110.0, 0.25, 3.0),
    (Out, 105.0, false, Put, 90.0, 0.25, 3.776),
    (Out, 105.0, false, Put, 100.0, 0.25, 5.4932),
    (Out, 105.0, false, Put, 110.0, 0.25, 7.5187),
    (In, 95.0, true, Put, 90.0, 0.25, 2.9586),
    (In, 95.0, true, Put, 100.0, 0.25, 6.5677),
    (In, 95.0, true, Put, 110.0, 0.25, 11.9752),
    (In, 100.0, true, Put, 90.0, 0.25, 2.2845),
    (In, 100.0, true, Put, 100.0, 0.25, 5.9085),
    (In, 100.0, true, Put, 110.0, 0.25, 11.6465),
    (In, 105.0, false, Put, 90.0, 0.25, 1.4653),
    (In, 105.0, false, Put, 100.0, 0.25, 3.3721),
    (In, 105.0, false, Put, 110.0, 0.25, 7.0846),
    (Out, 95.0, true, Put, 90.0, 0.3, 2.417),
    (Out, 95.0, true, Put, 100.0, 0.3, 2.4258),
    (Out, 95.0, true, Put, 110.0, 0.3, 2.6246),
    (Out, 100.0, true, Put, 90.0, 0.3, 3.0),
    (Out, 100.0, true, Put, 100.0, 0.3, 3.0),
    (Out, 100.0, true, Put, 110.0, 0.3, 3.0),
    (Out, 105.0, false, Put, 90.0, 0.3, 4.2293),
    (Out, 105.0, false, Put, 100.0, 0.3, 5.8032),
    (Out, 105.0, false, Put, 110.0, 0.3, 7.5649),
    (In, 95.0, true, Put, 90.0, 0.3, 3.8769),
    (In, 95.0, true, Put, 100.0, 0.3, 7.7989),
    (In, 95.0, true, Put, 110.0, 0.3, 13.3078),
    (In, 100.0, true, Put, 90.0, 0.3, 3.3328),
    (In, 100.0, true, Put, 100.0, 0.3, 7.2636),
    (In, 100.0, true, Put, 110.0, 0.3, 12.9713),
    (In, 105.0, false, Put, 90.0, 0.3, 2.0658),
    (In, 105.0, false, Put, 100.0, 0.3, 4.4226),
    (In, 105.0, false, Put, 110.0, 0.3, 8.3686),
];
const BABSIRI: [(bool, f64, f64, f64, f64); 10] = [
    (true, 0.1, 100.0, 90.0, 0.07187),
    (true, 0.15, 100.0, 90.0, 0.60638),
    (true, 0.2, 100.0, 90.0, 1.64005),
    (true, 0.25, 100.0, 90.0, 2.98495),
    (true, 0.3, 100.0, 90.0, 4.50952),
    (false, 0.1, 100.0, 110.0, 4.79148),
    (false, 0.15, 100.0, 110.0, 7.08268),
    (false, 0.2, 100.0, 110.0, 9.11008),
    (false, 0.25, 100.0, 110.0, 11.06148),
    (false, 0.3, 100.0, 110.0, 12.98351),
];
type Published = (f64, OptionKind, f64, bool, Knock, f64, f64, f64);

const LOW: [Published; 40] = [
    (105.0, Put, 107.0, false, Out, 0.03, 0.01, 3.0),
    (109.0, Put, 107.0, false, Out, 0.03, 0.01, 7.0),
    (100.0, Put, 107.0, false, Out, 0.03, 0.01, 0.0),
    (99.0, Put, 101.0, false, Out, 0.03, 0.01, 4.0),
    (105.0, Put, 101.0, false, Out, 0.03, 0.01, 4.0),
    (105.0, Call, 107.0, false, Out, 0.03, 0.01, 0.0),
    (109.0, Call, 107.0, false, Out, 0.03, 0.01, 0.0),
    (100.0, Call, 107.0, false, Out, 0.03, 0.01, 2.0),
    (105.0, Call, 101.0, false, Out, 0.03, 0.01, 4.0),
    (99.0, Call, 101.0, false, Out, 0.03, 0.01, 4.0),
    (105.0, Put, 107.0, false, In, 0.03, 0.0, 4.0),
    (109.0, Put, 107.0, false, In, 0.03, 0.0, 4.0),
    (105.0, Put, 101.0, false, In, 0.03, 0.0, 2.0),
    (100.0, Put, 101.0, false, In, 0.03, 0.0, 0.0),
    (102.0, Put, 101.0, false, In, 0.03, 0.0, 0.0),
    (105.0, Call, 107.0, false, In, 0.03, 0.0, 4.0),
    (109.0, Call, 107.0, false, In, 0.03, 0.0, 4.0),
    (105.0, Call, 101.0, false, In, 0.03, 0.0, 0.0),
    (100.0, Call, 101.0, false, In, 0.03, 0.0, 3.0),
    (102.0, Call, 101.0, false, In, 0.03, 0.0, 1.0),
    (91.0, Put, 93.0, true, Out, 0.01, 0.03, 0.0),
    (95.0, Put, 93.0, true, Out, 0.01, 0.03, 0.0),
    (100.0, Put, 93.0, true, Out, 0.01, 0.03, 2.0),
    (97.0, Put, 99.0, true, Out, 0.01, 0.03, 4.0),
    (101.0, Put, 99.0, true, Out, 0.01, 0.03, 4.0),
    (91.0, Call, 93.0, true, Out, 0.01, 0.03, 7.0),
    (95.0, Call, 93.0, true, Out, 0.01, 0.03, 3.0),
    (100.0, Call, 93.0, true, Out, 0.01, 0.03, 0.0),
    (95.0, Call, 99.0, true, Out, 0.01, 0.03, 4.0),
    (101.0, Call, 99.0, true, Out, 0.01, 0.03, 4.0),
    (91.0, Put, 93.0, true, In, 0.01, 0.04, 4.0),
    (95.0, Put, 93.0, true, In, 0.01, 0.04, 4.0),
    (100.0, Put, 99.0, true, In, 0.01, 0.04, 3.0),
    (95.0, Put, 99.0, true, In, 0.01, 0.04, 0.0),
    (95.0, Put, 99.0, true, In, 0.01, 0.04, 0.0),
    (91.0, Call, 93.0, true, In, 0.01, 0.04, 4.0),
    (95.0, Call, 93.0, true, In, 0.01, 0.04, 4.0),
    (98.0, Call, 99.0, true, In, 0.01, 0.04, 0.0),
    (100.0, Call, 99.0, true, In, 0.01, 0.04, 0.0),
    (95.0, Call, 99.0, true, In, 0.01, 0.04, 2.0),
];
const DOUBLE: [(Knock, f64, f64, OptionKind, f64, f64, f64); 90] = [
    (Out, 50.0, 150.0, Call, 0.25, 0.15, 4.3515),
    (Out, 50.0, 150.0, Call, 0.25, 0.25, 6.1644),
    (Out, 50.0, 150.0, Call, 0.25, 0.35, 7.0373),
    (Out, 50.0, 150.0, Call, 0.5, 0.15, 6.9853),
    (Out, 50.0, 150.0, Call, 0.5, 0.25, 7.9336),
    (Out, 50.0, 150.0, Call, 0.5, 0.35, 6.5088),
    (Out, 60.0, 140.0, Call, 0.25, 0.15, 4.3505),
    (Out, 60.0, 140.0, Call, 0.25, 0.25, 5.85),
    (Out, 60.0, 140.0, Call, 0.25, 0.35, 5.7726),
    (Out, 60.0, 140.0, Call, 0.5, 0.15, 6.8082),
    (Out, 60.0, 140.0, Call, 0.5, 0.25, 6.3383),
    (Out, 60.0, 140.0, Call, 0.5, 0.35, 4.3841),
    (Out, 70.0, 130.0, Call, 0.25, 0.15, 4.3139),
    (Out, 70.0, 130.0, Call, 0.25, 0.25, 4.8293),
    (Out, 70.0, 130.0, Call, 0.25, 0.35, 3.7765),
    (Out, 70.0, 130.0, Call, 0.5, 0.15, 5.9697),
    (Out, 70.0, 130.0, Call, 0.5, 0.25, 4.0004),
    (Out, 70.0, 130.0, Call, 0.5, 0.35, 2.2563),
    (Out, 80.0, 120.0, Call, 0.25, 0.15, 3.7516),
    (Out, 80.0, 120.0, Call, 0.25, 0.25, 2.6387),
    (Out, 80.0, 120.0, Call, 0.25, 0.35, 1.4903),
    (Out, 80.0, 120.0, Call, 0.5, 0.15, 3.5805),
    (Out, 80.0, 120.0, Call, 0.5, 0.25, 1.5098),
    (Out, 80.0, 120.0, Call, 0.5, 0.35, 0.5635),
    (Out, 90.0, 110.0, Call, 0.25, 0.15, 1.2055),
    (Out, 90.0, 110.0, Call, 0.25, 0.25, 0.3098),
    (Out, 90.0, 110.0, Call, 0.25, 0.35, 0.0477),
    (Out, 90.0, 110.0, Call, 0.5, 0.15, 0.5537),
    (Out, 90.0, 110.0, Call, 0.5, 0.25, 0.0441),
    (Out, 90.0, 110.0, Call, 0.5, 0.35, 0.0011),
    (Out, 50.0, 150.0, Put, 0.25, 0.15, 1.8825),
    (Out, 50.0, 150.0, Put, 0.25, 0.25, 3.7855),
    (Out, 50.0, 150.0, Put, 0.25, 0.35, 5.7191),
    (Out, 50.0, 150.0, Put, 0.5, 0.15, 2.1374),
    (Out, 50.0, 150.0, Put, 0.5, 0.25, 4.7033),
    (Out, 50.0, 150.0, Put, 0.5, 0.35, 7.1683),
    (Out, 60.0, 140.0, Put, 0.25, 0.15, 1.8825),
    (Out, 60.0, 140.0, Put, 0.25, 0.25, 3.7845),
    (Out, 60.0, 140.0, Put, 0.25, 0.35, 5.606),
    (Out, 60.0, 140.0, Put, 0.5, 0.15, 2.1374),
    (Out, 60.0, 140.0, Put, 0.5, 0.25, 4.6236),
    (Out, 60.0, 140.0, Put, 0.5, 0.35, 6.1062),
    (Out, 70.0, 130.0, Put, 0.25, 0.15, 1.8825),
    (Out, 70.0, 130.0, Put, 0.25, 0.25, 3.7014),
    (Out, 70.0, 130.0, Put, 0.25, 0.35, 4.6472),
    (Out, 70.0, 130.0, Put, 0.5, 0.15, 2.1325),
    (Out, 70.0, 130.0, Put, 0.5, 0.25, 3.8944),
    (Out, 70.0, 130.0, Put, 0.5, 0.35, 3.5868),
    (Out, 80.0, 120.0, Put, 0.25, 0.15, 1.86),
    (Out, 80.0, 120.0, Put, 0.25, 0.25, 2.6866),
    (Out, 80.0, 120.0, Put, 0.25, 0.35, 2.0719),
    (Out, 80.0, 120.0, Put, 0.5, 0.15, 1.8883),
    (Out, 80.0, 120.0, Put, 0.5, 0.25, 1.7851),
    (Out, 80.0, 120.0, Put, 0.5, 0.35, 0.8244),
    (Out, 90.0, 110.0, Put, 0.25, 0.15, 0.9473),
    (Out, 90.0, 110.0, Put, 0.25, 0.25, 0.3449),
    (Out, 90.0, 110.0, Put, 0.25, 0.35, 0.0578),
    (Out, 90.0, 110.0, Put, 0.5, 0.15, 0.4555),
    (Out, 90.0, 110.0, Put, 0.5, 0.25, 0.0491),
    (Out, 90.0, 110.0, Put, 0.5, 0.35, 0.0013),
    (In, 50.0, 150.0, Call, 0.25, 0.15, 0.0),
    (In, 50.0, 150.0, Call, 0.25, 0.25, 0.09),
    (In, 50.0, 150.0, Call, 0.25, 0.35, 1.1537),
    (In, 50.0, 150.0, Call, 0.5, 0.15, 0.0292),
    (In, 50.0, 150.0, Call, 0.5, 0.25, 1.6487),
    (In, 50.0, 150.0, Call, 0.5, 0.35, 5.7321),
    (In, 60.0, 140.0, Call, 0.25, 0.15, 0.001),
    (In, 60.0, 140.0, Call, 0.25, 0.25, 0.4045),
    (In, 60.0, 140.0, Call, 0.25, 0.35, 2.4184),
    (In, 60.0, 140.0, Call, 0.5, 0.15, 0.2062),
    (In, 60.0, 140.0, Call, 0.5, 0.25, 3.2439),
    (In, 60.0, 140.0, Call, 0.5, 0.35, 7.8569),
    (In, 70.0, 130.0, Call, 0.25, 0.15, 0.0376),
    (In, 70.0, 130.0, Call, 0.25, 0.25, 1.4252),
    (In, 70.0, 130.0, Call, 0.25, 0.35, 4.4145),
    (In, 70.0, 130.0, Call, 0.5, 0.15, 1.0447),
    (In, 70.0, 130.0, Call, 0.5, 0.25, 5.5818),
    (In, 70.0, 130.0, Call, 0.5, 0.35, 9.9846),
    (In, 80.0, 120.0, Call, 0.25, 0.15, 0.5999),
    (In, 80.0, 120.0, Call, 0.25, 0.25, 3.6158),
    (In, 80.0, 120.0, Call, 0.25, 0.35, 6.7007),
    (In, 80.0, 120.0, Call, 0.5, 0.15, 3.434),
    (In, 80.0, 120.0, Call, 0.5, 0.25, 8.0724),
    (In, 80.0, 120.0, Call, 0.5, 0.35, 11.6774),
    (In, 90.0, 110.0, Call, 0.25, 0.15, 3.146),
    (In, 90.0, 110.0, Call, 0.25, 0.25, 5.9447),
    (In, 90.0, 110.0, Call, 0.25, 0.35, 8.1432),
    (In, 90.0, 110.0, Call, 0.5, 0.15, 6.4608),
    (In, 90.0, 110.0, Call, 0.5, 0.25, 9.5382),
    (In, 90.0, 110.0, Call, 0.5, 0.35, 12.2398),
];
fn one_level(level: f64, below: bool) -> Barrier {
    let made = if below {
        Barrier::below(level)
    } else {
        Barrier::above(level)
    };
    made.unwrap()
}

/// `testHaugValues` and `testBabsiriValues`: E. G. Haug, "Option pricing formulas"
/// (1998), and S. Babsiri and N. Noel, "Simulating path-dependent options" (1998).
#[test]
fn published_values_with_one_barrier() {
    for (knock, level, below, kind, strike, v, expected) in HAUG {
        let option = BarrierOption::new(
            "S",
            kind,
            strike,
            after(0.5),
            knock,
            one_level(level, below),
        );
        let option = option.unwrap().with_rebate(3.0).unwrap();
        let market = market(100.0, 0.08, 0.04, v, DayCount::Actual360);
        let npv = option.price(&market).unwrap().npv;
        assert!(
            (npv - expected).abs() <= 1e-4,
            "{npv} is not {expected}: {option:?}"
        );
    }
    for (below, v, strike, level, expected) in BABSIRI {
        let option = BarrierOption::new("S", Call, strike, after(1.0), In, one_level(level, below));
        let market = market(100.0, 0.05, 0.02, v, DayCount::Actual360);
        let npv = option.unwrap().price(&market).unwrap().npv;
        assert!((npv - expected).abs() <= 1e-5, "{npv} is not {expected}");
    }
    // `testBeagleholeValues`
    let option = BarrierOption::new("S", Call, 50.0, after(1.0), Out, one_level(45.0, true));
    let market = market(50.0, 1.1f64.ln(), 0.0, 0.5, DayCount::Actual360);
    assert!((option.unwrap().price(&market).unwrap().npv - 5.477).abs() <= 1e-3);
}

/// `testEuropeanHaugValues`, from the second edition of Haug's book (2007).
#[test]
fn published_values_with_two_barriers() {
    for (knock, lower, upper, kind, t, v, expected) in DOUBLE {
        let barrier = Barrier::outside(lower, upper).unwrap();
        let option = BarrierOption::new("S", kind, 100.0, after(t), knock, barrier).unwrap();
        let market = market(100.0, 0.1, 0.0, v, DayCount::Actual360);
        let npv = option.price(&market).unwrap().npv;
        assert!(
            (npv - expected).abs() <= 1e-4,
            "{npv} is not {expected}: {option:?}"
        );
    }
}

/// `testCashOrNothingEuropeanValues` and the others of its kind, from Haug's book.
#[test]
fn published_digital_values() {
    let digital = |kind, strike, spot, q, r, t, v, payout, expected: f64| {
        let option = DigitalOption::new("S", kind, strike, after(t), payout).unwrap();
        let market = market(spot, r, q, v, DayCount::Actual360);
        assert!((option.price(&market).unwrap().npv - expected).abs() <= 1e-4);
    };
    digital(
        Put,
        80.0,
        100.0,
        0.06,
        0.06,
        0.75,
        0.35,
        Payout::Cash(10.0),
        2.6710,
    );
    digital(
        Put,
        65.0,
        70.0,
        0.05,
        0.07,
        0.5,
        0.27,
        Payout::Asset,
        20.2069,
    );

    // Payout, spot, dividend yield, value if paid on a touch, at expiry, and
    // without a touch.
    let cash = Payout::Cash(15.0);
    let later = (-0.05f64).exp();
    let cases = [
        (
            cash,
            105.0,
            true,
            0.0,
            Some(9.7264),
            Some(9.3604),
            Some(4.9081),
        ),
        (
            cash,
            95.0,
            false,
            0.0,
            Some(11.6553),
            Some(11.2223),
            Some(3.0461),
        ),
        (
            cash,
            105.0,
            false,
            0.0,
            Some(15.0),
            Some(15.0 * later),
            None,
        ),
        (cash, 95.0, true, 0.0, Some(15.0), Some(15.0 * later), None),
        (cash, 105.0, true, 0.2, Some(12.2715), None, None),
        (cash, 95.0, false, 0.2, Some(8.9109), None, None),
        (
            Payout::Asset,
            105.0,
            true,
            0.0,
            Some(64.8426),
            Some(64.8426),
            Some(40.1574),
        ),
        (
            Payout::Asset,
            95.0,
            false,
            0.0,
            Some(77.7017),
            Some(77.7017),
            Some(17.2983),
        ),
        (
            Payout::Asset,
            105.0,
            true,
            0.01,
            Some(65.7811),
            Some(65.5291),
            None,
        ),
        (
            Payout::Asset,
            95.0,
            false,
            0.01,
            Some(76.8858),
            Some(76.5951),
            None,
        ),
        (
            Payout::Asset,
            105.0,
            false,
            0.01,
            Some(105.0),
            Some(105.0 * (-0.005f64).exp()),
            None,
        ),
        (
            Payout::Asset,
            95.0,
            true,
            0.01,
            Some(95.0),
            Some(95.0 * (-0.005f64).exp()),
            None,
        ),
    ];
    for (payout, spot, below, q, now, at_expiry, untouched) in cases {
        let market = market(spot, 0.1, q, 0.2, DayCount::Actual360);
        let (barrier, expiry) = (one_level(100.0, below), after(0.5));
        let one = TouchOption::one_touch("S", barrier, expiry, payout).unwrap();
        let none = TouchOption::no_touch("S", barrier, expiry, payout).unwrap();
        let options = [
            (one.clone(), now),
            (one.paid_at_expiry(), at_expiry),
            (none, untouched),
        ];
        for (option, expected) in options {
            let npv = option.price(&market).unwrap().npv;
            if let Some(expected) = expected {
                assert!(
                    (npv - expected).abs() <= 1e-4,
                    "{npv} is not {expected}: {option:?}"
                );
            }
        }
    }
}

/// `testPutCallSymmetry`: a call on a price is a put on its inverse.
#[test]
fn puts_and_calls_mirror_each_other() {
    let puts = market(100.0, 0.0, 0.01, 0.25, DayCount::Actual360);
    let calls = market(100.0, 0.01, 0.0, 0.25, DayCount::Actual360);
    for (level, below) in [(95.0, true), (120.0, false)] {
        for strike in [90.0, 95.0, 100.0, 105.0, 110.0] {
            let value = |kind, strike, level, below, market: &Market| {
                let barrier = one_level(level, below);
                let option = BarrierOption::new("S", kind, strike, after(1.0), Out, barrier);
                option.unwrap().price(market).unwrap().npv
            };
            let call = value(Call, strike, level, below, &calls);
            let put = value(Put, 1e4 / strike, 1e4 / level, !below, &puts);
            assert!((put - 100.0 / strike * call).abs() < 1e-12);
        }
    }
}

/// `testLowVolatility` and `testCashAtHitOrNothingAmericanLowVolatility`.
#[test]
fn almost_no_volatility() {
    let today = d("2026-03-16");
    let expiry = today.add_days(365).unwrap();
    for v in [1e-7, 1e-14, 1e-4] {
        for (strike, kind, level, below, knock, r, q, expected) in LOW {
            let option =
                BarrierOption::new("S", kind, strike, expiry, knock, one_level(level, below));
            let option = option.unwrap().with_rebate(4.0).unwrap();
            let market = market(100.0, r, q, v, DayCount::Actual365Fixed);
            let value = option.price(&market).unwrap();
            assert!(
                (value.npv - expected).abs() <= 0.5,
                "{value:?} is not {expected}: {option:?}"
            );
            assert!(value.delta.is_finite() && value.gamma.is_finite());
        }
    }
    // The price rises by 3% over the year, so it passes 101 after a third of it.
    for v in [1e-14, 1e-6, 1e-4] {
        let market = market(100.0, 0.03, 0.0, v, DayCount::Actual365Fixed);
        let barrier = Barrier::above(101.0).unwrap();
        let touch = TouchOption::one_touch("S", barrier, expiry, Payout::Cash(1.0)).unwrap();
        let npv = touch.price(&market).unwrap().npv;
        assert!((npv - 1.0 / 1.01).abs() < 1e-6, "{npv}");
    }
}

fn kinds() -> impl Strategy<Value = OptionKind> {
    prop_oneof![Just(Call), Just(Put)]
}

/// Lower and upper level around 100: one of them, or both.
fn barriers() -> impl Strategy<Value = Barrier> {
    let far = (60.0f64..99.0, 101.0f64..160.0, 0..6, any::<bool>());
    far.prop_map(|(lower, upper, sides, daily)| {
        let barrier = match sides {
            0 | 1 => levels(Some(lower), None),
            2 | 3 => levels(None, Some(upper)),
            _ => levels(Some(lower), Some(upper)),
        };
        if daily {
            barrier.watched_daily()
        } else {
            barrier
        }
    })
}

/// A volatility at 100, and its slope.
#[derive(Debug)]
struct Straight(f64, f64);

impl CustomVolatility for Straight {
    fn volatility(&self, _: f64, strike: f64) -> oxi_ito::Result<f64> {
        Ok(self.0 + self.1 * (strike / 100.0 - 1.0))
    }
}

/// An option with its description.
struct Random(String, Box<dyn Fn(&Market) -> OptionValue>);

impl std::fmt::Debug for Random {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One of the options of this file.
fn options() -> impl Strategy<Value = Random> {
    let parts = (
        0..7,
        kinds(),
        70.0f64..140.0,
        20i32..1500,
        barriers(),
        any::<bool>(),
    );
    parts.prop_map(|(which, kind, strike, days, barrier, asset)| {
        let expiry = d("2026-03-16").add_days(days).unwrap();
        let payout = if asset {
            Payout::Asset
        } else {
            Payout::Cash(50.0)
        };
        let knock = if asset { In } else { Out };
        macro_rules! boxed {
            ($option:expr) => {{
                let option = $option
                    .with_quantity(-2.0)
                    .unwrap()
                    .with_discount_curve("c");
                Random(
                    format!("{option:?}"),
                    Box::new(move |m: &Market| option.price(m).unwrap()),
                )
            }};
        }
        match which {
            0 => boxed!(DigitalOption::new("S", kind, strike, expiry, payout).unwrap()),
            1 => boxed!(TouchOption::no_touch("S", barrier, expiry, payout).unwrap()),
            2 => boxed!(TouchOption::one_touch("S", barrier, expiry, payout).unwrap()),
            3 => boxed!(
                TouchOption::one_touch("S", barrier, expiry, payout)
                    .unwrap()
                    .paid_at_expiry()
            ),
            _ => {
                let option = BarrierOption::new("S", kind, strike, expiry, knock, barrier).unwrap();
                boxed!(
                    option
                        .with_rebate(if which == 4 { 0.0 } else { 5.0 })
                        .unwrap()
                )
            }
        }
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(600))]

    /// `testCashAtHitOrNothingAmericanGreeks`, on random options of every kind.
    #[test]
    fn greeks_match_differences(
        option in options(), q in -0.02f64..0.06, r in -0.02f64..0.08,
        c in -0.02f64..0.08, v in 0.1f64..0.6, slope in -0.1f64..0.1,
    ) {
        let today = d("2026-03-16");
        let value = |ds: f64, dv: f64, dr: f64, dq: f64| {
            let underlying = Underlying::new(100.0 + ds, "r").unwrap();
            // A straight smile, so that the slope counts for digital options.
            let smile = Volatility::custom(Arc::new(Straight(v + dv, slope)));
            let market = Market::new(today)
                .with_curve("r", flat(today, r + dr, DayCount::Actual365Fixed))
                .with_curve("c", flat(today, c + dr, DayCount::Actual360))
                .with_underlying("S", underlying.with_dividend_yield(q + dq).unwrap())
                .with_volatility("S", smile).unwrap();
            (option.1)(&market)
        };
        let base = value(0.0, 0.0, 0.0, 0.0);
        let close = |ours: f64, up: f64, down: f64, h: f64| {
            let difference = (up - down) / (2.0 * h);
            (ours - difference).abs() < 2e-5 * (1.0 + difference.abs())
        };
        let (up, down) = (value(1e-3, 0.0, 0.0, 0.0), value(-1e-3, 0.0, 0.0, 0.0));
        prop_assert!(close(base.delta, up.npv, down.npv, 1e-3), "delta");
        prop_assert!(close(base.gamma, up.delta, down.delta, 1e-3), "gamma");
        let h = 1e-5;
        let ends = |f: &dyn Fn(f64) -> OptionValue| (f(h).npv, f(-h).npv);
        let (up, down) = ends(&|x| value(0.0, x, 0.0, 0.0));
        prop_assert!(close(base.vega, up, down, h), "vega");
        let (up, down) = ends(&|x| value(0.0, 0.0, x, 0.0));
        prop_assert!(close(base.rho, up, down, h), "rho");
        let (up, down) = ends(&|x| value(0.0, 0.0, 0.0, x));
        prop_assert!(close(base.dividend_rho, up, down, h), "dividend_rho");
    }

    #[test]
    fn parts_add_up_to_the_whole(
        kind in kinds(), strike in 60.0f64..160.0, barrier in barriers(), days in 1i32..3000,
        q in -0.03f64..0.08, r in -0.03f64..0.08, v in 0.02f64..1.5,
    ) {
        let market = market(100.0, r, q, v, DayCount::Actual365Fixed);
        let expiry = market.as_of().add_days(days).unwrap();
        let part = |knock| {
            let option = BarrierOption::new("S", kind, strike, expiry, knock, barrier).unwrap();
            option.price(&market).unwrap()
        };
        let (dies, starts) = (part(Out), part(In));
        let whole = EuropeanOption::new("S", kind, strike, expiry).unwrap().price(&market).unwrap();
        prop_assert!((dies.npv + starts.npv - whole.npv).abs() < 1e-11);
        prop_assert!(dies.npv >= 0.0 && starts.npv >= 0.0);
        let discount = market.curve("r").unwrap().discount(expiry).unwrap();
        let forward = market.forward("S", expiry).unwrap();
        for (payout, sure) in [(Payout::Cash(1.0), discount), (Payout::Asset, discount * forward)] {
            let touch = TouchOption::one_touch("S", barrier, expiry, payout).unwrap();
            let none = TouchOption::no_touch("S", barrier, expiry, payout).unwrap();
            let npv = |o: &TouchOption| o.price(&market).unwrap().npv;
            let later = npv(&touch.clone().paid_at_expiry());
            prop_assert!((later + npv(&none) - sure).abs() < 1e-11 * sure.max(1.0));
            // Waiting for money costs interest.
            let gain = if matches!(payout, Payout::Asset) { q } else { r };
            let ordered = if gain > 0.0 { npv(&touch) >= later } else { npv(&touch) <= later };
            // Watched daily, the price pays from a level a little further away.
            prop_assert!(ordered || (npv(&touch) - later).abs() < 1e-11 * sure.max(1.0));
        }
    }
}

/// The density of the price at each look is integrated in time, look by look. `gaps`
/// are the days from each look to the next.
fn watched(kind: OptionKind, strike: f64, lower: f64, gaps: &[f64], v: f64) -> f64 {
    let whole = v * (gaps.iter().sum::<f64>() / 365.0).sqrt();
    let low = (lower / 100.0).ln();
    let (n, high) = (1000, 8.0 * whole);
    let width = (high - low) / n as f64;
    let place = |i: usize| low + (i as f64 + 0.5) * width;
    let density = |x: f64, gap: f64| {
        let step = v * (gap / 365.0).sqrt();
        let x = (x + 0.5 * step * step) / step;
        (-0.5 * x * x).exp() / (step * (2.0 * std::f64::consts::PI).sqrt())
    };
    let reach = (10.0 * v * (3.0f64 / 365.0).sqrt() / width) as usize;
    let kernel = |gap: f64| -> Vec<f64> {
        let one = |k| density((k as f64 - reach as f64) * width, gap) * width;
        (0..=2 * reach).map(one).collect()
    };
    let kernels = [1.0, 1.4, 3.0].map(|gap| (gap, kernel(gap)));
    let mut now: Vec<f64> = (0..n).map(|i| density(place(i), gaps[0])).collect();
    for gap in &gaps[1..] {
        let kernel = &kernels.iter().find(|k| k.0 == *gap).unwrap().1;
        now = (0..n)
            .map(|i| {
                let from = i.saturating_sub(reach)..(i + reach + 1).min(n);
                from.map(|j| now[j] * kernel[i + reach - j]).sum()
            })
            .collect();
    }
    let sign = if kind == Call { 1.0 } else { -1.0 };
    let gain = |i: usize| (sign * (100.0 * place(i).exp() - strike)).max(0.0);
    (0..n).map(|i| now[i] * gain(i) * width).sum()
}

#[test]
fn daily_watching_is_corrected_for() {
    // Weeks have five looks, so each takes 1.4 days on average.
    let market = market(100.0, 0.0, 0.0, 0.25, DayCount::Actual365Fixed);
    for (weeks, tolerance) in [(6, 0.012), (26, 0.005)] {
        let expiry = market.as_of().add_days(7 * weeks).unwrap();
        for level in [80.0, 90.0, 95.0] {
            for (kind, strike) in [(Call, 100.0), (Put, 105.0)] {
                let even = vec![1.4; 5 * weeks as usize];
                let exact = watched(kind, strike, level, &even, 0.25);
                let value = |barrier| {
                    let option = BarrierOption::new("S", kind, strike, expiry, Out, barrier);
                    option.unwrap().price(&market).unwrap().npv
                };
                let continuous = value(Barrier::below(level).unwrap());
                let daily = value(Barrier::below(level).unwrap().watched_daily());
                assert!((daily - exact).abs() < tolerance, "{daily} is not {exact}");
                assert!((daily - exact).abs() < 0.05 * (continuous - exact).abs() + 1e-4);
                // On a grid nothing needs correcting, and the days are the real ones.
                let option = Barrier::below(level).unwrap().watched_daily();
                let option = BarrierOption::new("S", kind, strike, expiry, Out, option).unwrap();
                let grid = FiniteDifferenceEngine::default()
                    .price(&option, &market)
                    .unwrap()
                    .npv;
                // The first look is on a Tuesday, and weekends have none.
                let real = [1.0, 1.0, 1.0, 1.0, 3.0].repeat(weeks as usize);
                let exact = watched(kind, strike, level, &real, 0.25);
                assert!((grid - exact).abs() < 0.004, "{grid} is not {exact}");
            }
        }
    }
}

/// A smile makes a digital option the limit of a narrow spread of ordinary options.
#[test]
fn digitals_follow_the_smile() {
    let expiry = d("2027-03-16");
    let smile = [(expiry, vec![(80.0, 0.32), (100.0, 0.25), (120.0, 0.22)])];
    let quoted = Volatility::by_strike(&smile)
        .unwrap()
        .with_cubic_strikes()
        .unwrap();
    let flat = market(100.0, 0.03, 0.01, 0.25, DayCount::Actual365Fixed);
    let skewed = flat.clone().with_volatility("S", quoted).unwrap();
    for (kind, sign) in [(Call, 1.0), (Put, -1.0)] {
        for strike in [90.0, 100.0, 110.0] {
            let ordinary = |strike| {
                let option = EuropeanOption::new("S", kind, strike, expiry).unwrap();
                option.price(&skewed).unwrap().npv
            };
            let spread = sign * (ordinary(strike - 0.01) - ordinary(strike + 0.01)) / 0.02;
            let digital = |payout| DigitalOption::new("S", kind, strike, expiry, payout).unwrap();
            let cash = digital(Payout::Cash(1.0)).price(&skewed).unwrap().npv;
            assert!((cash - spread).abs() < 1e-6, "{cash} is not {spread}");
            let asset = digital(Payout::Asset).price(&skewed).unwrap().npv;
            assert!((asset - strike * cash - sign * ordinary(strike)).abs() < 1e-12);
        }
    }
    // Above the strike is less likely than its own volatility says.
    let digital = DigitalOption::new("S", Call, 100.0, expiry, Payout::Cash(1.0)).unwrap();
    let gap = digital.price(&skewed).unwrap().npv - digital.price(&flat).unwrap().npv;
    assert!(gap > 0.05, "{gap}");

    // Each quote moved by itself, including those that only change the slope.
    let slopes = digital.volatility_sensitivities(&skewed).unwrap();
    let quotes = skewed.volatility_surface("S").unwrap().quotes();
    assert_eq!(slopes.len(), 3);
    for ((label, quote), slope) in quotes.into_iter().zip(slopes) {
        let moved = |by: f64| {
            let market = skewed
                .with_volatility_quote("S", &label, quote + by)
                .unwrap();
            digital.price(&market).unwrap().npv
        };
        let difference = (moved(1e-5) - moved(-1e-5)) / 2e-5;
        assert!(
            (slope - difference).abs() < 1e-7,
            "{slope} is not {difference}"
        );
    }
}

/// On a currency, payment is on the spot date of the touch or of expiry.
#[test]
fn currencies_settle_on_the_spot_date() {
    let today = d("2026-03-16");
    let pair: FxPair = "EURUSD".parse().unwrap();
    let quotes = [
        ("1M", 0.0364),
        ("6M", 0.0361),
        ("1Y", 0.0355),
        ("2Y", 0.0348),
    ];
    let market = Market::new(today)
        .with_ois_curve(OvernightIndex::Sofr, &quotes)
        .unwrap()
        .with_curve("EUR", flat(today, 0.021, DayCount::Actual365Fixed))
        .with_underlying("EURUSD", Underlying::fx(pair, 1.17, "EUR", "SOFR").unwrap())
        .with_volatility("EURUSD", Volatility::flat(0.075).unwrap())
        .unwrap();
    let expiry = d("2026-09-16");
    let discount = |date| market.curve("SOFR").unwrap().discount(date).unwrap();
    let delivery = pair.spot_date(expiry).unwrap();
    let range = Barrier::outside(1.1, 1.25).unwrap();
    let cash = Payout::Cash(1.0);
    let one = TouchOption::one_touch("EURUSD", range, expiry, cash).unwrap();
    let none = TouchOption::no_touch("EURUSD", range, expiry, cash).unwrap();
    let npv = |o: &TouchOption| o.price(&market).unwrap().npv;
    let both = npv(&none) + npv(&one.clone().paid_at_expiry());
    assert!((both - discount(delivery)).abs() < 1e-14);
    // Already touched: paid on the spot date of today.
    let touched = Barrier::above(1.17).unwrap();
    let touched = TouchOption::one_touch("EURUSD", touched, expiry, cash).unwrap();
    let start = discount(pair.spot_date(today).unwrap());
    assert!((npv(&touched) - start).abs() < 1e-15);

    // A far barrier changes nothing, including the Greeks.
    let far = Barrier::outside(0.01, 100.0).unwrap();
    let option = BarrierOption::new("EURUSD", Put, 1.16, expiry, Out, far).unwrap();
    let plain = EuropeanOption::new("EURUSD", Put, 1.16, expiry).unwrap();
    let (a, b) = (
        option.price(&market).unwrap(),
        plain.price(&market).unwrap(),
    );
    for (x, y) in [
        (a.npv, b.npv),
        (a.delta, b.delta),
        (a.gamma, b.gamma),
        (a.vega, b.vega),
        (a.rho, b.rho),
        (a.dividend_rho, b.dividend_rho),
        (a.theta, b.theta),
    ] {
        // Average rates differ over the two days before delivery starts.
        assert!((x - y).abs() < 2e-5 * (1.0 + y.abs()), "{x} is not {y}");
    }

    // Sensitivities to the quotes of the curve, against differences.
    let digital = DigitalOption::new("EURUSD", Call, 1.18, expiry, cash).unwrap();
    let book: [&dyn Instrument; 4] = [&one, &none, &option, &digital];
    assert_eq!(price_many(&book, &market).unwrap()[0], npv(&one));
    for option in book {
        let slopes = option.quote_sensitivities(&market, "SOFR").unwrap();
        for ((label, quote), slope) in quotes.into_iter().zip(slopes) {
            let moved = |by: f64| {
                let market = market.with_quote("SOFR", label, quote + by).unwrap();
                option.npv(&market).unwrap()
            };
            let difference = (moved(1e-5) - moved(-1e-5)) / 2e-5;
            assert!(
                (slope - difference).abs() < 1e-6,
                "{label}: {slope} is not {difference}"
            );
        }
    }
}

#[test]
fn the_last_day_and_the_days_after() {
    let market = market(100.0, 0.05, 0.0, 0.2, DayCount::Actual365Fixed);
    let (today, before) = (market.as_of(), market.as_of().add_days(-1).unwrap());
    let digital = |kind, strike, expiry| {
        DigitalOption::new("S", kind, strike, expiry, Payout::Cash(1.0))
            .unwrap()
            .price(&market)
    };
    assert_eq!(digital(Call, 99.0, today).unwrap().npv, 1.0);
    assert_eq!(digital(Call, 101.0, today).unwrap().npv, 0.0);
    assert_eq!(digital(Put, 101.0, today).unwrap().npv, 1.0);
    assert_eq!(digital(Put, 101.0, before).unwrap(), OptionValue::default());
    let barrier = |level, knock, expiry| {
        let barrier = Barrier::below(level).unwrap();
        let option = BarrierOption::new("S", Call, 90.0, expiry, knock, barrier).unwrap();
        option.with_rebate(2.0).unwrap().price(&market).unwrap()
    };
    assert!((barrier(80.0, Out, today).npv - 10.0).abs() < 1e-13);
    assert_eq!(barrier(80.0, In, today).npv, 2.0);
    assert_eq!(barrier(80.0, In, today).theta, 0.0);
    assert_eq!(barrier(100.0, Out, today).npv, 2.0);
    assert_eq!(barrier(80.0, In, before), OptionValue::default());
}

#[test]
fn invalid_input_is_refused() {
    let day = d("2026-12-18");
    assert!(Barrier::below(0.0).is_err() && Barrier::above(f64::NAN).is_err());
    assert!(Barrier::outside(110.0, 90.0).is_err() && Barrier::outside(90.0, 90.0).is_err());
    let barrier = Barrier::below(90.0).unwrap();
    assert!(BarrierOption::new("S", Call, -1.0, day, Out, barrier).is_err());
    let option = BarrierOption::new("S", Call, 100.0, day, Out, barrier).unwrap();
    assert!(option.clone().with_rebate(f64::INFINITY).is_err());
    assert!(option.with_quantity(f64::NAN).is_err());
    let nan = Payout::Cash(f64::NAN);
    assert!(DigitalOption::new("S", Call, 100.0, day, nan).is_err());
    assert!(TouchOption::one_touch("S", barrier, day, nan).is_err());
    assert!("sideways".parse::<Knock>().is_err());
}
