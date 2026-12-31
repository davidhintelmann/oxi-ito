// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Simulated values, against closed forms and finite differences.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use std::sync::Arc;

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    Currency, CustomPayoff, Date, DayCount, DigitalOption, DiscountCurve, Error, EuropeanOption,
    FiniteDifferenceEngine, Market, MonteCarloEngine, PayoffOption, Payout, PricingEngine, Result,
    Underlying, Volatility,
};

const MC: fn() -> MonteCarloEngine = MonteCarloEngine::default;

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

fn market_with(share: Underlying, volatility: Volatility) -> Market {
    let flat = |rate| DiscountCurve::flat(d("2026-03-16"), rate, DayCount::Actual365Fixed).unwrap();
    Market::new(d("2026-03-16"))
        .with_curve("r", flat(0.04))
        .with_curve("q", flat(0.015))
        .with_underlying("S", share)
        .with_volatility("S", volatility)
        .unwrap()
}

fn share() -> Underlying {
    Underlying::new(100.0, "r")
        .unwrap()
        .with_dividend_curve("q")
}

fn flat() -> Market {
    market_with(share(), Volatility::flat(0.25).unwrap())
}

fn paying() -> Underlying {
    share()
        .with_cash_dividends(&[(d("2026-06-15"), 3.0), (d("2026-12-15"), 3.0)])
        .unwrap()
}

/// Volatility that falls with the strike.
fn smile() -> Volatility {
    let strikes = [60.0, 80.0, 100.0, 120.0, 150.0];
    let rows = [
        (d("2026-09-18"), [0.36, 0.31, 0.27, 0.245, 0.235]),
        (d("2027-03-19"), [0.35, 0.305, 0.27, 0.25, 0.24]),
        (d("2028-03-17"), [0.34, 0.30, 0.27, 0.255, 0.245]),
    ];
    let smiles: Vec<(Date, Vec<(f64, f64)>)> = rows
        .into_iter()
        .map(|(expiry, row)| (expiry, strikes.into_iter().zip(row).collect()))
        .collect();
    Volatility::by_strike(&smiles)
        .unwrap()
        .with_cubic_strikes()
        .unwrap()
}

/// How many standard errors a simulated value is from another.
fn off(value: &oxi_ito::SimulatedValue, exact: f64) -> f64 {
    (value.npv - exact) / value.standard_error
}

#[test]
fn values_match_closed_forms() {
    let expiry = d("2027-03-19");
    for (name, market) in [
        ("flat", flat()),
        ("smile", market_with(share(), smile())),
        ("dividends", market_with(paying(), smile())),
    ] {
        for kind in [Call, Put] {
            for strike in [70.0, 100.0, 130.0] {
                let option = EuropeanOption::new("S", kind, strike, expiry).unwrap();
                let exact = option.price(&market).unwrap().npv;
                for engine in [MC(), MC().with_random_numbers()] {
                    let value = engine.price(&option, &market).unwrap();
                    assert_eq!(value.paths, 65_536);
                    assert!(value.standard_error > 0.0);
                    let off = off(&value, exact);
                    assert!(
                        off.abs() < 4.0,
                        "{name} {kind:?} {strike}: {value:?} {exact} {off}"
                    );
                }
            }
        }
    }
}

#[test]
fn dividends_without_a_smile_match_finite_differences() {
    let market = market_with(paying(), Volatility::flat(0.25).unwrap());
    let grid = FiniteDifferenceEngine::default()
        .with_size(1600, 400)
        .unwrap();
    for strike in [80.0, 100.0, 120.0] {
        let option = EuropeanOption::new("S", Call, strike, d("2027-03-19")).unwrap();
        let exact = grid.price(&option, &market).unwrap().npv;
        let value = MC().price(&option, &market).unwrap();
        assert!(
            (value.npv - exact).abs() < 3.0 * value.standard_error + 1e-3,
            "{value:?} {exact}"
        );
    }
}

/// Pays the price above 100 as far as 20.
#[derive(Debug)]
struct Capped;

impl CustomPayoff for Capped {
    fn values(&self, prices: &[f64]) -> Result<Vec<f64>> {
        assert!(prices.is_sorted());
        Ok(prices
            .iter()
            .map(|s| (s - 100.0).clamp(0.0, 20.0))
            .collect())
    }
}

#[test]
fn digital_and_own_payoffs() {
    let (market, expiry) = (flat(), d("2027-03-19"));
    for payout in [Payout::Cash(100.0), Payout::Asset] {
        let option = DigitalOption::new("S", Call, 105.0, expiry, payout).unwrap();
        let exact = option.price(&market).unwrap().npv;
        let value = MC().price(&option, &market).unwrap();
        assert!(off(&value, exact).abs() < 4.0, "{value:?} {exact}");
    }
    let call = |strike| {
        let option = EuropeanOption::new("S", Call, strike, expiry).unwrap();
        option.price(&market).unwrap().npv
    };
    let option = PayoffOption::new("S", Arc::new(Capped), expiry);
    let value = MC().price(&option, &market).unwrap();
    assert!(off(&value, call(100.0) - call(120.0)).abs() < 4.0);
}

#[test]
fn local_volatility_returns_the_quotes() {
    for (name, share) in [("yield", share()), ("cash", paying())] {
        let market = market_with(share, smile());
        for expiry in ["2026-09-18", "2028-03-17"] {
            for strike in [75.0, 100.0, 130.0] {
                let option = EuropeanOption::new("S", Call, strike, d(expiry)).unwrap();
                let exact = option.price(&market).unwrap().npv;
                let value = MC()
                    .with_local_volatility()
                    .price(&option, &market)
                    .unwrap();
                let error = value.npv - exact;
                // The second part is for the length of the steps.
                let limit = 3.0 * value.standard_error + 0.01;
                assert!(
                    error.abs() < limit,
                    "{name} {expiry} {strike}: {value:?} {exact} {error}"
                );
            }
        }
    }
}

/// Over many seeds, errors average zero and are as large as the standard errors say.
#[test]
fn standard_errors_are_right() {
    let market = flat();
    let option = EuropeanOption::new("S", Call, 105.0, d("2027-03-19")).unwrap();
    let exact = option.price(&market).unwrap().npv;
    // How often the error is below two standard errors. Averages of rounds of Sobol points
    // have a longer tail than a normal distribution.
    for (engine, often) in [(MC(), 0.88), (MC().with_random_numbers(), 0.93)] {
        let engine = engine.with_paths(4096).unwrap();
        let count = 1000;
        let all: Vec<_> = (0..count)
            .map(|seed| engine.with_seed(seed).price(&option, &market).unwrap())
            .collect();
        let average = |f: &dyn Fn(&oxi_ito::SimulatedValue) -> f64| {
            all.iter().map(f).sum::<f64>() / count as f64
        };
        let mean = average(&|v| v.npv - exact);
        let actual = average(&|v| (v.npv - exact).powi(2)).sqrt();
        let claimed = average(&|v| v.standard_error.powi(2)).sqrt();
        assert!(
            mean.abs() < 3.5 * actual / (count as f64).sqrt(),
            "{mean} {actual}"
        );
        assert!((claimed / actual - 1.0).abs() < 0.1, "{claimed} {actual}");
        let share = average(&|v| f64::from(u8::from(off(v, exact).abs() < 2.0)));
        assert!(share > often, "{share}");
    }
}

#[test]
fn accuracy_decides_the_number_of_paths() {
    let market = flat();
    let option = EuropeanOption::new("S", Call, 105.0, d("2027-03-19")).unwrap();
    let option = option.with_quantity(-10.0).unwrap();
    for engine in [MC(), MC().with_random_numbers()] {
        let wanted = engine.with_accuracy(0.5, 1 << 20).unwrap();
        let value = wanted.price(&option, &market).unwrap();
        assert!(value.standard_error <= 0.5 && value.npv < 0.0);
        // The same as asking for that many paths at once.
        let again = engine.with_paths(value.paths).unwrap();
        let again = again.price(&option, &market).unwrap();
        assert_eq!(again.paths, value.paths);
        assert!((again.npv - value.npv).abs() < 1e-10);
        let hopeless = engine.with_accuracy(1e-9, 5000).unwrap();
        let found = hopeless.price(&option, &market);
        assert!(matches!(found, Err(Error::NoConvergence(_))), "{found:?}");
    }
}

#[test]
fn payouts_in_another_currency() {
    let flat = |rate| DiscountCurve::flat(d("2026-03-16"), rate, DayCount::Actual365Fixed).unwrap();
    let pair = Underlying::fx("EURUSD".parse().unwrap(), 1.17, "EUR", "r").unwrap();
    for volatility in [Volatility::flat(0.25).unwrap(), smile()] {
        let market = market_with(share(), volatility)
            .with_curve("EUR", flat(0.021))
            .with_underlying("EURUSD", pair.clone())
            .with_volatility("EURUSD", Volatility::flat(0.075).unwrap())
            .unwrap()
            .with_correlation("S", "EURUSD", 0.4)
            .unwrap();
        let option = EuropeanOption::new("S", Call, 105.0, d("2027-03-19")).unwrap();
        let option = option.paid_in(Currency::Eur, "EURUSD", 1.0).unwrap();
        let exact = option.price(&market).unwrap().npv;
        let value = MC().price(&option, &market).unwrap();
        assert!(off(&value, exact).abs() < 4.0, "{value:?} {exact}");
        let local = MC()
            .with_local_volatility()
            .price(&option, &market)
            .unwrap();
        let grid = FiniteDifferenceEngine::default().with_local_volatility();
        let exact = grid.price(&option, &market).unwrap().npv;
        let limit = 3.0 * local.standard_error + 0.01;
        assert!((local.npv - exact).abs() < limit, "{local:?} {exact}");
    }
    let rate = EuropeanOption::new("EURUSD", Put, 1.2, d("2027-03-19")).unwrap();
    let market = market_with(share(), smile())
        .with_curve("EUR", flat(0.021))
        .with_underlying("EURUSD", pair)
        .with_volatility("EURUSD", Volatility::flat(0.075).unwrap())
        .unwrap();
    let exact = rate.price(&market).unwrap().npv;
    let value = MC().price(&rate, &market).unwrap();
    assert!(off(&value, exact).abs() < 4.0, "{value:?} {exact}");
}

#[test]
fn edges() {
    let market = flat();
    let on = |date| EuropeanOption::new("S", Call, 90.0, d(date)).unwrap();
    let today = MC().price(&on("2026-03-16"), &market).unwrap();
    assert_eq!(
        (today.npv, today.standard_error, today.paths),
        (10.0, 0.0, 0)
    );
    let past = MC().price(&on("2026-03-13"), &market).unwrap();
    assert_eq!((past.npv, past.paths), (0.0, 0));
    assert!(MC().with_paths(0).is_err());
    assert!(MC().with_steps_per_year(0).is_err());
    assert!(MC().with_accuracy(0.0, 1000).is_err());
    assert_eq!(
        MC().with_paths(1)
            .unwrap()
            .price(&on("2026-09-18"), &market)
            .unwrap()
            .paths,
        1024
    );
    let early = PayoffOption::new("S", Arc::new(Capped), d("2027-03-19")).exercisable_at_any_time();
    assert!(matches!(
        MC().price(&early, &market),
        Err(Error::Unsupported(_))
    ));
}

/// The same bits on every platform and for any number of threads.
#[test]
fn values_never_change() {
    let option = EuropeanOption::new("S", Call, 105.0, d("2027-03-19")).unwrap();
    let market = market_with(paying(), smile());
    let bits = |engine: MonteCarloEngine| {
        let value = engine.price(&option, &market).unwrap();
        (value.npv.to_bits(), value.standard_error.to_bits())
    };
    let found = [
        bits(MC()),
        bits(MC().with_random_numbers()),
        bits(MC().with_local_volatility().with_paths(4096).unwrap()),
    ];
    let expected = [
        (0x401a_6c1f_d8f3_82d3, 0x3f44_c4e4_9df0_12d5),
        (0x401a_a764_4fb3_e3c3, 0x3fac_832b_329e_8a61),
        (0x401a_67ce_2fa0_15da, 0x3f85_0b95_8198_8b57),
    ];
    assert_eq!(found, expected, "{found:#x?}");
}
