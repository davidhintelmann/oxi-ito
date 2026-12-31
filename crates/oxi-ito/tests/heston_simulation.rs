// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Simulation under the Heston model, against exact values and finite differences.

#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    AmericanOption, AsianOption, Barrier, BarrierOption, BasketOption, Date, DayCount,
    DiscountCurve, EuropeanOption, FiniteDifferenceEngine, Heston, Jumps, Knock, LookbackOption,
    Market, MonteCarloEngine, PricingEngine, SpreadOption, Underlying, Volatility,
};

fn today() -> Date {
    Date::new(2026, 3, 16).unwrap()
}

fn after(days: i32) -> Date {
    today().add_days(days).unwrap()
}

fn model(v0: f64, speed: f64, level: f64, size: f64, correlation: f64) -> Heston {
    Heston {
        initial_variance: v0,
        mean_reversion: speed,
        long_term_variance: level,
        volatility_of_variance: size,
        correlation,
        jumps: None,
    }
}

/// Shares "A" and "B", of which the first can pay cash dividends.
fn market(first: Volatility, second: Volatility, cash: &[(Date, f64)]) -> Market {
    let curve = DiscountCurve::flat(today(), 0.04, DayCount::Actual365Fixed).unwrap();
    let share = |spot| {
        let share = Underlying::new(spot, "USD").unwrap();
        share.with_dividend_yield(0.01).unwrap()
    };
    Market::new(today())
        .with_curve("USD", curve)
        .with_underlying("A", share(100.0).with_cash_dividends(cash).unwrap())
        .with_underlying("B", share(90.0))
        .with_volatility("A", first)
        .unwrap()
        .with_volatility("B", second)
        .unwrap()
        .with_correlation("A", "B", 0.6)
        .unwrap()
}

fn heston(first: Heston) -> Market {
    let second = model(0.03, 2.0, 0.05, 0.5, -0.5);
    let own = |model| Volatility::heston(model).unwrap();
    market(own(first), own(second), &[(after(100), 1.5)])
}

fn models() -> [Heston; 4] {
    [
        model(0.05, 1.7, 0.07, 0.6, -0.65),
        model(0.04, 1.5, 0.04, 0.3, -0.9),
        model(0.04, 0.5, 0.04, 1.0, -0.9),
        model(0.02, 1.5, 0.02, 0.4, 0.5),
    ]
}

#[test]
fn european_options_and_greeks_match_exact_values() {
    let engine = MonteCarloEngine::default().with_greeks();
    for model in models() {
        let market = heston(model);
        for (kind, strike) in [(Call, 105.0), (Put, 90.0)] {
            let option = EuropeanOption::new("A", kind, strike, after(365)).unwrap();
            let exact = option.price(&market).unwrap();
            let found = engine.price(&option, &market).unwrap();
            let near = |name: &str, a: f64, b: f64, error: f64| {
                let most = 4.5 * error + 1e-9;
                assert!(
                    (a - b).abs() < most,
                    "{model:?} {strike} {name}: {a} {b} {error}"
                );
            };
            near("npv", found.npv, exact.npv, found.standard_error);
            let (greeks, errors) = (found.greeks.unwrap(), found.greek_errors.unwrap());
            let (own, error) = (&greeks.underlyings[0], &errors.underlyings[0]);
            near("delta", own.delta, exact.delta, error.delta);
            near("gamma", own.gamma, exact.gamma, error.gamma);
            near("vega", own.vega, exact.vega, error.vega);
            near("rho", greeks.rho, exact.rho, errors.rho);
            near(
                "dividends",
                own.dividend_rho,
                exact.dividend_rho,
                error.dividend_rho,
            );
        }
    }
}

/// Standard errors say how much values differ from one seed to the next.
#[test]
fn standard_errors_are_right() {
    let market = heston(models()[0]);
    let option = EuropeanOption::new("A", Call, 100.0, after(365)).unwrap();
    let exact = option.price(&market).unwrap().npv;
    let mut squares = 0.0;
    for seed in 0..60 {
        let engine = MonteCarloEngine::default()
            .with_random_numbers()
            .with_paths(4096)
            .unwrap()
            .with_seed(seed);
        let found = engine.price(&option, &market).unwrap();
        squares += ((found.npv - exact) / found.standard_error).powi(2) / 60.0;
    }
    assert!((0.55..1.6).contains(&squares), "{squares}");
}

/// The value by the rule found is below that of finite differences, and the bound above.
#[test]
fn early_exercise_encloses_finite_differences() {
    let grid = FiniteDifferenceEngine::default()
        .with_size(300, 200)
        .unwrap();
    for (i, model) in models().into_iter().enumerate() {
        let market = heston(model);
        let option = AmericanOption::new("A", Put, 105.0, after(365)).unwrap();
        let exact = option.clone().with_finite_differences(grid);
        let exact = exact.price(&market).unwrap();
        let engine = MonteCarloEngine::default()
            .with_paths(1 << 14)
            .unwrap()
            .with_greeks();
        // The bound takes most of the time, so only two very different models have one.
        let is_bounded = i == 0 || i == 2;
        let engine = if is_bounded {
            engine.with_upper_bound()
        } else {
            engine
        };
        let found = engine.price(&option, &market).unwrap();
        let error = found.standard_error;
        assert!(found.npv < exact.npv + 3.0 * error, "{model:?} {found:?}");
        // Fewer days to exercise, and a rule that is not the best one.
        assert!(
            found.npv > exact.npv * 0.99,
            "{model:?} {found:?} {exact:?}"
        );
        assert_eq!(found.upper_bound.is_some(), is_bounded);
        if let Some(upper) = found.upper_bound {
            assert!(upper > exact.npv - 0.02, "{model:?} {upper} {exact:?}");
            assert!(upper < exact.npv * 1.02, "{model:?} {upper} {exact:?}");
        }
        let greeks = found.greeks.unwrap();
        // The rule is furthest from the best one where the variance is often close to zero.
        let most = if model.volatility_of_variance < 1.0 {
            0.015
        } else {
            0.05
        };
        let delta = greeks.underlyings[0].delta;
        assert!(
            (delta - exact.delta).abs() < most,
            "{model:?} {delta} {exact:?}"
        );
    }
}

#[test]
fn barriers_watched_daily_match_finite_differences() {
    for model in models() {
        let market = heston(model);
        let level = Barrier::below(88.0).unwrap().watched_daily();
        let option = BarrierOption::new("A", Call, 100.0, after(182), Knock::Out, level).unwrap();
        let grid = option.price(&market).unwrap().npv;
        let found = MonteCarloEngine::default().price(&option, &market).unwrap();
        let most = 4.0 * found.standard_error + 0.01;
        assert!(
            (found.npv - grid).abs() < most,
            "{model:?} {found:?} {grid}"
        );
    }
}

/// Parity holds for averages, baskets and spreads, whatever the variances do.
#[test]
fn calls_less_puts_are_forwards() {
    let market = heston(models()[0]);
    let expiry = after(365);
    let engine = MonteCarloEngine::default();
    let discount = (-0.04_f64).exp();
    let forward = |name| market.forward(name, expiry).unwrap();
    let basket = |kind| {
        let option = BasketOption::new(&[("A", 0.5), ("B", 0.5)], kind, 95.0, expiry).unwrap();
        engine.price(&option, &market).unwrap()
    };
    let spread = |kind| {
        let option = SpreadOption::new("A", "B", kind, 8.0, expiry).unwrap();
        engine.price(&option, &market).unwrap()
    };
    let (a, b) = (forward("A"), forward("B"));
    for (call, put, parity) in [
        (basket(Call), basket(Put), 0.5 * (a + b) - 95.0),
        (spread(Call), spread(Put), a - b - 8.0),
    ] {
        let most = 4.0 * (call.standard_error + put.standard_error);
        assert!((call.npv - put.npv - parity * discount).abs() < most);
    }
}

/// Variances that hardly move give the values of constant volatilities, also next to an
/// underlying without a model. Cash dividends would differ, because a volatility without a
/// smile is that of the price between them.
#[test]
fn calm_variances_are_constant_volatilities() {
    let flat = |x| Volatility::flat(x).unwrap();
    let calm = |x: f64| Volatility::heston(model(x * x, 1.0, x * x, 1e-7, -0.5)).unwrap();
    let plain = market(flat(0.2), flat(0.3), &[]);
    let expiry = after(365);
    let engine = MonteCarloEngine::default();
    let basket = BasketOption::new(&[("A", 0.5), ("B", 0.5)], Call, 95.0, expiry).unwrap();
    let dates = [after(90), after(180), after(270), expiry];
    let asian = AsianOption::new("A", Call, 100.0, expiry, &dates).unwrap();
    let lookback = LookbackOption::floating("A", Call, expiry);
    let lookback = lookback.watched_daily();
    for other in [
        market(calm(0.2), calm(0.3), &[]),
        market(calm(0.2), flat(0.3), &[]),
        market(flat(0.2), calm(0.3), &[]),
    ] {
        for (a, b) in [
            (engine.price(&basket, &plain), engine.price(&basket, &other)),
            (engine.price(&asian, &plain), engine.price(&asian, &other)),
            (
                engine.price(&lookback, &plain),
                engine.price(&lookback, &other),
            ),
        ] {
            let (a, b) = (a.unwrap(), b.unwrap());
            let most = 4.0 * (a.standard_error + b.standard_error) + 1e-3;
            assert!((a.npv - b.npv).abs() < most, "{a:?} {b:?}");
        }
    }
}

#[test]
fn jumps_are_refused() {
    let jumps = Heston {
        jumps: Some(Jumps {
            per_year: 0.3,
            mean: -0.1,
            deviation: 0.15,
        }),
        ..models()[0]
    };
    let option = EuropeanOption::new("A", Call, 100.0, after(365)).unwrap();
    let found = MonteCarloEngine::default().price(&option, &heston(jumps));
    assert!(found.unwrap_err().to_string().contains("jumps"));
}

/// The same bits on every machine and with any number of threads.
#[test]
fn values_never_change() {
    let market = heston(models()[0]);
    let engine = MonteCarloEngine::default().with_paths(4096).unwrap();
    let european = EuropeanOption::new("A", Call, 100.0, after(200)).unwrap();
    let american = AmericanOption::new("A", Put, 100.0, after(200)).unwrap();
    let basket = BasketOption::new(&[("A", 0.5), ("B", 0.5)], Call, 95.0, after(200)).unwrap();
    let grid = FiniteDifferenceEngine::default().with_size(60, 40).unwrap();
    let found = [
        engine.price(&european, &market).unwrap().npv.to_bits(),
        engine.price(&american, &market).unwrap().npv.to_bits(),
        engine.price(&basket, &market).unwrap().npv.to_bits(),
        grid.price(&american, &market).unwrap().npv.to_bits(),
    ];
    let expected = [
        0x4019_9cc2_0b39_5ab7,
        0x4019_8843_46a7_68aa,
        0x4015_7572_0a79_7268,
        0x4019_861a_db4f_81c4,
    ];
    assert_eq!(found, expected, "{found:#x?}");
}
