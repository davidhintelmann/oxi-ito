// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/overnightindexedswap.cpp
// (testCachedValue and testBaseBootstrap); other cases are original.
// Copyright (C) 2009 Roland Lichters
// Copyright (C) 2014 Peter Caspers
// Copyright (C) 2026 Sergio Araujo
// Copyright (C) 2026 Kyrylo Protsenko

//! Comparison with QuantLib's overnight indexed swaps.
#![allow(clippy::disallowed_methods, clippy::unwrap_used, clippy::panic)]

use oxi_ito::{
    CurveInput, Date, DayCount, DiscountCurve, Error, Market, OisCurve, OvernightIndex::Estr,
    OvernightSwap, Side, SwapValue, price_many, scenarios,
};
use serde_json::Value;

fn load(text: &str) -> Value {
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["quantlib_version"], "1.44.1");
    file["data"].clone()
}

fn date(v: &Value) -> Date {
    v.as_str().unwrap().parse().unwrap()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn fixture() -> Value {
    load(include_str!("../../../fixtures/bootstrap.json"))
}

fn market(data: &Value) -> Market {
    let mut inputs = vec![CurveInput::Overnight, CurveInput::TomorrowNext];
    let mut rates: Vec<f64> = data["deposits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| num(&d[2]))
        .collect();
    for s in data["swaps"].as_array().unwrap() {
        inputs.push(s[0].as_str().unwrap().parse().unwrap());
        rates.push(num(&s[1]));
    }
    let lag = data["payment_lag"].as_i64().unwrap() as i32;
    let spec = OisCurve::new(Estr, inputs)
        .unwrap()
        .with_payment_lag(lag)
        .unwrap();
    let fixings: Vec<(Date, f64)> = data["fixings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (date(&f[0]), num(&f[1])))
        .collect();
    Market::new(date(&data["as_of"]))
        .with_quoted_curve("ESTR", spec, rates)
        .unwrap()
        .with_fixings(Estr, &fixings)
        .unwrap()
}

fn swap(case: &Value) -> OvernightSwap {
    let side = if case["receive_fixed"].as_bool().unwrap() {
        Side::ReceiveFixed
    } else {
        Side::PayFixed
    };
    OvernightSwap::starting(
        Estr,
        date(&case["start"]),
        case["tenor"].as_str().unwrap().parse().unwrap(),
    )
    .unwrap()
    .with_side(side)
    .with_notional(num(&case["notional"]))
    .unwrap()
    .with_fixed_rate(num(&case["fixed_rate"]))
    .unwrap()
    .with_spread(num(&case["spread"]))
    .unwrap()
    .with_payment_lag(case["payment_lag"].as_i64().unwrap() as i32)
    .unwrap()
}

fn swaps(data: &Value) -> Vec<OvernightSwap> {
    data["priced"]
        .as_array()
        .unwrap()
        .iter()
        .map(swap)
        .collect()
}

/// Money within `money`, rates within 1e-10.
fn check(ours: SwapValue, theirs: &Value, money: f64) {
    let near = |name: &str, x: f64, tolerance: f64| {
        let y = num(&theirs[name]);
        assert!((x - y).abs() <= tolerance, "{name}: {x} against {y}");
    };
    near("npv", ours.npv, money);
    near("fixed_leg_npv", ours.fixed_leg_npv, money);
    near("overnight_leg_npv", ours.overnight_leg_npv, money);
    near("fixed_leg_bps", ours.fixed_leg_bps, money);
    near("overnight_leg_bps", ours.overnight_leg_bps, money);
    near("fair_rate", ours.fair_rate.unwrap(), 1e-10);
    near("fair_spread", ours.fair_spread.unwrap(), 1e-10);
}

#[test]
fn cached_value() {
    let data = load(include_str!("../../../fixtures/flat.json"));
    let curve = DiscountCurve::flat(
        date(&data["reference"]),
        num(&data["curve_rate"]),
        DayCount::Actual360,
    );
    let as_of = date(&data["as_of"]);
    let market = Market::new(as_of).with_curve("ESTR", curve.unwrap());
    let value = OvernightSwap::new(Estr, as_of, "1Y".parse().unwrap())
        .unwrap()
        .with_notional(100.0)
        .unwrap()
        .with_fixed_rate(0.05f64.exp() - 1.0)
        .unwrap()
        .price(&market)
        .unwrap();
    assert!((value.npv - 0.001730450147).abs() < 1e-11); // QuantLib's own constant
    check(value, &data["result"], 1e-11);
}

#[test]
fn bootstrap_matches_quantlib() {
    let data = fixture();
    let market = market(&data);
    let curve = market.curve("ESTR").unwrap();
    for node in data["nodes"].as_array().unwrap() {
        let (d, theirs) = (date(&node[0]), num(&node[1]));
        let ours = curve.discount(d).unwrap();
        assert!(
            (ours - theirs).abs() < 1e-11,
            "{d}: {ours} against {theirs}"
        );
    }
}

#[test]
fn quoted_swaps_reprice() {
    let data = fixture();
    let market = market(&data);
    let quotes = data["swaps"].as_array().unwrap();
    assert_eq!(quotes.len(), 33);
    for q in quotes {
        let swap = OvernightSwap::new(
            Estr,
            market.as_of(),
            q[0].as_str().unwrap().parse().unwrap(),
        )
        .unwrap()
        .with_payment_lag(2)
        .unwrap();
        let fair = swap.price(&market).unwrap().fair_rate.unwrap();
        assert!((fair - num(&q[1])).abs() < 1e-8, "{q}: {fair}");
    }
}

#[test]
fn swaps_match_quantlib() {
    let data = fixture();
    let market = market(&data);
    for case in data["priced"].as_array().unwrap() {
        // 1e-8 per 100 notional, on a notional of a million
        check(swap(case).price(&market).unwrap(), &case["result"], 1e-4);
    }
}

#[test]
fn sensitivities_match_central_differences() {
    let data = fixture();
    let market = market(&data);
    let labels = market.quotes("ESTR").unwrap();
    for swap in swaps(&data) {
        let exact = swap.quote_sensitivities(&market, "ESTR").unwrap();
        assert_eq!(exact.len(), labels.len());
        let scale = exact.iter().fold(0.0f64, |m, x| m.max(x.abs()));
        for ((label, rate), exact) in labels.iter().zip(exact) {
            let h = 1e-5;
            let at = |r| {
                swap.price(&market.with_quote("ESTR", label, r).unwrap())
                    .unwrap()
                    .npv
            };
            let bumped = (at(rate + h) - at(rate - h)) / (2.0 * h);
            assert!(
                (exact - bumped).abs() < 1e-6 * scale,
                "{label}: {exact} against {bumped}"
            );
        }
    }
}

#[test]
fn old_snapshot_is_unchanged() {
    let data = fixture();
    let base = market(&data);
    let swap = &swaps(&data)[0];
    let before = swap.price(&base).unwrap();
    let moved = base.with_quote("ESTR", "10y", 0.04).unwrap();
    assert!((swap.price(&moved).unwrap().npv - before.npv).abs() > 1e3);
    assert_eq!(swap.price(&base).unwrap(), before);
}

#[test]
fn batches_equal_single_prices() {
    let data = fixture();
    let market = market(&data);
    let swaps = swaps(&data);
    let one_by_one: Vec<f64> = swaps
        .iter()
        .map(|s| s.price(&market).unwrap().npv)
        .collect();
    assert_eq!(price_many(&swaps, &market).unwrap(), one_by_one);

    let base: Vec<f64> = market.quotes("ESTR").unwrap().iter().map(|q| q.1).collect();
    let up: Vec<f64> = base.iter().map(|q| q + 1e-3).collect();
    let both = [base, up.clone()].concat();
    let shifted = market.with_quotes("ESTR", up).unwrap();
    let expected = vec![one_by_one[0], swaps[0].price(&shifted).unwrap().npv];
    assert_eq!(
        scenarios(&swaps[0], &market, &[("ESTR", &both)]).unwrap(),
        expected
    );
    assert!(scenarios(&swaps[0], &market, &[("ESTR", &both[1..])]).is_err());
}

#[test]
fn todays_fixing_is_used_when_present() {
    let data = fixture();
    let base = market(&data);
    let swap = &swaps(&data)[6]; // starts today
    let with = base.with_fixings(Estr, &[(base.as_of(), 0.5)]).unwrap();
    assert!((swap.price(&with).unwrap().npv - swap.price(&base).unwrap().npv).abs() > 1e2);
}

#[test]
fn bad_input_gives_errors() {
    let today: Date = "2009-02-05".parse().unwrap();
    let year = "1Y".parse().unwrap();
    let swap = OvernightSwap::new(Estr, today, year).unwrap();
    let empty = Market::new(today);
    assert_eq!(swap.price(&empty), Err(Error::MissingCurve("ESTR".into())));

    let quoted = |q: &[(&str, f64)]| empty.with_ois_curve(Estr, q);
    assert!(quoted(&[]).is_err());
    assert!(quoted(&[("1Y", f64::NAN)]).is_err());
    assert!(quoted(&[("1Y", 0.01), ("1y", 0.02)]).is_err());
    assert!(quoted(&[("5D", 0.01)]).is_err());
    assert!(quoted(&[("-1Y", 0.01)]).is_err());
    // Two names for one date are only noticed once dates are worked out.
    let clash = quoted(&[("1Y", 0.01), ("12M", 0.02)]).unwrap();
    assert!(matches!(clash.curve("ESTR"), Err(Error::InvalidInput(_))));
    let absurd = quoted(&[("1Y", 1e6)]).unwrap();
    assert!(matches!(absurd.curve("ESTR"), Err(Error::NoConvergence(_))));

    let market = quoted(&[("1Y", 0.01)]).unwrap();
    assert!(matches!(
        market.with_quote("ESTR", "2Y", 0.01),
        Err(Error::MissingQuote { .. })
    ));
    let long = OvernightSwap::new(Estr, today, "5Y".parse().unwrap()).unwrap();
    assert!(matches!(long.price(&market), Err(Error::OutOfRange(_))));
    let old = OvernightSwap::starting(Estr, "2008-08-15".parse().unwrap(), year).unwrap();
    assert_eq!(
        old.price(&market),
        Err(Error::MissingFixing {
            index: "ESTR".into(),
            date: "2008-08-15".parse().unwrap()
        })
    );
    assert!(
        market
            .with_fixings(Estr, &[("2009-02-01".parse().unwrap(), 0.01)])
            .is_err()
    );
}

#[test]
fn custom_curve_prices_like_its_twin() {
    #[derive(Debug)]
    struct Flat;
    impl oxi_ito::CustomCurve for Flat {
        fn discount(&self, time: f64) -> oxi_ito::Result<f64> {
            Ok((-0.03 * time).exp())
        }
    }
    let today: Date = "2009-02-05".parse().unwrap();
    let swap = OvernightSwap::new(Estr, today, "10Y".parse().unwrap()).unwrap();
    let dc = DayCount::Actual365Fixed;
    let built_in =
        Market::new(today).with_curve("ESTR", DiscountCurve::flat(today, 0.03, dc).unwrap());
    let custom = DiscountCurve::custom(today, dc, std::sync::Arc::new(Flat));
    let custom = Market::new(today).with_curve("ESTR", custom);
    assert_eq!(swap.price(&custom), swap.price(&built_in));
    assert!(matches!(
        swap.quote_sensitivities(&custom, "ESTR"),
        Err(Error::Unsupported(_))
    ));
}
