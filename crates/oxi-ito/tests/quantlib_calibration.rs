// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1 (test-suite/hestonmodel.cpp, test-suite/batesmodel.cpp).
// Copyright (C) 2005, 2007, 2009, 2010, 2012, 2014, 2017 Klaus Spanderen
// Copyright (C) 2022 Ignacio Anguita
// Copyright (C) 2005, 2008 Klaus Spanderen
// Copyright (C) 2007 StatPro Italia srl

//! QuantLib's tests of calibration for the models of Heston and Bates.
//!
//! Left out: `testDAXCalibrationOfTimeDependentModel`, for parameters that change over time.
//!
//! Quotes and QuantLib's own fits come from fixtures/calibration.json.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::{
    Date, DayCount, DiscountCurve, Heston, HestonCalibration, HestonFit, Jumps, Market, Underlying,
    Volatility,
};
use serde_json::Value;

/// `testBlackCalibration`: without a smile, variance does not move.
#[test]
fn black_calibration() {
    let today = Date::new(2026, 3, 16).unwrap();
    let day_count = DayCount::Actual360;
    let flat = |rate| DiscountCurve::flat(today, rate, day_count).unwrap();
    let share = Underlying::new(1.0, "r").unwrap();
    let market = Market::new(today)
        .with_curve("r", flat(0.04))
        .with_curve("q", flat(0.5))
        .with_underlying("S", share.with_dividend_curve("q"));
    let volatility: f64 = 0.1;
    let mut smiles = vec![];
    for (year, month) in [
        (2026, 4),
        (2026, 5),
        (2026, 6),
        (2026, 9),
        (2026, 12),
        (2027, 3),
        (2028, 3),
    ] {
        let expiry = Date::new(year, month, 16).unwrap();
        let forward = market.forward("S", expiry).unwrap();
        let deviation = volatility * day_count.year_fraction(today, expiry).sqrt();
        let strikes = [1.0, 0.0, -1.0].map(|m| (forward * (-m * deviation).exp(), volatility));
        smiles.push((expiry, strikes.to_vec()));
    }
    let surface = Volatility::by_strike(&smiles).unwrap();
    let surface = surface.with_day_count(day_count).unwrap();
    let market = market.with_volatility("S", surface).unwrap();
    let mut all = vec![HestonCalibration::new()];
    for sigma in [0.1, 0.3, 0.5] {
        let start = Heston {
            initial_variance: 0.01,
            mean_reversion: 0.2,
            long_term_variance: 0.02,
            volatility_of_variance: sigma,
            correlation: -0.75,
            jumps: None,
        };
        all.push(HestonCalibration::new().with_start(start).unwrap());
    }
    for calibration in all {
        let model = calibration.fit(&market, "S").unwrap().model();
        let gap = model.long_term_variance - volatility * volatility;
        assert!(model.volatility_of_variance < 3e-3, "{model:?}");
        assert!((model.mean_reversion * gap).abs() < 3e-3, "{model:?}");
        assert!((model.initial_variance - 0.01).abs() < 3e-3, "{model:?}");
    }
}

/// `testDAXCalibration` of both files, with the sums of squared errors that they take from
/// A. Sepp, "Pricing European-style options under jump diffusion processes with stochastic
/// volatility".
#[test]
fn dax_calibration() {
    let text = include_str!("../../../fixtures/calibration.json");
    let data = &serde_json::from_str::<Value>(text).unwrap()["data"];
    let number = |v: &Value| v.as_f64().unwrap();
    let numbers = |v: &Value| v.as_array().unwrap().iter().map(number).collect::<Vec<_>>();
    let date = |v: &Value| v.as_str().unwrap().parse::<Date>().unwrap();
    let today = date(&data["as_of"]);
    let strikes = numbers(&data["strikes"]);
    let (mut nodes, mut smiles) = (vec![(today, 1.0)], vec![]);
    for row in data["expiries"].as_array().unwrap() {
        nodes.push((date(&row["date"]), number(&row["discount"])));
        let volatilities = numbers(&row["volatilities"]);
        let smile = strikes.iter().copied().zip(volatilities).collect();
        smiles.push((date(&row["date"]), smile));
    }
    let curve = DiscountCurve::from_nodes(&nodes, DayCount::Actual365Fixed).unwrap();
    let share = Underlying::new(number(&data["spot"]), "r").unwrap();
    let market = Market::new(today)
        .with_curve("r", curve)
        .with_underlying("DAX", share)
        .with_volatility("DAX", Volatility::by_strike(&smiles).unwrap())
        .unwrap();
    let squares = |fit: &HestonFit| fit.quotes().len() as f64 * (100.0 * fit.error()).powi(2);

    let start = Heston {
        initial_variance: 0.1,
        mean_reversion: 1.0,
        long_term_variance: 0.1,
        volatility_of_variance: 0.5,
        correlation: -0.5,
        jumps: None,
    };
    let calibration = HestonCalibration::new();
    let from_start = calibration.clone().with_start(start).unwrap();
    for calibration in [calibration, from_start] {
        let fit = calibration.fit(&market, "DAX").unwrap();
        assert!((squares(&fit) - 177.2).abs() < 1.0);
        assert!(squares(&fit) < number(&data["heston"]["squares"]) + 1e-4);
    }

    let jumping = Heston {
        initial_variance: 0.0433,
        long_term_variance: 0.0433,
        volatility_of_variance: 1.0,
        correlation: 0.0,
        jumps: Some(Jumps {
            per_year: 1.1098,
            mean: -0.1285,
            deviation: 0.1702,
        }),
        ..start
    };
    let calibration = HestonCalibration::new().with_jumps();
    let from_start = calibration.clone().with_start(jumping).unwrap();
    for calibration in [calibration, from_start] {
        let fit = calibration.fit(&market, "DAX").unwrap();
        assert!((squares(&fit) - 36.6).abs() < 2.5);
        assert!(squares(&fit) < number(&data["bates"]["squares"]) + 1e-4);
    }
}
