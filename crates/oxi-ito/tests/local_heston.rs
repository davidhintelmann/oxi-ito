// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. Compares a random variance scaled to a surface with the surface itself, with
// local volatility, with the Heston model alone, and finite differences with simulation.

//! Heston models with local volatility.

#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    AmericanOption, AsianOption, Barrier, BarrierOption, BermudanOption, Date, DayCount,
    DeltaConvention, DeltaSmile, DiscountCurve, EuropeanOption, FiniteDifferenceEngine, FxPair,
    Heston, Instrument, Jumps, Knock, LookbackOption, Market, MonteCarloEngine, Payout,
    PricingEngine, TouchOption, Underlying, Volatility,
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

/// The model from which the volatilities come.
fn source() -> Heston {
    model(0.05, 1.7, 0.07, 0.6, -0.65)
}

/// Another one, whose variance is often close to zero.
fn other() -> Heston {
    model(0.04, 0.8, 0.05, 0.8, -0.4)
}

fn bare(cash: &[(Date, f64)]) -> Market {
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
}

fn heston() -> Market {
    let volatility = Volatility::heston(source()).unwrap();
    bare(&[]).with_volatility("A", volatility).unwrap()
}

/// Volatilities of the source on a fine table.
fn surface(half: i32) -> Volatility {
    let market = heston();
    let row = |days: i32| {
        let expiry = after(days);
        let width = 0.75 * (f64::from(days) / 365.0).sqrt() / f64::from(half);
        let point = |i: i32| {
            let strike = 100.0 * (width * f64::from(i)).exp();
            let volatility = market.volatility("A", expiry, Some(strike)).unwrap();
            (strike, volatility)
        };
        (expiry, (-half..=half).map(point).collect())
    };
    let rows: Vec<_> = [30, 60, 91, 136, 182, 273, 365, 547, 730].map(row).into();
    Volatility::by_strike(&rows)
        .unwrap()
        .with_cubic_strikes()
        .unwrap()
}

fn blended(model: Heston, mixing: f64, cash: &[(Date, f64)]) -> Market {
    let volatility = surface(12).with_random_variance(model, mixing).unwrap();
    bare(cash).with_volatility("A", volatility).unwrap()
}

fn grid() -> FiniteDifferenceEngine {
    FiniteDifferenceEngine::default()
}

#[test]
fn european_options_keep_the_value_of_the_surface() {
    for (model, mixing) in [(source(), 1.0), (other(), 0.6), (other(), 1.0)] {
        let market = blended(model, mixing, &[]);
        for days in [45, 182, 730] {
            for (kind, strike) in [(Put, 80.0), (Put, 95.0), (Call, 100.0), (Call, 120.0)] {
                let option = EuropeanOption::new("A", kind, strike, after(days)).unwrap();
                let exact = option.npv(&market).unwrap();
                let plain = bare(&[]).with_volatility("A", surface(12)).unwrap();
                assert_eq!(exact, option.npv(&plain).unwrap());
                let found = option.with_finite_differences(grid()).npv(&market).unwrap();
                assert!(
                    (found - exact).abs() < 2e-3,
                    "{mixing} {days} {strike}: {found} {exact}"
                );
            }
        }
    }
}

/// With all of the source's own randomness, the leverage is close to one.
#[test]
fn a_fitting_model_alone_gives_the_same_values() {
    let (both, alone) = (blended(source(), 1.0, &[]), heston());
    for days in [182, 365] {
        let american = AmericanOption::new("A", Put, 105.0, after(days)).unwrap();
        let (a, b) = (american.npv(&both).unwrap(), american.npv(&alone).unwrap());
        assert!((a - b).abs() < 0.01, "american {days}: {a} {b}");
        let up = Barrier::above(125.0).unwrap();
        let option = BarrierOption::new("A", Call, 100.0, after(days), Knock::Out, up).unwrap();
        let (a, b) = (option.npv(&both).unwrap(), option.npv(&alone).unwrap());
        assert!((a - b).abs() < 0.015, "barrier {days}: {a} {b}");
    }
}

/// Without randomness of its own, volatility only depends on the price and the date.
#[test]
fn no_mixing_is_local_volatility() {
    let local = bare(&[]).with_volatility("A", surface(12)).unwrap();
    let up = Barrier::above(125.0).unwrap();
    let option = BarrierOption::new("A", Call, 100.0, after(365), Knock::Out, up).unwrap();
    let engine = grid().with_local_volatility();
    let expected = option.clone().with_finite_differences(engine);
    let expected = expected.npv(&local).unwrap();
    let none = option.npv(&blended(source(), 0.0, &[])).unwrap();
    assert_eq!(none, expected);
    let little = option.npv(&blended(source(), 0.01, &[])).unwrap();
    assert!((little - expected).abs() < 5e-3, "{little} {expected}");
    // More randomness of its own makes this option worth more.
    let some = option.npv(&blended(source(), 0.5, &[])).unwrap();
    let all = option.npv(&blended(source(), 1.0, &[])).unwrap();
    assert!(none + 0.05 < some && some + 0.05 < all);
}

#[test]
fn finite_differences_match_simulation() {
    let cash = [(after(100), 2.0), (after(280), 2.0)];
    let engine = MonteCarloEngine::default().with_paths(1 << 17).unwrap();
    for cash in [&[][..], &cash] {
        let market = blended(other(), 0.6, cash);
        let level = |up| {
            if up {
                Barrier::above(125.0).unwrap().watched_daily()
            } else {
                Barrier::below(80.0).unwrap().watched_daily()
            }
        };
        for (kind, strike, up) in [(Call, 100.0, true), (Put, 105.0, false)] {
            let option =
                BarrierOption::new("A", kind, strike, after(365), Knock::Out, level(up)).unwrap();
            let a = option.npv(&market).unwrap();
            let b = engine.price(&option, &market).unwrap();
            let most = 4.0 * b.standard_error + 0.02;
            assert!((a - b.npv).abs() < most, "{strike}: {a} {b:?}");
        }
        let option = EuropeanOption::new("A", Call, 100.0, after(365)).unwrap();
        let a = option
            .clone()
            .with_finite_differences(grid())
            .npv(&market)
            .unwrap();
        let b = engine.price(&option, &market).unwrap();
        assert!(
            (a - b.npv).abs() < 4.0 * b.standard_error + 0.02,
            "{a} {b:?}"
        );
        let dates: Vec<Date> = (1..=6).map(|i| after(60 * i)).collect();
        let option = BermudanOption::new("A", Put, 105.0, &dates).unwrap();
        let a = option.npv(&market).unwrap();
        let b = engine.price(&option, &market).unwrap();
        let most = 4.0 * b.standard_error + 0.03;
        assert!((a - b.npv).abs() < most, "bermudan: {a} {b:?}");
    }
}

#[test]
fn touches_are_paid() {
    let market = blended(source(), 0.7, &[]);
    let level = Barrier::above(115.0).unwrap();
    let option = |level| TouchOption::one_touch("A", level, after(182), Payout::Cash(100.0));
    let touch = option(level).unwrap();
    let daily = option(level.watched_daily()).unwrap();
    let (a, b) = (touch.npv(&market).unwrap(), daily.npv(&market).unwrap());
    let engine = MonteCarloEngine::default().with_paths(1 << 17).unwrap();
    let found = engine.price(&daily, &market).unwrap();
    assert!(a > b, "{a} {b}");
    assert!(
        (b - found.npv).abs() < 4.0 * found.standard_error + 0.2,
        "{b} {found:?}"
    );
}

/// Greeks are those of moved markets.
#[test]
fn greeks_match_differences() {
    let smile = |k: f64| (k, 0.24 - 0.001 * (k - 100.0));
    let smile = [80.0, 100.0, 120.0].map(smile).to_vec();
    let volatility = Volatility::by_strike(&[(after(91), smile.clone()), (after(365), smile)])
        .unwrap()
        .with_random_variance(other(), 0.6)
        .unwrap();
    let market = bare(&[(after(100), 2.0)])
        .with_volatility("A", volatility)
        .unwrap();
    let american = AmericanOption::new("A", Put, 105.0, after(182)).unwrap();
    let found = american.price(&market).unwrap();
    let value = |market: Market| american.npv(&market).unwrap();
    let slope = |up: Market, down: Market, size: f64| (value(up) - value(down)) / (2.0 * size);
    let vega = slope(
        market.with_volatility_shift("A", 1e-3).unwrap(),
        market.with_volatility_shift("A", -1e-3).unwrap(),
        1e-3,
    );
    assert!(
        (found.vega - vega).abs() < 2e-3 * vega,
        "{} {vega}",
        found.vega
    );
    let rates = |rate| {
        let curve = DiscountCurve::flat(today(), rate, DayCount::Actual365Fixed).unwrap();
        market.with_curve("USD", curve)
    };
    let rho = slope(rates(0.0401), rates(0.0399), 1e-4);
    assert!((found.rho - rho).abs() < 0.05, "{} {rho}", found.rho);
    let quotes = american.volatility_sensitivities(&market).unwrap();
    let total: f64 = quotes.iter().sum();
    assert!((total - found.vega).abs() < 0.02 * vega, "{total} {vega}");
}

#[test]
fn fx_smiles_can_move_too() {
    let pair: FxPair = "EURUSD".parse().unwrap();
    let curve = |rate| DiscountCurve::flat(today(), rate, DayCount::Actual365Fixed).unwrap();
    let smile = |days, middle| {
        let wings = [(0.25, -0.006, 0.002), (0.10, -0.011, 0.007)];
        DeltaSmile::new(after(days), DeltaConvention::Spot, middle, &wings)
    };
    let market = Market::new(today())
        .with_curve("USD", curve(0.04))
        .with_curve("EUR", curve(0.02))
        .with_underlying("EURUSD", Underlying::fx(pair, 1.1, "EUR", "USD").unwrap())
        .with_volatility(
            "EURUSD",
            Volatility::by_delta(&[smile(91, 0.075), smile(365, 0.08)]).unwrap(),
        )
        .unwrap()
        .with_random_variance("EURUSD", model(0.0056, 2.0, 0.0065, 0.18, -0.3), 0.6)
        .unwrap();
    let option = EuropeanOption::new("EURUSD", Call, 1.13, after(182)).unwrap();
    let exact = option.npv(&market).unwrap();
    let found = option.with_finite_differences(grid()).npv(&market).unwrap();
    assert!((found - exact).abs() < 3e-5, "{found} {exact}");
}

#[test]
fn what_has_no_value_says_why() {
    let jumps = Heston {
        jumps: Some(Jumps {
            per_year: 0.3,
            mean: -0.1,
            deviation: 0.15,
        }),
        ..source()
    };
    let text = |model, mixing| {
        let found = surface(4).with_random_variance(model, mixing);
        found.unwrap_err().to_string()
    };
    assert!(text(jumps, 0.5).contains("jumps"));
    assert!(text(source(), 1.5).contains("mixing"));
    assert!(text(model(0.0, 1.0, 0.04, 0.5, 0.0), 0.5).contains("above zero"));
    let twice = Volatility::heston(source()).unwrap();
    let twice = twice.with_random_variance(source(), 0.5).unwrap_err();
    assert!(twice.to_string().contains("already"));

    let market = blended(source(), 0.5, &[]);
    let asian = AsianOption::new("A", Call, 100.0, after(200), &[after(100), after(200)]).unwrap();
    let error = asian.npv(&market).unwrap_err().to_string();
    assert!(error.contains("MonteCarloEngine"), "{error}");
    let lookback = LookbackOption::floating("A", Call, after(200));
    let error = lookback.npv(&market).unwrap_err().to_string();
    assert!(error.contains("MonteCarloEngine"), "{error}");
    let engine = MonteCarloEngine::default().with_paths(1024).unwrap();
    assert!(engine.price(&asian, &market).unwrap().npv > 0.0);
}

/// The same bits on every machine and with any number of threads.
#[test]
fn values_never_change() {
    let smile = |k: f64| (k, 0.22 - 0.001 * (k - 100.0));
    let rows = [(after(400), [80.0, 100.0, 120.0].map(smile).to_vec())];
    let volatility = Volatility::by_strike(&rows).unwrap();
    let volatility = volatility.with_random_variance(source(), 0.6).unwrap();
    let market = bare(&[]).with_volatility("A", volatility).unwrap();
    let american = AmericanOption::new("A", Put, 100.0, after(200)).unwrap();
    let grid = grid().with_size(60, 40).unwrap();
    let engine = MonteCarloEngine::default().with_paths(4096).unwrap();
    let found = [
        grid.price(&american, &market).unwrap().npv.to_bits(),
        engine.price(&american, &market).unwrap().npv.to_bits(),
    ];
    let expected = [0x4017_1f20_2145_abe6, 0x4016_fd30_be8b_fd36];
    assert_eq!(found, expected, "{found:#x?}");
}

/// Straight lines between quoted strikes bend, which puts part of the chances on one price.
#[test]
fn bends_at_quotes_are_simulated() {
    let today = Date::new(2026, 3, 16).unwrap();
    let smile = vec![(80.0, 0.27), (100.0, 0.23), (120.0, 0.20)];
    let dates = [186, 368].map(|days| today.add_days(days).unwrap());
    let surface = Volatility::by_strike(&dates.map(|date| (date, smile.clone()))).unwrap();
    let curve = DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed).unwrap();
    let model = Heston {
        initial_variance: 0.05,
        mean_reversion: 1.5,
        long_term_variance: 0.06,
        volatility_of_variance: 0.6,
        correlation: -0.6,
        jumps: None,
    };
    let plain = Market::new(today)
        .with_curve("USD", curve)
        .with_underlying("A", Underlying::new(100.0, "USD").unwrap())
        .with_volatility("A", surface)
        .unwrap();
    let mixed = plain.with_random_variance("A", model, 0.6).unwrap();
    let engine = MonteCarloEngine::default();
    let local = engine.with_local_volatility();
    for (strike, most) in [(85.0, 0.02), (95.0, 0.03), (100.0, 0.06), (110.0, 0.02)] {
        let call = EuropeanOption::new("A", Call, strike, dates[1]).unwrap();
        let exact = call.npv(&plain).unwrap();
        for (engine, market) in [(&local, &plain), (&engine, &mixed)] {
            let found = engine.price(&call, market).unwrap().npv;
            assert!((found - exact).abs() < most, "{strike}: {found} {exact}");
        }
    }
}
