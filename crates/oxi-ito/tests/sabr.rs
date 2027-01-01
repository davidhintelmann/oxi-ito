// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/interpolations.cpp,
// test-suite/noarbsabr.cpp
// Copyright (C) 2004 Ferdinando Ametrano
// Copyright (C) 2005, 2006 StatPro Italia srl
// Copyright (C) 2007 Giorgio Facchinetti
// Copyright (C) 2009 Dimitri Reiswich
// Copyright (C) 2014 Peter Caspers
// Copyright (C) 2018 Klaus Spanderen

//! SABR models: volatilities, calibration, and options priced with them.
#![allow(clippy::unwrap_used, clippy::panic)]

use oxi_ito::{
    CapFloor, CapQuotes, CapletVolatility, Date, DayCount, DiscountCurve, Error, FitWeights,
    Market, OptionKind, OvernightIndex::Estr, RateIndex, RateLimits, Sabr, SabrCalibration,
    SabrMethod, Swaption, SwaptionStrike::FromForward, SwaptionVolatility, Tenor,
    TermIndex::Euribor6M, VolatilityKind, VolatilityKind::Lognormal, VolatilityKind::Normal,
    bachelier_price, bachelier_volatility, black_price,
};
use serde_json::Value;

fn data() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/sabr.json");
    let text = std::fs::read_to_string(path).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["data"].take()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn nums(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().map(num).collect()
}

fn close(found: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (found - expected).abs() <= tolerance,
        "{what}: {found} instead of {expected}"
    );
}

fn tenor(text: &str) -> Tenor {
    text.parse().unwrap()
}

fn sabr(alpha: f64, beta: f64, nu: f64, rho: f64) -> Sabr {
    Sabr::new(alpha, beta, nu, rho).unwrap()
}

#[test]
fn formulas_match_quantlib() {
    let mut count = 0;
    for case in data()["formulas"].as_array().unwrap() {
        let of = |name: &str| num(&case[name]);
        let model = sabr(of("alpha"), of("beta"), of("nu"), of("rho"));
        let model = model.with_shift(of("shift")).unwrap();
        let (forward, years) = (of("forward"), of("years"));
        let kinds = [
            ("normal", Normal),
            ("lognormal", Lognormal { shift: model.shift }),
        ];
        for (name, kind) in kinds {
            for (k, expected) in nums(&case["strikes"]).into_iter().zip(nums(&case[name])) {
                let found = model.volatility(kind, forward, k, years);
                if expected <= 0.0 {
                    // QuantLib returns a volatility below zero.
                    assert!(matches!(found, Err(Error::OutOfRange(_))));
                    continue;
                }
                // So close to the forward, QuantLib loses digits.
                let near = k != forward && (k - forward).abs() < 1e-6;
                let tolerance = if near { 1e-8 } else { 1e-12 };
                let what = format!("{model:?} {name} at {k} after {years}");
                close(
                    found.unwrap(),
                    expected,
                    tolerance * expected.max(1.0),
                    &what,
                );
                count += 1;
            }
        }
    }
    assert!(count > 600, "{count}");
}

/// Volatilities of QuantLib's `testSabrInterpolation`, at strikes from 3% to 9%.
const KNOWN: [f64; 31] = [
    1.16725837321531,
    1.15226075991385,
    1.13829711098834,
    1.12524190877505,
    1.11299079244474,
    1.10145609357162,
    1.09056348513411,
    1.08024942745106,
    1.07045919457758,
    1.06114533019077,
    1.05226642581503,
    1.04378614411707,
    1.03567243073732,
    1.0278968727451,
    1.02043417226345,
    1.01326171139321,
    1.00635919013311,
    0.999708323124949,
    0.993292584155381,
    0.987096989695393,
    0.98110791455717,
    0.975312934134512,
    0.969700688771689,
    0.964260766651027,
    0.958983602256592,
    0.953860388001395,
    0.948882997029509,
    0.944043915545469,
    0.939336183299237,
    0.934753341079515,
    0.930289384251337,
];

/// `testSabrInterpolation`, also with beta free.
#[test]
fn quantlib_smile_is_found_again() {
    let strikes = (0..31).map(|i| 0.03 + 0.002 * f64::from(i));
    let quotes: Vec<(f64, f64)> = strikes.zip(KNOWN).collect();
    let kind = Lognormal { shift: 0.0 };
    let expected = sabr(0.3, 0.6, 0.02, 0.01);
    for &(k, volatility) in &quotes {
        let found = expected.volatility(kind, 0.039, k, 1.0).unwrap();
        close(found, volatility, 1e-12, "volatility");
    }
    for weights in [FitWeights::Equal, FitWeights::Vega] {
        let fixed = SabrCalibration::new(0.6).with_weights(weights.clone());
        let free = SabrCalibration::new(0.5)
            .with_weights(weights)
            .with_free_beta();
        for calibration in [fixed, free] {
            let fit = calibration.fit(kind, 0.039, 1.0, &quotes).unwrap();
            let found = fit.model();
            assert!(fit.has_converged() && fit.error() < 1e-11, "{found:?}");
            close(found.alpha, 0.3, 5e-8, "alpha");
            close(found.beta, 0.6, 5e-8, "beta");
            close(found.nu, 0.02, 5e-8, "nu");
            close(found.rho, 0.01, 5e-8, "rho");
            assert_eq!(fit.at_limits(), [false; 4]);
        }
    }
}

/// The cases of `testSabrGuess`: three strikes determine the model. QuantLib's guess is within
/// 0.0001 for alpha, and a fit finds it exactly.
#[test]
fn three_quotes_determine_a_model() {
    let cases = [
        (0.058, 0.271, 1.010, -0.345),
        (0.153, 0.256, 0.933, -0.321),
        (0.479, 0.255, 0.629, -0.370),
        (1.227, 0.260, 0.448, -0.429),
        (4.239, 0.263, 0.284, -0.452),
    ];
    for (years, alpha, nu, rho) in cases {
        for shift in [0.0, 0.1] {
            for kind in [Normal, Lognormal { shift }] {
                let model = sabr(alpha, 1.0, nu, rho).with_shift(shift).unwrap();
                let quote = |k: f64| (k, model.volatility(kind, 2016.0, k, years).unwrap());
                let quotes = [0.95, 1.0, 1.05].map(|m| quote(2016.0 * m));
                let calibration = SabrCalibration::new(1.0).with_shift(shift);
                for calibration in [calibration.clone(), calibration.with_exact_at_the_money()] {
                    let found = calibration.fit(kind, 2016.0, years, &quotes).unwrap();
                    let found = found.model();
                    close(found.alpha, alpha, 1e-8, "alpha");
                    close(found.nu, nu, 1e-6, "nu");
                    close(found.rho, rho, 1e-6, "rho");
                }
            }
        }
    }
}

/// Without volatility of volatility the distribution on the grid has no approximation but the grid
/// itself. Prices of the other cases come from another grid.
#[test]
fn grid_matches_known_prices() {
    let data = data();
    for (part, near, far) in [("constant", 0.03, 0.2), ("grid", 0.05, 0.1)] {
        for case in data[part].as_array().unwrap() {
            let of = |name: &str| case[name].as_f64().unwrap_or(0.0);
            let model = sabr(of("alpha"), of("beta"), of("nu"), of("rho"));
            let model = model.with_method(SabrMethod::Grid);
            let (f, years) = (of("forward"), of("years"));
            for (k, price) in nums(&case["strikes"])
                .into_iter()
                .zip(nums(&case["values"]))
            {
                let option = if k >= f {
                    OptionKind::Call
                } else {
                    OptionKind::Put
                };
                let expected = bachelier_volatility(option, price, f, k, years, 1.0).unwrap();
                let away = (k - f).abs() / (expected * years.sqrt());
                if away > 4.0 {
                    continue; // worth nothing
                }
                let found = model.volatility(Normal, f, k, years).unwrap();
                // In basis points, for a forward rate of 3%.
                let tolerance = if away < 2.5 { near } else { far } * 1e-4 * f / 0.03;
                close(found, expected, tolerance, &format!("{case} at {k}"));
                // The same price as a lognormal volatility.
                let black = Lognormal { shift: 0.0 };
                let other = model.volatility(black, f, k, years).unwrap();
                let other = black_price(option, f, k, other, years, 1.0).unwrap();
                let same = bachelier_price(option, f, k, found, years, 1.0).unwrap();
                close(other, same, 1e-12 * f, "price");
            }
        }
    }
}

/// Values that Le Floc'h and Kennedy publish in "Finite difference techniques for arbitrage-free
/// SABR": table C1, at the money, and table 1. The strike of table 1 is not given. Its prices and
/// volatilities belong to puts at 0.8.
#[test]
fn grid_matches_le_floch_and_kennedy() {
    let kind = Lognormal { shift: 0.0 };
    let model = sabr(0.35, 0.25, 1.0, -0.1).with_method(SabrMethod::Grid);
    let found = model.volatility(kind, 1.0, 1.0, 1.0).unwrap();
    close(found, 0.3772716, 5e-5, "table C1");
    let model = sabr(1.0, 0.3, 1.0, 0.9).with_method(SabrMethod::Grid);
    let found = model.volatility(kind, 1.0, 0.8, 10.0).unwrap();
    close(found, 1.98134, 4e-3, "table 1");
    let price = black_price(OptionKind::Put, 1.0, 0.8, found, 10.0, 1.0).unwrap();
    close(price, 0.79845, 3e-5, "price of table 1");
}

/// With a beta of one, rates can rise beyond all numbers within six standard deviations.
#[test]
fn wide_models_have_a_grid() {
    let kind = Lognormal { shift: 0.0 };
    // From 4000 cells and 400 steps.
    for (model, years, expected) in [
        (
            sabr(0.25, 1.0, 0.6, -0.5),
            5.0,
            [0.349006, 0.245570, 0.280695],
        ),
        (
            sabr(0.2, 1.0, 0.5, -0.3),
            10.0,
            [0.281861, 0.212016, 0.265511],
        ),
        (
            sabr(0.2, 1.0, 0.4, 0.0),
            30.0,
            [0.289409, 0.260518, 0.309033],
        ),
    ] {
        let model = model.with_method(SabrMethod::Grid);
        for (strike, expected) in [0.015, 0.03, 0.08].into_iter().zip(expected) {
            let found = model.volatility(kind, 0.03, strike, years).unwrap();
            close(found, expected, 5e-5, &format!("{strike} after {years}"));
        }
        assert!((model.negative_probabilities(kind, 0.03, years).unwrap()).is_empty());
        // Fits report them too, for the formula.
        let formula = model.with_method(SabrMethod::Formula);
        let smile = [0.015, 0.03, 0.045, 0.08]
            .map(|k| (k, formula.volatility(kind, 0.03, k, years).unwrap()));
        let fit = SabrCalibration::new(1.0).fit(kind, 0.03, years, &smile);
        close(fit.unwrap().model().nu, model.nu, 1e-5, "nu");
    }
}

/// How far both approximations are from the model itself, in basis points.
#[test]
fn methods_approximate_the_model() {
    for (case, (formula, grid)) in
        (data()["full"].as_array().unwrap().iter()).zip([(2.0, 1.1), (2.5, 1.0), (7.5, 4.0)])
    {
        let of = |name: &str| num(&case[name]);
        let model = sabr(of("alpha"), of("beta"), of("nu"), of("rho"));
        let (f, years) = (of("forward"), of("years"));
        for (k, price) in nums(&case["strikes"])
            .into_iter()
            .zip(nums(&case["values"]))
        {
            let expected = bachelier_volatility(OptionKind::Call, price, f, k, years, 1.0).unwrap();
            for (method, tolerance) in [(SabrMethod::Formula, formula), (SabrMethod::Grid, grid)] {
                let found = model.with_method(method).volatility(Normal, f, k, years);
                let what = format!("{method:?} at {k} after {years}");
                close(found.unwrap(), expected, tolerance * 1e-4, &what);
            }
        }
    }
}

/// `testConsistencyWithHagan`, for the grid of this library.
#[test]
fn grid_is_close_to_the_formula_for_usual_rates() {
    let model = sabr(0.026, 0.5, 0.4, -0.1);
    let grid = model.with_method(SabrMethod::Grid);
    for i in 1..150 {
        let k = 0.001 * f64::from(i);
        let price = |m: Sabr| {
            let volatility = m.volatility(Normal, 0.0488, k, 1.0).unwrap();
            bachelier_price(OptionKind::Call, 0.0488, k, volatility, 1.0, 1.0).unwrap()
        };
        close(price(grid), price(model), 1e-5, "price");
    }
}

/// Without a lower limit for rates, and beta zero, both methods allow negative rates.
#[test]
fn normal_models_allow_negative_rates() {
    let model = sabr(0.008, 0.0, 0.4, -0.3);
    let level = |f: f64, k: f64| model.volatility(Normal, f, k, 2.0).unwrap();
    for k in [-0.03, -0.01, 0.0, 0.02] {
        // Only the distance matters.
        close(level(-0.005, k), level(0.045, k + 0.05), 1e-16, "moved");
        let grid = model.with_method(SabrMethod::Grid);
        let found = grid.volatility(Normal, -0.005, k, 2.0).unwrap();
        close(found, level(-0.005, k), 1.5e-4, "grid");
    }
    // At the money the series holds: alpha (1 + (2 - 3 rho^2) nu^2 T / 24).
    let expected = 0.008 * (1.0 + (2.0 - 0.27) * 0.16 * 2.0 / 24.0);
    close(level(-0.005, -0.005), expected, 1e-17, "at the money");
    assert!(
        model
            .volatility(Lognormal { shift: 0.0 }, -0.005, 0.01, 2.0)
            .is_err()
    );
}

/// Differences of prices confirm where probabilities are negative, and how much.
#[test]
fn negative_probabilities_are_found() {
    let cases = [
        (sabr(0.35, 0.25, 1.0, -0.1), 1.0, 1.0),
        (sabr(0.033, 0.5, 0.35, -0.2), 0.03, 15.0),
        (
            sabr(0.05, 0.5, 0.3, -0.3).with_shift(0.01).unwrap(),
            0.01,
            10.0,
        ),
    ];
    for (model, forward, years) in cases {
        for kind in [Normal, Lognormal { shift: model.shift }] {
            let found = model.negative_probabilities(kind, forward, years).unwrap();
            let call = |k: f64| {
                let volatility = model.volatility(kind, forward, k, years).unwrap();
                let (f, k, call) = (forward, k, OptionKind::Call);
                match kind {
                    Lognormal { shift } => {
                        black_price(call, f + shift, k + shift, volatility, years, 1.0)
                    }
                    _ => bachelier_price(call, f, k, volatility, years, 1.0),
                }
                .unwrap()
            };
            let h = 1e-5 * (forward + model.shift);
            let second = |k: f64| call(k + h) - 2.0 * call(k) + call(k - h);
            let below = |k: f64| (call(k + h) - call(k - h)) / (2.0 * h);
            assert!(!found.is_empty(), "{model:?} {kind:?}");
            for range in &found {
                let width = range.to - range.from;
                assert!(second(range.from + 0.5 * width) < 0.0);
                assert!(second(range.to + 0.05 * width + 3.0 * h) > 0.0, "{range:?}");
                let inside = range.from + 3.0 * h;
                let expected = below(range.to) - below(inside);
                let missed = (below(inside) - below(inside + h)).abs() * 10.0;
                close(range.probability, expected, 1e-6 + missed, "probability");
            }
            let grid = model.with_method(SabrMethod::Grid);
            let none = grid.negative_probabilities(kind, forward, years).unwrap();
            assert!(none.is_empty());
        }
    }
    let calm = sabr(0.02, 0.5, 0.2, 0.0).with_shift(0.03).unwrap();
    let none = calm.negative_probabilities(Normal, 0.03, 2.0).unwrap();
    assert!(none.is_empty(), "{none:?}");
}

/// Calls on the grid fall and bend upwards as the strike rises, also over long times.
#[test]
fn grid_has_no_arbitrage() {
    let model = sabr(0.0327, 0.5, 0.35, -0.2).with_method(SabrMethod::Grid);
    for years in [0.1, 10.0, 30.0] {
        let call = |i: i32| {
            let k = 0.002 * f64::from(i);
            let volatility = model.volatility(Normal, 0.06, k, years).unwrap();
            bachelier_price(OptionKind::Call, 0.06, k, volatility, years, 1.0).unwrap()
        };
        let calls: Vec<f64> = (0..120).map(call).collect();
        for w in calls.windows(3) {
            assert!(w[1] <= w[0] + 1e-13 && w[0] - w[1] <= 0.002 + 1e-13);
            assert!(w[0] - 2.0 * w[1] + w[2] > -1e-11, "{w:?} {years}");
        }
    }
}

const TODAY: (i32, u32, u32) = (2026, 3, 16);

fn today() -> Date {
    Date::new(TODAY.0, TODAY.1, TODAY.2).unwrap()
}

fn rates() -> Market {
    let quotes = [
        ("1Y", 0.0201),
        ("5Y", 0.0229),
        ("10Y", 0.0256),
        ("30Y", 0.0262),
    ];
    let terms = [
        ("DEP-6M", 0.0213),
        ("2Y", 0.0223),
        ("5Y", 0.0245),
        ("10Y", 0.0271),
        ("30Y", 0.0270),
    ];
    Market::new(today())
        .with_ois_curve(Estr, &quotes)
        .unwrap()
        .with_term_curve(Euribor6M, "ESTR", &terms)
        .unwrap()
}

fn models(shift: f64, method: SabrMethod) -> [Sabr; 4] {
    [
        (0.036, 0.6, -0.1),
        (0.034, 0.45, -0.2),
        (0.033, 0.35, -0.25),
        (0.031, 0.3, -0.15),
    ]
    .map(|(alpha, nu, rho)| {
        let model = sabr(alpha, 0.5, nu, rho).with_shift(shift).unwrap();
        model.with_method(method)
    })
}

/// A market with models for caps and swaptions on both indices.
fn modelled(kind: VolatilityKind, shift: f64, method: SabrMethod) -> Market {
    let [a, b, c, d] = models(shift, method);
    let date = |y: i32| Date::new(y, 3, 16).unwrap();
    let caps = CapletVolatility::by_sabr(&[(date(2027), a), (date(2029), b), (date(2032), c)]);
    let caps = caps.unwrap().with_kind(kind).unwrap();
    let swaps = SwaptionVolatility::by_sabr(&[
        (tenor("1Y").into(), vec![(tenor("2Y"), a), (tenor("5Y"), b)]),
        (tenor("5Y").into(), vec![(tenor("2Y"), c), (tenor("5Y"), d)]),
    ]);
    let swaps = swaps.unwrap().with_kind(kind).unwrap();
    let mut market = rates();
    for index in [RateIndex::from(Euribor6M), Estr.into()] {
        market = market
            .with_caplet_volatility(index, caps.clone())
            .and_then(|m| m.with_swaption_volatility(index, swaps.clone()))
            .unwrap();
    }
    market
}

/// Differences of a price by one number, as precise as the method allows: the number of cells of a
/// grid can change, which moves prices by about 1e-9 of the notional.
fn check(method: SabrMethod, slope: f64, what: &str, price: impl Fn(f64) -> f64) {
    let (h, least, relative) = match method {
        SabrMethod::Formula => (1e-6, 1e-4, 1e-6),
        _ => (3e-5, 0.1, 1e-4),
    };
    let expected = (price(h) - price(-h)) / (2.0 * h);
    close(slope, expected, relative * expected.abs() + least, what);
}

fn moved_by(quotes: &[(String, f64)], place: usize, h: f64) -> Vec<f64> {
    let mut all: Vec<f64> = quotes.iter().map(|q| q.1).collect();
    all[place] += h;
    all
}

#[test]
fn sensitivities_match_differences() {
    for method in [SabrMethod::Formula, SabrMethod::Grid] {
        for kind in [Normal, Lognormal { shift: 0.02 }] {
            let market = modelled(kind, 0.02, method);
            for index in [RateIndex::from(Euribor6M), Estr.into()] {
                let cap = CapFloor::new(index, today(), tenor("3Y"), RateLimits::Cap(0.03))
                    .and_then(|c| c.with_notional(1e4))
                    .unwrap()
                    .with_discount_curve("ESTR");
                let option = Swaption::from_tenors(index, today(), tenor("2Y"), tenor("4Y"))
                    .and_then(|s| s.with_fixed_rate(0.021)?.with_notional(1e4))
                    .unwrap()
                    .with_discount_curve("ESTR");
                let cap_price = |m: &Market| cap.price(m).unwrap().npv;
                let option_price = |m: &Market| option.price(m).unwrap().npv;
                for curve in ["ESTR", "EURIBOR-6M"] {
                    let caps = cap.quote_sensitivities(&market, curve).unwrap();
                    let options = option.quote_sensitivities(&market, curve).unwrap();
                    let quotes = market.quotes(curve).unwrap();
                    assert_eq!((quotes.len(), quotes.len()), (caps.len(), options.len()));
                    for (i, (label, rate)) in quotes.iter().enumerate() {
                        let moved = |h: f64| market.with_quote(curve, label, rate + h).unwrap();
                        let what = format!("{method:?} {kind:?} {index} {curve} {label}");
                        check(method, caps[i], &what, |h| cap_price(&moved(h)));
                        check(method, options[i], &what, |h| option_price(&moved(h)));
                    }
                }
                // By the parameters of the models.
                let given = market.caplet_volatility_quotes(index).unwrap();
                let slopes = cap.volatility_sensitivities(&market).unwrap();
                assert_eq!(given.len(), slopes.len());
                for (i, slope) in slopes.into_iter().enumerate() {
                    check(method, slope, &format!("{index} cap {}", given[i].0), |h| {
                        let quotes = moved_by(&given, i, h);
                        cap_price(
                            &market
                                .with_caplet_volatility_quotes(index, &quotes)
                                .unwrap(),
                        )
                    });
                }
                let given = market.swaption_volatility_surface(index).unwrap().quotes();
                let slopes = option.volatility_sensitivities(&market).unwrap();
                assert_eq!(given.len(), slopes.len());
                for (i, slope) in slopes.into_iter().enumerate() {
                    check(
                        method,
                        slope,
                        &format!("{index} swaption {}", given[i].0),
                        |h| {
                            let quotes = moved_by(&given, i, h);
                            let moved = market.with_swaption_volatility_quotes(index, &quotes);
                            option_price(&moved.unwrap())
                        },
                    );
                }
            }
        }
    }
}

#[test]
fn parameters_are_interpolated() {
    let market = modelled(Normal, 0.02, SabrMethod::Formula);
    let [a, b, c, d] = models(0.02, SabrMethod::Formula);
    let labels: Vec<String> = (market.swaption_volatility_surface(Estr).unwrap().quotes())
        .into_iter()
        .map(|q| q.0)
        .collect();
    assert_eq!(
        labels[..4],
        ["1Y 2Y ALPHA", "1Y 2Y NU", "1Y 2Y RHO", "1Y 5Y ALPHA"]
    );
    assert_eq!(labels[12], "SHIFT");
    let given = market.caplet_volatility_quotes(Estr).unwrap();
    assert_eq!(given[3], ("2029-03-16 ALPHA".to_owned(), 0.034));
    let surface = market.caplet_volatility_surface(Estr).unwrap();
    assert_eq!(
        surface.sabr_models()[2],
        (Date::new(2032, 3, 16).unwrap(), c)
    );

    // Halfway between two dates and two lengths.
    let years = |date: Date| DayCount::Actual365Fixed.year_fraction(today(), date);
    let mean = |x: Sabr, y: Sabr, s: f64| {
        let between = |p: f64, q: f64| p * (1.0 - s) + q * s;
        Sabr::new(
            between(x.alpha, y.alpha),
            0.5,
            between(x.nu, y.nu),
            between(x.rho, y.rho),
        )
        .and_then(|m| m.with_shift(0.02))
        .unwrap()
    };
    let (from, to) = (
        Date::new(2027, 3, 16).unwrap(),
        Date::new(2029, 3, 16).unwrap(),
    );
    let date = Date::new(2027, 9, 16).unwrap();
    let share = (years(date) - years(from)) / (years(to) - years(from));
    let expected = (mean(a, b, share).volatility(Normal, 0.021, 0.03, years(date))).unwrap();
    let found = market.caplet_volatility(Estr, date, 0.03, 0.021).unwrap();
    close(found, expected, 1e-15, "caplet");
    let expiry = Date::new(2031, 3, 17).unwrap();
    let half = mean(c, d, 1.0 / 3.0).volatility(Normal, 0.028, 0.02, years(expiry));
    let found = market.swaption_volatility(Estr, expiry, tenor("3Y"), 0.02, 0.028);
    close(found.unwrap(), half.unwrap(), 1e-15, "swaption");

    // One shift moves every volatility, and prices by the sum of their vegas.
    let moved = market.with_swaption_volatility_shift(Estr, 1e-4).unwrap();
    let shifted = moved.swaption_volatility(Estr, expiry, tenor("3Y"), 0.02, 0.028);
    let before = market.swaption_volatility(Estr, expiry, tenor("3Y"), 0.02, 0.028);
    close(shifted.unwrap() - before.unwrap(), 1e-4, 1e-15, "shift");
    let moved = market.with_caplet_volatility_shift(Estr, 1e-4).unwrap();
    let shifted = moved.caplet_volatility(Estr, date, 0.03, 0.021).unwrap();
    close(shifted - expected, 1e-4, 1e-15, "shift");

    // A rate that cannot fall below -2% makes this option certain.
    let low = market.caplet_volatility(Estr, date, -0.02, 0.021).unwrap();
    assert_eq!(low, 0.0);
    let floor = CapFloor::new(Estr, today(), tenor("1Y"), RateLimits::Floor(-0.03)).unwrap();
    assert_eq!(floor.price(&market).unwrap().npv, 0.0);
}

/// Smiles on a few swaps, and volatilities at the money for more.
#[test]
fn swaption_market_is_fitted() {
    let at_the_money = [
        ("1Y", [0.0082, 0.0080, 0.0077]),
        ("3Y", [0.0083, 0.0080, 0.0076]),
        ("10Y", [0.0076, 0.0074, 0.0070]),
    ]
    .map(|(expiry, row)| {
        let row = ["2Y", "5Y", "10Y"].map(tenor).into_iter().zip(row);
        (tenor(expiry).into(), row.collect())
    });
    let smile = |down: f64, up: f64| {
        vec![
            (FromForward(-0.01), 0.0009 * down),
            (FromForward(-0.005), 0.00035 * down),
            (FromForward(0.005), 0.00015 * up),
            (FromForward(0.01), 0.0006 * up),
        ]
    };
    let smiles = [
        (
            tenor("1Y").into(),
            vec![
                (tenor("2Y"), smile(1.1, 1.2)),
                (tenor("10Y"), smile(1.0, 1.0)),
            ],
        ),
        (
            tenor("10Y").into(),
            vec![
                (tenor("2Y"), smile(0.7, 0.8)),
                (tenor("10Y"), smile(0.5, 0.6)),
            ],
        ),
    ];
    let volatility = SwaptionVolatility::at_the_money(&at_the_money)
        .and_then(|v| v.with_smiles(&smiles))
        .unwrap();
    let market = rates()
        .with_swaption_volatility(Euribor6M, volatility)
        .unwrap();
    let calibration = SabrCalibration::new(0.5).with_shift(0.03);
    let fit = calibration
        .fit_swaptions(&market, Euribor6M, Some("ESTR"))
        .unwrap();
    let names: Vec<&str> = fit.smiles().iter().map(|s| s.0.as_str()).collect();
    assert_eq!(names, ["1Y 2Y", "1Y 10Y", "10Y 2Y", "10Y 10Y"]);
    assert!(fit.largest_error() < 1.5e-4, "{}", fit.largest_error());

    // Every quote at the money is returned, and smiles are as the report says.
    let price = |m: &Market, expiry: &str, length: &str, away: f64| {
        let option = Swaption::from_tenors(Euribor6M, today(), tenor(expiry), tenor(length))
            .unwrap()
            .with_discount_curve("ESTR")
            .at_the_money(&rates())
            .unwrap();
        let strike = option.swap().fixed_rate() + away;
        let option = option.with_fixed_rate(strike).unwrap();
        option.price(m).unwrap().volatility
    };
    for expiry in ["1Y", "3Y", "10Y"] {
        for length in ["2Y", "5Y", "10Y"] {
            let (old, new) = (
                price(&market, expiry, length, 0.0),
                price(fit.market(), expiry, length, 0.0),
            );
            close(new, old, 1e-14, &format!("{expiry} {length}"));
        }
    }
    for (name, fit_of) in fit.smiles() {
        let (expiry, length) = name.split_once(' ').unwrap();
        for quote in fit_of.quotes() {
            let away = quote.strike - fit_of.forward();
            let found = price(fit.market(), expiry, length, away);
            close(found, quote.fitted, 1e-13, name);
            close(
                price(&market, expiry, length, away),
                quote.quoted,
                1e-14,
                name,
            );
        }
    }

    // Models that made a market are found again, by strike.
    let made = modelled(Normal, 0.02, SabrMethod::Formula);
    let strikes = [0.005, 0.015, 0.025, 0.035, 0.05];
    let models = made
        .swaption_volatility_surface(Euribor6M)
        .unwrap()
        .sabr_models();
    let rows = ["1Y", "5Y"].map(|expiry| {
        let row = ["2Y", "5Y"].map(|length| {
            let at = |k: f64| {
                let option =
                    Swaption::from_tenors(Euribor6M, today(), tenor(expiry), tenor(length));
                let option = option.unwrap().with_fixed_rate(k).unwrap();
                let value = option.price(&made).unwrap();
                (oxi_ito::SwaptionStrike::Rate(k), value.volatility)
            };
            (tenor(length), strikes.map(at).to_vec())
        });
        (tenor(expiry).into(), row.to_vec())
    });
    let quoted = SwaptionVolatility::by_strike(&rows).unwrap();
    let quoted = rates().with_swaption_volatility(Euribor6M, quoted).unwrap();
    let calibration = SabrCalibration::new(0.5).with_shift(0.02);
    let fit = calibration.fit_swaptions(&quoted, Euribor6M, None).unwrap();
    for ((_, found), (_, _, expected)) in fit.smiles().iter().zip(models) {
        close(found.model().alpha, expected.alpha, 1e-8, "alpha");
        close(found.model().nu, expected.nu, 1e-6, "nu");
        close(found.model().rho, expected.rho, 1e-6, "rho");
    }
}

#[test]
fn cap_market_is_fitted() {
    // Smiles of single periods, made by models and found again.
    for index in [RateIndex::from(Euribor6M), Estr.into()] {
        for whole in [false, true] {
            let made = modelled(Normal, 0.02, SabrMethod::Formula);
            let models = made.caplet_volatility_surface(index).unwrap().sabr_models();
            let strikes = [0.0, 0.01, 0.02, 0.03, 0.05];
            let forward = |date: Date| {
                // Only for overnight rates whose dates are last fixings is the start earlier.
                let calendar = index.calendar();
                let start = match index {
                    RateIndex::Term(_) => calendar.add_business_days(date, 2).unwrap(),
                    _ if whole => {
                        let end = calendar.add_business_days(date, 1).unwrap();
                        let back = oxi_ito::Convention::ModifiedFollowing;
                        calendar.advance(end, tenor("-3M"), back, false).unwrap()
                    }
                    _ => date,
                };
                let length = match index {
                    RateIndex::Term(_) => tenor("6M"),
                    _ => tenor("3M"),
                };
                let cap = CapFloor::starting(index, start, length, RateLimits::Cap(0.02));
                cap.unwrap().price(&made).unwrap().caplets[0].forward
            };
            let rows: Vec<_> = (models.iter())
                .map(|&(date, model)| {
                    let years = DayCount::Actual365Fixed.year_fraction(today(), date);
                    let f = forward(date);
                    let at = |k: f64| (k, model.volatility(Normal, f, k, years).unwrap());
                    (date, strikes.map(at).to_vec())
                })
                .collect();
            let mut quoted = CapletVolatility::by_strike(&rows).unwrap();
            if whole {
                quoted = quoted.with_whole_periods();
            }
            let market = rates().with_caplet_volatility(index, quoted).unwrap();
            let calibration = SabrCalibration::new(0.5).with_shift(0.02);
            let fit = calibration.fit_caplets(&market, index, None).unwrap();
            for ((name, found), (date, expected)) in fit.smiles().iter().zip(models) {
                assert_eq!(*name, date.to_string());
                close(found.model().alpha, expected.alpha, 1e-8, "alpha");
                close(found.model().nu, expected.nu, 1e-6, "nu");
                close(found.model().rho, expected.rho, 1e-6, "rho");
            }
            let found = fit
                .market()
                .caplet_volatility(index, rows[1].0, 0.03, 0.022);
            assert!(found.is_ok());
        }
    }

    // Smiles solved from quotes for whole caps.
    let smile = |level: f64| {
        let at = |(k, v): (f64, f64)| (oxi_ito::CapStrike::Rate(k), level + v);
        [(0.01, 0.0005), (0.02, 0.0), (0.03, 0.0001), (0.04, 0.0006)]
            .map(at)
            .to_vec()
    };
    let rows = [("1Y", 0.0071), ("3Y", 0.0078), ("7Y", 0.0074)];
    let rows = rows.map(|(length, level)| (tenor(length), smile(level)));
    let quotes = CapQuotes::by_strike(Euribor6M, &rows).unwrap();
    let market = rates().with_cap_quotes(quotes).unwrap();
    let calibration = SabrCalibration::new(0.5).with_shift(0.03);
    let fit = calibration.fit_caplets(&market, Euribor6M, None).unwrap();
    assert!(fit.largest_error() < 1e-4, "{}", fit.largest_error());
    let cap = CapFloor::new(Euribor6M, today(), tenor("7Y"), RateLimits::Cap(0.025)).unwrap();
    let (old, new) = (
        cap.price(&market).unwrap(),
        cap.price(fit.market()).unwrap(),
    );
    close(new.npv, old.npv, 2.0 * 1e-4 * old.vega, "cap");
}

#[test]
fn fits_report_their_quality() {
    let model = sabr(0.035, 0.5, 0.45, -0.25).with_shift(0.02).unwrap();
    let strikes = [0.0, 0.01, 0.02, 0.025, 0.03, 0.04, 0.06];
    let noise = [0.3, -0.5, 0.2, 0.0, 0.4, -0.3, 0.1].map(|x| x * 1e-5);
    let quote = |k: f64| model.volatility(Normal, 0.025, k, 4.0).unwrap();
    let quotes: Vec<_> = (strikes.iter().zip(noise))
        .map(|(&k, e)| (k, quote(k) + e))
        .collect();
    let calibration = SabrCalibration::new(0.5).with_shift(0.02);
    let fit = calibration.fit(Normal, 0.025, 4.0, &quotes).unwrap();
    assert!(fit.error() > 1e-7 && fit.largest_error() < 1e-5);
    // Errors of half a basis point explain how far the parameters moved.
    let found = fit.model();
    let moved = [found.alpha - 0.035, 0.0, found.nu - 0.45, found.rho + 0.25];
    for (x, spread) in moved.into_iter().zip(fit.uncertainty(5e-6)) {
        assert!(x.abs() <= 2.0 * spread, "{x} {spread}");
    }
    assert_eq!(fit.labels(), ["ALPHA", "BETA", "NU", "RHO"]);
    // With beta free, parameters are much less certain.
    let free = calibration.clone().with_free_beta();
    let free = free.fit(Normal, 0.025, 4.0, &quotes).unwrap();
    assert!(free.uncertainty(5e-6)[3] > 3.0 * fit.uncertainty(5e-6)[3]);
    assert!(free.error() <= fit.error());

    // An exact quote at the money, and one that does not count.
    let exact = calibration.clone().with_exact_at_the_money();
    let mut weights = vec![1.0; 7];
    weights[6] = 0.0;
    let exact = exact.with_weights(FitWeights::Each(weights));
    let fit = exact.fit(Normal, 0.025, 4.0, &quotes).unwrap();
    close(fit.quotes()[3].fitted, quotes[3].1, 1e-16, "at the money");
    assert!(fit.quotes()[6].weight == 0.0 && fit.error() < 1e-5);

    // Quotes from the grid are fitted by the grid, and not by the formula after so long.
    let low = sabr(0.033, 0.5, 0.5, -0.2).with_method(SabrMethod::Grid);
    let quotes = [0.002, 0.01, 0.02, 0.03, 0.05, 0.08]
        .map(|k| (k, low.volatility(Normal, 0.03, k, 15.0).unwrap()));
    let calibration = SabrCalibration::new(0.5);
    let formula = calibration.fit(Normal, 0.03, 15.0, &quotes).unwrap();
    let grid = calibration.with_method(SabrMethod::Grid);
    let grid = grid.fit(Normal, 0.03, 15.0, &quotes).unwrap();
    assert!(grid.error() < 1e-9 && grid.negative_probabilities().is_empty());
    close(grid.model().nu, 0.5, 1e-5, "nu");
    assert!(formula.error() > 1e-5, "{}", formula.error());
}

#[test]
fn mistakes_are_reported() {
    fn text<T: std::fmt::Debug>(r: Result<T, Error>) -> String {
        r.unwrap_err().to_string()
    }
    for (a, b, n, r) in [
        (0.0, 0.5, 0.3, 0.0),
        (0.1, 1.1, 0.3, 0.0),
        (0.1, 0.5, -0.3, 0.0),
        (0.1, 0.5, 0.3, 1.0),
        (f64::NAN, 0.5, 0.3, 0.0),
    ] {
        assert!(text(Sabr::new(a, b, n, r)).starts_with("a SABR model needs"));
    }
    let model = sabr(0.035, 0.5, 0.4, -0.2);
    assert!(model.with_shift(-0.01).is_err());
    assert!(text(model.volatility(Normal, -0.001, 0.01, 1.0)).contains("larger shift"));
    assert!(model.volatility(Normal, 0.02, 0.01, -1.0).is_err());
    assert!(model.volatility(Normal, 0.02, f64::NAN, 1.0).is_err());
    let other = Lognormal { shift: 0.01 };
    assert!(text(model.volatility(other, 0.02, 0.01, 1.0)).contains("shift of 0"));
    assert!(model.with_at_the_money(Normal, 0.02, 1.0, 0.0).is_err());

    let (d1, d2) = (
        Date::new(2027, 3, 16).unwrap(),
        Date::new(2028, 3, 16).unwrap(),
    );
    let mixed = CapletVolatility::by_sabr(&[(d1, model), (d2, sabr(0.03, 0.6, 0.4, 0.0))]);
    assert!(text(mixed).contains("same beta"));
    let caps = CapletVolatility::by_sabr(&[(d1, model), (d2, model)]).unwrap();
    assert!(caps.clone().with_kind(other).is_err());
    assert!(
        caps.clone()
            .with_quotes(&[0.03, 0.4, -0.2, 0.03, 0.4, -2.0, 0.0])
            .is_err()
    );
    let market = rates().with_caplet_volatility(Estr, caps).unwrap();
    let missing = market.caplet_volatility(Estr, d1, 0.02, f64::NAN);
    assert!(text(missing).contains("needs the forward rate"));
    let low = market.with_caplet_volatility_shift(Estr, -0.1).unwrap();
    assert!(text(low.caplet_volatility(Estr, d1, 0.02, 0.02)).contains("negative"));
    let swaps = SwaptionVolatility::by_sabr(&[(tenor("1Y").into(), vec![(tenor("5Y"), model)])]);
    let smile = vec![(tenor("5Y"), vec![(FromForward(0.01), 0.001)])];
    assert!(
        swaps
            .unwrap()
            .with_smiles(&[(tenor("1Y").into(), smile)])
            .is_err()
    );

    let calibration = SabrCalibration::new(0.5);
    let quotes = [(0.01, 0.008), (0.02, 0.0075), (0.03, 0.0078)];
    let fit = |c: &SabrCalibration, q: &[(f64, f64)]| text(c.fit(Normal, 0.021, 1.0, q));
    assert!(fit(&calibration, &quotes[..2]).contains("at least 3"));
    assert!(fit(&calibration.clone().with_free_beta(), &quotes).contains("at least 4"));
    let exact = calibration.clone().with_exact_at_the_money();
    assert!(fit(&exact, &quotes).contains("no quote at the money"));
    assert!(fit(&calibration, &[(-0.01, 0.008), quotes[1], quotes[2]]).contains("larger shift"));
    assert!(fit(&calibration, &[quotes[1], quotes[0], quotes[2]]).contains("increase"));
    let flat = rates().with_swaption_volatility(Estr, SwaptionVolatility::flat(0.008).unwrap());
    let flat = flat.unwrap();
    assert!(text(calibration.fit_swaptions(&flat, Estr, None)).contains("no smile"));
    assert!(text(calibration.fit_caplets(&market, Estr, None)).contains("no smile"));
    let free = calibration.with_free_beta();
    let row = quotes.to_vec();
    let caps = CapletVolatility::by_strike(&[(d1, row.clone()), (d2, row)]).unwrap();
    let market = rates().with_caplet_volatility(Estr, caps).unwrap();
    assert!(text(free.fit_caplets(&market, Estr, None)).contains("only be fitted to one"));
    // The grid stops where the formula would go on.
    let wild = sabr(0.05, 0.5, 99.0, 0.0).with_method(SabrMethod::Grid);
    assert!(text(wild.volatility(Normal, 0.03, 0.03, 30.0)).contains("grid"));
}

#[test]
fn flat_curve_is_enough() {
    let curve = DiscountCurve::flat(today(), 0.02, DayCount::Actual365Fixed).unwrap();
    let market = Market::new(today()).with_curve("ESTR", curve);
    let model = sabr(0.04, 0.5, 0.0, 0.0).with_method(SabrMethod::Grid);
    let swaps = SwaptionVolatility::by_sabr(&[(tenor("2Y").into(), vec![(tenor("5Y"), model)])]);
    let market = market
        .with_swaption_volatility(Estr, swaps.unwrap())
        .unwrap();
    let option = Swaption::from_tenors(Estr, today(), tenor("2Y"), tenor("5Y")).unwrap();
    let value = option
        .at_the_money(&market)
        .unwrap()
        .price(&market)
        .unwrap();
    let (forward, years) = (value.forward.unwrap(), 2.0);
    let expected = model.volatility(Normal, forward, forward, years).unwrap();
    close(value.volatility, expected, 1e-7, "volatility");
}
