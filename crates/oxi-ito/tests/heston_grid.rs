// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. Compares finite differences for a price and its variance with exact
// values, and with limits that need no model.

//! Finite differences under the Heston model.

#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::{
    AmericanOption, Barrier, BarrierOption, Date, DayCount, DiscountCurve, EuropeanOption,
    FiniteDifferenceEngine, Heston, Jumps, Knock, LookbackOption, Market, OptionKind, Underlying,
    Volatility,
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

fn market(volatility: Volatility, cash: &[(Date, f64)]) -> Market {
    let mut stock = Underlying::new(100.0, "USD")
        .unwrap()
        .with_dividend_yield(0.01)
        .unwrap();
    if !cash.is_empty() {
        stock = stock.with_cash_dividends(cash).unwrap();
    }
    let curve = DiscountCurve::flat(today(), 0.04, DayCount::Actual365Fixed).unwrap();
    Market::new(today())
        .with_curve("USD", curve)
        .with_underlying("A", stock)
        .with_volatility("A", volatility)
        .unwrap()
}

fn heston(model: Heston) -> Market {
    market(Volatility::heston(model).unwrap(), &[])
}

/// From calm models to one whose variance is close to zero most of the time.
fn models() -> [Heston; 6] {
    [
        model(0.04, 1.5, 0.04, 0.3, -0.9),
        model(0.05, 1.7, 0.07, 0.6, -0.65),
        model(0.09, 8.0, 0.04, 1.2, -0.3),
        model(0.01, 1.5, 0.012, 0.25, 0.1),
        model(0.0, 2.0, 0.05, 0.5, 0.5),
        model(0.04, 0.5, 0.04, 1.0, -0.9),
    ]
}

fn put(strike: f64, days: i32) -> EuropeanOption {
    EuropeanOption::new("A", OptionKind::Put, strike, after(days)).unwrap()
}

#[test]
fn european_options_match_exact_values() {
    let engine = FiniteDifferenceEngine::default();
    for model in models() {
        let market = heston(model);
        for days in [30, 365, 1460] {
            let option = put(90.0, days);
            let exact = option.price(&market).unwrap();
            let grid = option
                .with_finite_differences(engine)
                .price(&market)
                .unwrap();
            let near = |name: &str, a: f64, b: f64, most: f64| {
                assert!((a - b).abs() < most, "{model:?} {days} {name}: {a} and {b}");
            };
            near("npv", grid.npv, exact.npv, 6e-3);
            near("delta", grid.delta, exact.delta, 1e-3);
            near("gamma", grid.gamma, exact.gamma, 1e-3);
            near("vega", grid.vega, exact.vega, 0.15);
            near("theta", grid.theta, exact.theta, 0.06);
            near("rho", grid.rho, exact.rho, 0.5);
        }
    }
}

/// Solving for the variance before the price made errors grow a billionfold here.
#[test]
fn few_long_steps_on_many_prices_are_stable() {
    let engine = FiniteDifferenceEngine::default()
        .with_size(800, 25)
        .unwrap();
    for model in models() {
        let market = heston(model);
        let option = put(100.0, 1460);
        let exact = option.price(&market).unwrap().npv;
        let grid = option
            .with_finite_differences(engine)
            .price(&market)
            .unwrap()
            .npv;
        assert!((grid - exact).abs() < 0.02, "{model:?}: {grid} and {exact}");
    }
}

#[test]
fn cash_dividends_match_exact_values() {
    let cash = [(after(60), 2.0), (after(240), 2.5)];
    for model in &models()[..4] {
        let market = market(Volatility::heston(*model).unwrap(), &cash);
        let option = EuropeanOption::new("A", OptionKind::Call, 100.0, after(365)).unwrap();
        let exact = option.price(&market).unwrap();
        let grid = option
            .with_finite_differences(FiniteDifferenceEngine::default())
            .price(&market)
            .unwrap();
        assert!(
            (grid.npv - exact.npv).abs() < 6e-3,
            "{model:?}: {} and {}",
            grid.npv,
            exact.npv
        );
        assert!((grid.delta - exact.delta).abs() < 1e-3);
    }
}

/// The variance stays close to zero for years here, so values bend sharply. Expected values are
/// limits of finer grids, which those of QuantLib 1.44.1 approach too: 4.88 and 4.80 for the first
/// barrier and 11.31 and 11.45 for the second with 400 and 800 prices and steps.
#[test]
fn years_close_to_zero_variance() {
    let market = heston(models()[5]);
    let expiry = after(1460);
    for (strike, level, expected) in [(90.0, 120.0, 4.74), (100.0, 130.0, 11.53)] {
        let barrier = Barrier::above(level).unwrap();
        let option =
            BarrierOption::new("A", OptionKind::Call, strike, expiry, Knock::Out, barrier).unwrap();
        let found = option.price(&market).unwrap().npv;
        assert!((found - expected).abs() < 0.05, "{level}: {found}");
    }
    let american = AmericanOption::new("A", OptionKind::Put, 105.0, expiry).unwrap();
    let found = american.price(&market).unwrap().npv;
    assert!((found - 7.72).abs() < 0.02, "{found}");
}

/// A variance that hardly moves gives the values of a constant volatility.
#[test]
fn a_calm_variance_is_a_constant_volatility() {
    let calm = heston(model(0.04, 1.0, 0.04, 1e-4, 0.0));
    let flat = market(Volatility::flat(0.2).unwrap(), &[]);
    let american = AmericanOption::new("A", OptionKind::Put, 105.0, after(365)).unwrap();
    let out = |barrier| {
        BarrierOption::new(
            "A",
            OptionKind::Call,
            100.0,
            after(365),
            Knock::Out,
            barrier,
        )
        .unwrap()
    };
    let (below, above) = (
        Barrier::below(85.0).unwrap(),
        Barrier::above(130.0).unwrap(),
    );
    for (a, b) in [
        (
            american.price(&calm).unwrap().npv,
            american.price(&flat).unwrap().npv,
        ),
        (
            out(below).price(&calm).unwrap().npv,
            out(below).price(&flat).unwrap().npv,
        ),
        (
            out(above).price(&calm).unwrap().npv,
            out(above).price(&flat).unwrap().npv,
        ),
    ] {
        assert!((a - b).abs() < 4e-3, "{a} and {b}");
    }
}

#[test]
fn early_exercise_and_barriers_keep_their_order() {
    // The last model needs more prices than the default for this.
    let engine = FiniteDifferenceEngine::default()
        .with_size(300, 100)
        .unwrap();
    for model in models() {
        let market = heston(model);
        let european = put(105.0, 365).price(&market).unwrap().npv;
        let american = AmericanOption::new("A", OptionKind::Put, 105.0, after(365)).unwrap();
        let american = american.price(&market).unwrap().npv;
        assert!(american > european && american >= 5.0, "{model:?}");
        let barrier = |knock| {
            let level = Barrier::below(85.0).unwrap();
            let option =
                BarrierOption::new("A", OptionKind::Put, 105.0, after(365), knock, level).unwrap();
            let option = option.with_finite_differences(engine);
            option.price(&market).unwrap().npv
        };
        let (inside, outside) = (barrier(Knock::In), barrier(Knock::Out));
        assert!(inside > 0.0 && outside > 0.0);
        assert!((inside + outside - european).abs() < 0.02, "{model:?}");
    }
}

#[test]
fn what_has_no_value_says_why() {
    let jumps = Heston {
        jumps: Some(Jumps {
            per_year: 0.3,
            mean: -0.1,
            deviation: 0.15,
        }),
        ..models()[0]
    };
    let american = AmericanOption::new("A", OptionKind::Put, 100.0, after(365)).unwrap();
    let error = american.price(&heston(jumps)).unwrap_err().to_string();
    assert!(error.contains("jumps"), "{error}");
    let lookback = LookbackOption::floating("A", OptionKind::Call, after(365));
    let error = lookback
        .price(&heston(models()[0]))
        .unwrap_err()
        .to_string();
    assert!(error.contains("MonteCarloEngine"), "{error}");
}
