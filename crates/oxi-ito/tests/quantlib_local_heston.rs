// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1, test-suite/hestonslvmodel.cpp
// Copyright (C) 2014, 2015 Johannes Göttker-Schnetmann
// Copyright (C) 2014, 2015 Klaus Spanderen

//! QuantLib's tests of Heston models scaled to a surface.
//!
//! Ported: `testMoustacheGraph` and `testMonteCarloCalibration`.
//!
//! Not ported:
//!
//! - `testMonteCarloVsFdmPricing` and `testDiffusionAndDriftSlvProcess` take a leverage function
//!   of the user's own, which is found from the surface here. `finite_differences_match_simulation`
//!   in local_heston.rs compares the two methods instead.
//! - `testLocalVolsvSLVPropDensity`, `testHestonFokkerPlanckFwdEquation`,
//!   `testHestonFokkerPlanckFwdEquationLogLVLeverage`, `testBlackScholesFokkerPlanckFwdEquation`,
//!   `testBlackScholesFokkerPlanckFwdEquationLocalVol`, `testSquareRootFokkerPlanckFwdEquation`,
//!   `testSquareRootEvolveWithStationaryDensity`, `testSquareRootLogEvolveWithStationaryDensity`,
//!   `testSquareRootZeroFlowBC` and `testTransformedZeroFlowBC` test the operators of a forward
//!   equation that is not used here: chances move by the transpose of the steps of values. The
//!   unit test `chances_mirror_values` checks that.
//! - `testBarrierPricingViaHestonLocalVol` prices European options by local volatility, which
//!   other tests cover.
//! - Tests that QuantLib has commented out.

#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    AmericanOption, Barrier, BarrierOption, Date, DayCount, DiscountCurve, EuropeanOption,
    FiniteDifferenceEngine, Heston, Instrument, Knock, Market, MonteCarloEngine, Payout,
    PricingEngine, TouchOption, Underlying, Volatility,
};
use serde_json::Value;

fn market(today: Date, rate: f64, dividends: f64) -> Market {
    let curve = DiscountCurve::flat(today, rate, DayCount::Actual365Fixed).unwrap();
    let share = Underlying::new(100.0, "USD").unwrap();
    Market::new(today)
        .with_curve("USD", curve)
        .with_underlying("A", share.with_dividend_yield(dividends).unwrap())
}

fn model([v0, speed, level, size, correlation]: [f64; 5]) -> Heston {
    Heston {
        initial_variance: v0,
        mean_reversion: speed,
        long_term_variance: level,
        volatility_of_variance: size,
        correlation,
        jumps: None,
    }
}

/// `testMoustacheGraph`: how much more double no-touch options are worth than with the volatility
/// of the option at the money.
#[test]
fn moustache_graph() {
    let today = Date::new(2016, 1, 5).unwrap();
    let expiry = Date::new(2017, 1, 5).unwrap();
    let bare = market(today, 0.02, 0.01);
    let own = model([0.09, 1.0, 0.06, 0.8, -0.8]);
    let heston = bare
        .with_volatility("A", Volatility::heston(own).unwrap())
        .unwrap();
    // QuantLib takes local volatilities from the model every week.
    let rows: Vec<_> = [14, 28, 61, 91, 136, 182, 273, 366]
        .map(|days| {
            let date = today.add_days(days).unwrap();
            let width = 0.9 * (f64::from(days) / 365.0).sqrt() / 12.0;
            let point = |i: i32| {
                let strike = 100.0 * (width * f64::from(i)).exp();
                let volatility = heston.volatility("A", date, Some(strike)).unwrap();
                (strike, volatility)
            };
            (date, (-12..=12).map(point).collect())
        })
        .into();
    let surface = Volatility::by_strike(&rows).unwrap();
    let surface = surface.with_cubic_strikes().unwrap();
    let blended = surface.with_random_variance(own, 0.9).unwrap();
    let blended = bare.with_volatility("A", blended).unwrap();
    let middle = heston.volatility("A", expiry, Some(100.0)).unwrap();
    let flat = bare
        .with_volatility("A", Volatility::flat(middle).unwrap())
        .unwrap();
    let expected = [
        0.0334, 0.1141, 0.1319, 0.0957, 0.0464, 0.0058, -0.0192, -0.0293, -0.0297, -0.0251,
        -0.0192, -0.0134, -0.0084, -0.0045, -0.0015, 0.0005, 0.0017, 0.0020,
    ];
    for (i, expected) in expected.into_iter().enumerate() {
        let distance = 10.0 + 5.0 * i as f64;
        let level = Barrier::outside(100.0 - distance, 100.0 + distance).unwrap();
        let option = TouchOption::no_touch("A", level, expiry, Payout::Cash(1.0)).unwrap();
        let found = option.npv(&blended).unwrap() - option.npv(&flat).unwrap();
        assert!(
            (found - expected).abs() < 0.01,
            "{distance}: {found} is not {expected}"
        );
    }
}

/// `testMonteCarloCalibration`: European options keep the value of the surface, by both methods.
/// QuantLib allows an average error of 7.5 basis points of volatility.
#[test]
fn european_options_come_back() {
    let today = Date::new(2016, 1, 5).unwrap();
    let own = model([0.09, 1.0, 0.06, 0.4, -0.75]);
    let volatility = Volatility::flat(0.3)
        .unwrap()
        .with_random_variance(own, 1.0)
        .unwrap();
    let market = market(today, 0.05, 0.02)
        .with_volatility("A", volatility)
        .unwrap();
    let engine = MonteCarloEngine::default().with_paths(1 << 17).unwrap();
    let (mut errors, mut count) = ([0.0; 2], 0.0);
    for months in [3, 6, 12] {
        let expiry = Date::new(2016 + months / 12, 1 + (months % 12) as u32, 5).unwrap();
        for strike in [50.0, 80.0, 100.0, 120.0, 150.0, 200.0] {
            let kind = if strike < 100.0 { Put } else { Call };
            let option = EuropeanOption::new("A", kind, strike, expiry).unwrap();
            let exact = option.price(&market).unwrap();
            if exact.npv <= 0.02 {
                continue;
            }
            count += 1.0;
            let simulated = engine.price(&option, &market).unwrap().npv;
            let grid = option.with_finite_differences(FiniteDifferenceEngine::default());
            for (error, found) in errors
                .iter_mut()
                .zip([grid.npv(&market).unwrap(), simulated])
            {
                *error += (found - exact.npv).abs() / exact.vega * 1e4;
            }
        }
    }
    assert!(
        errors[0] / count < 1.0 && errors[1] / count < 7.5,
        "{errors:?}"
    );
}

/// Values of QuantLib 1.44.1 with leverage functions of its own.
#[test]
fn values_match_quantlib() {
    let text = include_str!("../../../fixtures/local_heston.json");
    let data = &serde_json::from_str::<Value>(text).unwrap()["data"];
    let num = |x: &Value| x.as_f64().unwrap();
    let date = |x: &Value| x.as_str().unwrap().parse::<Date>().unwrap();
    let expiry = date(&data["expiry"]);
    let bare = market(
        date(&data["as_of"]),
        num(&data["rate"]),
        num(&data["dividend_yield"]),
    );
    for case in data["cases"].as_array().unwrap() {
        let quotes = std::array::from_fn(|i| num(&case["model"][i]));
        let volatility = Volatility::flat(num(&data["volatility"]))
            .unwrap()
            .with_random_variance(model(quotes), num(&case["mixing"]))
            .unwrap();
        let market = bare.with_volatility("A", volatility).unwrap();
        // QuantLib misses its own surface by nearly 0.01 in the first case.
        let most = 0.02 + num(&case["missed"]).abs();
        let near = |found: f64, expected: f64, name: &str| {
            assert!(
                (found - expected).abs() < most,
                "{name}: {found} {expected}"
            );
        };
        for x in case["american"].as_array().unwrap() {
            let option = AmericanOption::new("A", Put, num(&x["strike"]), expiry).unwrap();
            near(option.npv(&market).unwrap(), num(&x["npv"]), "american");
        }
        for x in case["barriers"].as_array().unwrap() {
            let level = if x["side"] == "up" {
                Barrier::above(num(&x["level"]))
            } else {
                Barrier::below(num(&x["level"]))
            };
            let option =
                BarrierOption::new("A", Call, 100.0, expiry, Knock::Out, level.unwrap()).unwrap();
            near(option.npv(&market).unwrap(), num(&x["npv"]), "barrier");
        }
    }
}
