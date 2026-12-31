// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1 (test-suite/fdheston.cpp, test-suite/hestonmodel.cpp).
// Copyright (C) 2005, 2007, 2008, 2009, 2010, 2012, 2014, 2017 Klaus Spanderen
// Copyright (C) 2014 Johannes Göttker-Schnetmann
// Copyright (C) 2022 Ignacio Anguita

//! QuantLib's tests of finite differences and simulation under the model of Heston, with its
//! published values and tolerances.
//!
//! Left out:
//! - `testFdmHestonEuropeanWithDividends` and `testFdVanillaWithDividendsVsCached`: there the
//!   price of the model falls by a cash dividend. In oxi-ito the model describes the price
//!   without the known value of dividends, so that all methods agree with the closed form,
//! - `testFdmHestonVarianceMesher`, `testMethodOfLinesAndCN` and the explicit scheme, which
//!   are about parts of QuantLib that oxi-ito does not have,
//! - `testFdmHestonIntradayPricing`, which needs times within a day.
//!
//! Other cases read their expected values from fixtures/heston_paths.json.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    AmericanOption, AsianOption, Barrier, BarrierOption, Date, DayCount, DiscountCurve,
    EuropeanOption, FiniteDifferenceEngine, Heston, Knock, Market, MonteCarloEngine, OptionKind,
    PricingEngine, Underlying, Volatility,
};
use serde_json::Value;

fn day(year: i32, month: u32, day: u32) -> Date {
    Date::new(year, month, day).unwrap()
}

/// A spot price, the interest rate and the dividend yield.
type Terms = (f64, f64, f64);

fn market(
    today: Date,
    count: DayCount,
    (spot, rate, paid): Terms,
    volatility: Volatility,
) -> Market {
    let flat = |rate| DiscountCurve::flat(today, rate, count).unwrap();
    let share = Underlying::new(spot, "r").unwrap();
    Market::new(today)
        .with_curve("r", flat(rate))
        .with_curve("q", flat(paid))
        .with_underlying("S", share.with_dividend_curve("q"))
        .with_volatility("S", volatility.with_day_count(count).unwrap())
        .unwrap()
}

fn heston([v0, speed, level, size, correlation]: [f64; 5]) -> Volatility {
    Volatility::heston(Heston {
        initial_variance: v0,
        mean_reversion: speed,
        long_term_variance: level,
        volatility_of_variance: size,
        correlation,
        jumps: None,
    })
    .unwrap()
}

fn grid(prices: usize, steps: usize) -> FiniteDifferenceEngine {
    FiniteDifferenceEngine::default()
        .with_size(prices, steps)
        .unwrap()
}

const A365: DayCount = DayCount::Actual365Fixed;

/// `testFdmHestonBarrierVsBlackScholes`, with values from E. G. Haug, "Option pricing
/// formulas" (1998), page 72: all kinds, levels and strikes at one volatility.
#[test]
fn barriers_with_a_calm_variance_match_black() {
    let today = day(2004, 3, 28);
    for (rate, paid, days, volatility) in [(0.08, 0.04, 180, 0.25), (0.08, 0.0, 365, 0.3)] {
        let terms = (100.0, rate, paid);
        let variance = volatility * volatility;
        let calm = heston([variance, 1.0, variance, 0.005, 0.0]);
        let calm = market(today, A365, terms, calm);
        let black = market(today, A365, terms, Volatility::flat(volatility).unwrap());
        for level in [Barrier::below(95.0), Barrier::above(105.0)] {
            for knock in [Knock::In, Knock::Out] {
                for kind in [Call, Put] {
                    for strike in [90.0, 100.0, 110.0] {
                        let expiry = today.add_days(days).unwrap();
                        let level = level.clone().unwrap();
                        let option = BarrierOption::new("S", kind, strike, expiry, knock, level);
                        let option = option.unwrap().with_rebate(3.0).unwrap();
                        let expected = option.price(&black).unwrap().npv;
                        let option = option.with_finite_differences(grid(100, 100));
                        let found = option.price(&calm).unwrap().npv;
                        assert!(
                            (found / expected - 1.0).abs() < 0.0025,
                            "{knock:?} {level:?} {kind:?} {strike}: {found} {expected}"
                        );
                    }
                }
            }
        }
    }
}

/// `testFdmHestonBarrier` and `testFdBarrierVsCached`.
#[test]
fn barriers_match_published_values() {
    let model = heston([0.04, 2.5, 0.04, 0.66, -0.8]);
    let world = market(day(2004, 3, 28), A365, (100.0, 0.05, 0.0), model);
    let level = Barrier::above(135.0).unwrap();
    let option = BarrierOption::new("S", Call, 100.0, day(2005, 3, 28), Knock::Out, level);
    let found = option.unwrap().price(&world).unwrap();
    assert!((found.npv - 9.1530).abs() < 0.01, "{found:?}");
    assert!((found.delta - 0.5218).abs() < 0.01, "{found:?}");
    assert!((found.gamma + 0.0354).abs() < 0.01, "{found:?}");

    let today = day(2026, 3, 16);
    let model = heston([0.0625, 1.0, 0.0625, 0.001, 0.0]);
    let world = market(today, DayCount::Actual360, (100.0, 0.08, 0.04), model);
    for (knock, expected) in [(Knock::Out, 9.0246), (Knock::In, 7.7627)] {
        let level = Barrier::below(95.0).unwrap();
        let expiry = today.add_days(180).unwrap();
        let option = BarrierOption::new("S", Call, 90.0, expiry, knock, level).unwrap();
        let found = option.with_rebate(3.0).unwrap().price(&world).unwrap().npv;
        assert!((found - expected).abs() < 1e-3, "{knock:?}: {found}");
    }
}

/// `testFdmHestonAmerican`, `testFdAmerican` and `testFdmHestonIkonenToivanen`, whose values
/// are from S. Ikonen and J. Toivanen, "Efficient numerical methods for pricing American
/// options under stochastic volatility".
#[test]
fn american_options_match_published_values() {
    let model = heston([0.04, 2.5, 0.04, 0.66, -0.8]);
    let world = market(day(2004, 3, 28), A365, (100.0, 0.05, 0.0), model);
    let option = AmericanOption::new("S", Put, 100.0, day(2005, 3, 28)).unwrap();
    let found = option.price(&world).unwrap();
    // QuantLib allows 0.01, but its value is from few variances. With 300 of them, and more
    // steps, version 1.44.1 gives 5.67324.
    assert!((found.npv - 5.66032).abs() < 0.02, "{found:?}");
    assert!((found.npv - 5.67324).abs() < 0.005, "{found:?}");
    assert!((found.delta + 0.30065).abs() < 0.01, "{found:?}");
    assert!((found.gamma - 0.02202).abs() < 0.01, "{found:?}");

    let (today, count) = (day(2004, 12, 27), DayCount::ActualActualIsda);
    let terms = (100.0, 0.05, 0.03);
    let option = AmericanOption::new("S", Put, 95.0, day(2006, 3, 28)).unwrap();
    let calm = heston([0.04, 1.0, 0.04, 0.001, 0.0]);
    let found = option.price(&market(today, count, terms, calm)).unwrap();
    let black = market(today, count, terms, Volatility::flat(0.2).unwrap());
    let expected = option.price(&black).unwrap();
    assert!((found.npv - expected.npv).abs() < 1e-3, "{found:?}");

    let option = AmericanOption::new("S", Put, 10.0, day(2004, 6, 26)).unwrap();
    for (spot, expected) in [
        (8.0, 2.0),
        (9.0, 1.10763),
        (10.0, 0.520038),
        (11.0, 0.213681),
        (12.0, 0.082046),
    ] {
        let model = heston([0.0625, 5.0, 0.16, 0.9, 0.1]);
        let terms = (spot, 0.1, 0.0);
        let world = market(day(2004, 3, 28), DayCount::Actual360, terms, model);
        let found = option.price(&world).unwrap().npv;
        assert!(
            (found - expected).abs() < 1e-3,
            "{spot}: {found} {expected}"
        );
    }
}

/// `testFdmHestonBlackScholes`, `testFdVanillaVsCached` and `testFdmHestonConvergence`, whose
/// models are those of K. J. in 't Hout and S. Foulon.
#[test]
fn european_options_on_a_grid_match() {
    let today = day(2004, 3, 28);
    for spot in [8.0, 9.0, 10.0, 11.0, 12.0] {
        let terms = (spot, 0.1, 0.0);
        let on = |volatility| market(today, DayCount::Actual360, terms, volatility);
        let option = EuropeanOption::new("S", Put, 10.0, day(2004, 6, 26)).unwrap();
        let black = option.price(&on(Volatility::flat(0.25).unwrap())).unwrap();
        let calm = on(heston([0.0625, 1.0, 0.0625, 1e-4, 0.0]));
        let option = option.with_finite_differences(FiniteDifferenceEngine::default());
        let found = option.price(&calm).unwrap();
        assert!((found.npv - black.npv).abs() < 1e-4, "{spot}: {found:?}");
    }
    let model = heston([0.3, 1.16, 0.2, 0.8, 0.8]);
    let count = DayCount::ActualActualIsda;
    let world = market(day(2004, 12, 27), count, (1.05, 0.7, 0.4), model);
    let option = EuropeanOption::new("S", Put, 1.05, day(2005, 3, 28)).unwrap();
    let option = option.with_finite_differences(FiniteDifferenceEngine::default());
    assert!((option.price(&world).unwrap().npv - 0.06325).abs() < 1e-4);

    for (speed, level, size, correlation, rate, paid, years) in [
        (1.5, 0.04, 0.3, -0.9, 0.025, 0.0, 1.0),
        (3.0, 0.12, 0.04, 0.6, 0.01, 0.04, 1.0),
        (0.6067, 0.0707, 0.2928, -0.7571, 0.03, 0.0, 3.0),
        (2.5, 0.06, 0.5, -0.1, 0.0507, 0.0469, 0.25),
    ] {
        let model = heston([0.04, speed, level, size, correlation]);
        let world = market(today, A365, (75.0, rate, paid), model);
        let expiry = today.add_days((365.0 * years) as i32).unwrap();
        let option = EuropeanOption::new("S", Call, 100.0, expiry).unwrap();
        let expected = option.price(&world).unwrap().npv;
        let found = option.with_finite_differences(grid(100, 60));
        let found = found.price(&world).unwrap().npv;
        assert!(
            (found - expected).abs() < 2e-3,
            "{speed}: {found} {expected}"
        );
    }
}

/// `testSpuriousOscillations`: gamma near the strike changes smoothly with the price, where
/// schemes that do not damp the first steps give waves.
#[test]
fn gamma_does_not_oscillate() {
    let option = EuropeanOption::new("S", Call, 100.0, day(2019, 6, 7)).unwrap();
    let option = option.with_finite_differences(grid(200, 50));
    let gammas: Vec<f64> = (0..=10)
        .map(|i| {
            let model = heston([0.005, 1.0, 0.005, 0.4, -0.75]);
            let spot = 99.0 + 0.2 * f64::from(i);
            let world = market(day(2018, 6, 7), A365, (spot, 0.0, 0.1), model);
            option.price(&world).unwrap().gamma
        })
        .collect();
    for pair in gammas.windows(2) {
        // QuantLib allows 0.01 for each 0.1 of the price.
        assert!((pair[1] - pair[0]).abs() < 0.02, "{gammas:?}");
    }
}

/// `testAmericanCallPutParity`, after A. Battauz, M. De Donno and A. Sbuelz, "The put-call
/// symmetry for American options in the Heston stochastic volatility model".
#[test]
fn american_calls_are_worth_mirrored_puts() {
    let today = day(2022, 4, 15);
    let expiry = today.add_days(365).unwrap();
    for (rate, paid, [v0, speed, level, size, correlation]) in [
        (0.02, 0.15, [0.25, 1.0, 0.09, 0.5, -0.75]),
        (0.05, 0.2, [0.5, 1.0, 0.05, 0.75, -0.9]),
    ] {
        let price = |kind: OptionKind, spot: f64, strike: f64, rate, paid, model| {
            let world = market(today, A365, (spot, rate, paid), heston(model));
            let option = AmericanOption::new("S", kind, strike, expiry).unwrap();
            option.price(&world).unwrap().npv
        };
        let model = [v0, speed, level, size, correlation];
        let call = price(Call, 100.0, 90.0, rate, paid, model);
        let other = speed - size * correlation;
        let mirrored = [v0, other, speed * level / other, size, -correlation];
        let put = price(Put, 90.0, 100.0, paid, rate, mirrored);
        assert!((call - put).abs() < 0.025, "{call} {put}");
    }
}

/// `testMcVsCached` and the simulations of `testKahlJaeckelCase`.
#[test]
fn simulated_values_match_published_ones() {
    let count = DayCount::ActualActualIsda;
    let model = heston([0.3, 1.16, 0.2, 0.8, 0.8]);
    let world = market(day(2004, 12, 27), count, (1.05, 0.7, 0.4), model);
    let option = EuropeanOption::new("S", Put, 1.05, day(2005, 3, 28)).unwrap();
    let found = MonteCarloEngine::default().price(&option, &world).unwrap();
    let error = found.standard_error;
    assert!(
        (found.npv - 0.063_285_130_897_715_1).abs() < 2.34 * error + 7.5e-5,
        "{found:?}"
    );
    assert!(error < 7.5e-4);

    let model = heston([0.16, 1.0, 0.16, 2.0, -0.8]);
    let world = market(day(2007, 3, 30), count, (100.0, 0.0, 0.0), model);
    let option = EuropeanOption::new("S", Call, 200.0, day(2017, 3, 30)).unwrap();
    let engine = MonteCarloEngine::default().with_steps_per_year(10).unwrap();
    let found = engine.price(&option, &world).unwrap();
    let error = found.standard_error;
    assert!((found.npv - 4.95212).abs() < 2.34 * error, "{found:?}");
    assert!(error < 0.2);
}

fn num(value: &Value) -> f64 {
    value.as_f64().unwrap()
}

fn date(value: &Value) -> Date {
    value.as_str().unwrap().parse().unwrap()
}

/// Values of QuantLib 1.44.1 on its own grids, and of its formula for geometric averages.
#[test]
fn values_match_quantlib() {
    let text = include_str!("../../../fixtures/heston_paths.json");
    let data = &serde_json::from_str::<Value>(text).unwrap()["data"];
    let (today, expiry) = (date(&data["as_of"]), date(&data["expiry"]));
    let terms = (
        num(&data["spot"]),
        num(&data["rate"]),
        num(&data["dividend_yield"]),
    );
    let dates: Vec<Date> = data["averaged"]
        .as_array()
        .unwrap()
        .iter()
        .map(date)
        .collect();
    for case in data["cases"].as_array().unwrap() {
        let model = std::array::from_fn(|i| num(&case["model"][i]));
        let world = market(today, A365, terms, heston(model));
        let name = &case["name"];
        for own in case["american"].as_array().unwrap() {
            let kind = if own["kind"] == "put" { Put } else { Call };
            let option = AmericanOption::new("S", kind, num(&own["strike"]), expiry).unwrap();
            let found = option.price(&world).unwrap();
            assert!(
                (found.npv - num(&own["npv"])).abs() < 0.01,
                "{name} {own} {found:?}"
            );
            assert!(
                (found.delta - num(&own["delta"])).abs() < 2e-3,
                "{name} {own} {found:?}"
            );
            assert!(
                (found.gamma - num(&own["gamma"])).abs() < 1e-3,
                "{name} {own} {found:?}"
            );
        }
        for own in case["barriers"].as_array().unwrap() {
            let level = num(&own["level"]);
            let level = if own["side"] == "up" {
                Barrier::above(level)
            } else {
                Barrier::below(level)
            };
            let strike = num(&own["strike"]);
            let option =
                BarrierOption::new("S", Call, strike, expiry, Knock::Out, level.unwrap()).unwrap();
            let option = option.with_rebate(num(&own["rebate"])).unwrap();
            let found = option.price(&world).unwrap();
            assert!(
                (found.npv - num(&own["npv"])).abs() < 0.01,
                "{name} {own} {found:?}"
            );
            assert!(
                (found.delta - num(&own["delta"])).abs() < 5e-3,
                "{name} {own} {found:?}"
            );
        }
        for own in case["geometric"].as_array().unwrap() {
            let strike = num(&own["strike"]);
            let option = AsianOption::new("S", Call, strike, expiry, &dates).unwrap();
            let option = option.with_geometric_average();
            let found = MonteCarloEngine::default().price(&option, &world).unwrap();
            let gap = (found.npv - num(&own["npv"])).abs();
            assert!(
                gap < 4.0 * found.standard_error + 1e-3,
                "{name} {own} {found:?}"
            );
        }
    }
}
