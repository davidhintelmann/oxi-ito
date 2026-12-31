// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Simulated options with early exercise, against finite differences, closed forms and
//! published bounds. Values on two underlyings are in fixtures/early_exercise.json.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use std::sync::Arc;

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    AmericanOption, BasketOption, BermudanOption, Currency, CustomPayoff, Date, DayCount,
    DiscountCurve, Error, EuropeanOption, FiniteDifferenceEngine, Market, MonteCarloEngine,
    OptionValue, PayoffOption, PricingEngine, RainbowOption, Result, SimulatedValue, SpreadOption,
    Underlying, Volatility,
};

const MC: fn() -> MonteCarloEngine = MonteCarloEngine::default;

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

const TODAY: &str = "2026-03-16";
const EXPIRY: &str = "2027-03-19";

fn flat(rate: f64) -> DiscountCurve {
    DiscountCurve::flat(d(TODAY), rate, DayCount::Actual365Fixed).unwrap()
}

/// Shares S and T, of which S can pay cash dividends and have a smile.
fn market(cash: bool, smile: bool) -> Market {
    let share = |spot| Underlying::new(spot, "r").unwrap().with_dividend_curve("q");
    let dividends = [(d("2026-06-15"), 4.0), (d("2026-12-15"), 4.0)];
    let first = if cash {
        share(100.0).with_cash_dividends(&dividends).unwrap()
    } else {
        share(100.0)
    };
    let row: Vec<(f64, f64)> = [
        (60.0, 0.34),
        (80.0, 0.29),
        (100.0, 0.25),
        (120.0, 0.23),
        (150.0, 0.22),
    ]
    .to_vec();
    let volatility = if smile {
        Volatility::by_strike(&[(d("2026-09-18"), row.clone()), (d(EXPIRY), row)])
            .unwrap()
            .with_cubic_strikes()
            .unwrap()
    } else {
        Volatility::flat(0.25).unwrap()
    };
    let pair = Underlying::fx("EURUSD".parse().unwrap(), 1.17, "q", "r").unwrap();
    Market::new(d(TODAY))
        .with_curve("r", flat(0.06))
        .with_curve("q", flat(0.01))
        .with_underlying("S", first)
        .with_volatility("S", volatility)
        .unwrap()
        .with_underlying("T", share(95.0))
        .with_volatility("T", Volatility::flat(0.35).unwrap())
        .unwrap()
        .with_underlying("EURUSD", pair)
        .with_volatility("EURUSD", Volatility::flat(0.08).unwrap())
        .unwrap()
        .with_correlations(&[("S", "T", 0.4), ("S", "EURUSD", 0.3), ("T", "EURUSD", 0.1)])
        .unwrap()
}

fn quarters() -> [Date; 4] {
    ["2026-06-19", "2026-09-18", "2026-12-18", EXPIRY].map(d)
}

fn simulate<T>(engine: MonteCarloEngine, option: &T, market: &Market) -> SimulatedValue
where
    MonteCarloEngine: PricingEngine<T, Output = SimulatedValue>,
{
    engine.price(option, market).unwrap()
}

/// A rule cannot do better than the best one, and loses little.
fn below(what: &str, value: &SimulatedValue, exact: f64, lost: f64, method: f64) {
    let error = value.npv - exact;
    let chance = 4.0 * value.standard_error + method;
    assert!(
        error < chance && error > -chance - lost,
        "{what}: {} {exact}, {error}",
        value.npv
    );
}

#[test]
fn exercise_on_some_dates_matches_a_grid() {
    let fine = FiniteDifferenceEngine::default()
        .with_size(800, 400)
        .unwrap();
    for (cash, smile) in [(false, false), (true, false), (false, true), (true, true)] {
        let market = market(cash, smile);
        for (kind, strike) in [(Put, 90.0), (Put, 110.0), (Call, 95.0)] {
            let option = BermudanOption::new("S", kind, strike, &quarters()).unwrap();
            let exact = fine.price(&option, &market).unwrap().npv;
            let what = format!("{cash} {smile} {kind} {strike}");
            below(&what, &simulate(MC(), &option, &market), exact, 0.01, 2e-3);
            if smile {
                let exact = fine.with_local_volatility().price(&option, &market);
                let value = simulate(MC().with_local_volatility(), &option, &market);
                below(&what, &value, exact.unwrap().npv, 0.01, 0.02);
            }
        }
    }
}

#[test]
fn exercise_at_any_time_is_nearly_continuous() {
    for cash in [false, true] {
        let market = market(cash, false);
        for (kind, strike) in [(Put, 100.0), (Put, 125.0), (Call, 80.0)] {
            let option = AmericanOption::new("S", kind, strike, d(EXPIRY)).unwrap();
            let exact = option.price(&market).unwrap().npv;
            let value = simulate(MC(), &option, &market);
            below(
                &format!("{cash} {kind} {strike}"),
                &value,
                exact,
                0.06,
                1e-3,
            );
        }
        // More days to exercise come closer.
        let option = AmericanOption::new("S", Put, 110.0, d(EXPIRY)).unwrap();
        let value = |steps| {
            let engine = MC().with_steps_per_year(steps).unwrap();
            simulate(engine, &option, &market).npv
        };
        assert!(value(5) < value(50));
    }
}

/// Waiting is never worth it here, so the value is what exercise pays now, without any error.
#[test]
fn exercise_now() {
    let market = market(false, false);
    let option = AmericanOption::new("S", Put, 180.0, d(EXPIRY)).unwrap();
    let value = simulate(MC().with_greeks().with_upper_bound(), &option, &market);
    assert!((value.npv - 80.0).abs() < 1e-9 && value.standard_error < 1e-9);
    let greeks = value.greeks.unwrap();
    assert!((greeks.underlyings[0].delta + 1.0).abs() < 1e-9 && greeks.rho.abs() < 1e-9);
    // The bound is above the value, by little.
    let above = value.upper_bound.unwrap() - 80.0;
    assert!((-1e-9..0.01).contains(&above), "{above}");
    // Only if today is one of the dates.
    let later = BermudanOption::new("S", Put, 180.0, &quarters()).unwrap();
    assert!(simulate(MC(), &later, &market).npv < 79.5);
    let mut dates = quarters().to_vec();
    dates.extend([TODAY, "2026-01-02"].map(d));
    let now = BermudanOption::new("S", Put, 180.0, &dates).unwrap();
    assert!((simulate(MC(), &now, &market).npv - 80.0).abs() < 1e-9);
    // On the expiry date there is nothing to decide, and after it nothing to have.
    let last = AmericanOption::new("S", Put, 110.0, d(TODAY)).unwrap();
    let value = simulate(MC().with_upper_bound(), &last, &market);
    assert_eq!((value.npv, value.upper_bound), (10.0, Some(10.0)));
    let gone = AmericanOption::new("S", Put, 110.0, d("2026-03-13")).unwrap();
    assert_eq!(simulate(MC(), &gone, &market).npv, 0.0);
}

/// Without dividends, a call is best kept.
#[test]
fn calls_without_dividends_are_kept() {
    let market = Market::new(d(TODAY))
        .with_curve("r", flat(0.05))
        .with_underlying("S", Underlying::new(100.0, "r").unwrap())
        .with_volatility("S", Volatility::flat(0.3).unwrap())
        .unwrap();
    let option = AmericanOption::new("S", Call, 90.0, d(EXPIRY)).unwrap();
    let european = EuropeanOption::new("S", Call, 90.0, d(EXPIRY)).unwrap();
    let exact = european.price(&market).unwrap().npv;
    below("call", &simulate(MC(), &option, &market), exact, 0.01, 0.0);
}

#[test]
fn quantos_and_payoffs_of_your_own() {
    let market = market(false, false);
    let quanto = AmericanOption::new("S", Put, 110.0, d(EXPIRY)).unwrap();
    let quanto = quanto.paid_in(Currency::Eur, "EURUSD", 0.9).unwrap();
    let exact = quanto.price(&market).unwrap().npv;
    below(
        "quanto",
        &simulate(MC(), &quanto, &market),
        exact,
        0.04,
        0.0,
    );

    /// Can cost something, so that it is not always exercised.
    #[derive(Debug)]
    struct Forward;
    impl CustomPayoff for Forward {
        fn values(&self, prices: &[f64]) -> Result<Vec<f64>> {
            Ok(prices.iter().map(|p| 100.0 - p).collect())
        }
    }
    let option = PayoffOption::new("S", Arc::new(Forward), d(EXPIRY));
    let option = option.exercisable_on(&quarters()).unwrap();
    let exact = option.price(&market).unwrap().npv;
    below("own", &simulate(MC(), &option, &market), exact, 0.02, 2e-3);
}

fn fixture() -> serde_json::Value {
    let text = include_str!("../../../fixtures/early_exercise.json");
    let file: serde_json::Value = serde_json::from_str(text).unwrap();
    file["data"].clone()
}

#[test]
fn two_underlyings_match_quantlib() {
    let data = fixture();
    let number = |name: &str, i: usize| data[name][i].as_f64().unwrap();
    let mut market = Market::new(d(TODAY)).with_curve("r", flat(data["rate"].as_f64().unwrap()));
    for (i, name) in ["A", "B"].into_iter().enumerate() {
        let share = Underlying::new(number("spots", i), "r").unwrap();
        market = market
            .with_curve(name, flat(number("dividend_yields", i)))
            .with_underlying(name, share.with_dividend_curve(name))
            .with_volatility(name, Volatility::flat(number("volatilities", i)).unwrap())
            .unwrap();
    }
    let rho = data["correlation"].as_f64().unwrap();
    let market = market.with_correlation("A", "B", rho).unwrap();
    let dates = data["dates"].as_array().unwrap().iter();
    let dates: Vec<Date> = dates.map(|x| d(x.as_str().unwrap())).collect();
    let last = dates[dates.len() - 1];
    macro_rules! check {
        ($option:expr, $case:expr) => {
            let (option, case) = ($option.unwrap(), $case);
            for (right, option, lost) in [
                (
                    "dates",
                    option.clone().exercisable_on(&dates).unwrap(),
                    0.02,
                ),
                ("american", option.exercisable_at_any_time(), 0.06),
            ] {
                let exact = case[right].as_f64().unwrap();
                let method = 2.0 * case[format!("{right}_error")].as_f64().unwrap() + 2e-3;
                let value = simulate(MC(), &option, &market);
                below(&format!("{right} {case}"), &value, exact, lost, method);
            }
        };
    }
    for case in data["cases"].as_array().unwrap() {
        let kind = case["kind"].as_str().unwrap().parse().unwrap();
        let strike = case["strike"].as_f64().unwrap();
        match case["name"].as_str().unwrap() {
            "best" => {
                check!(RainbowOption::best_of("A", "B", kind, strike, last), case);
            }
            "worst" => {
                check!(RainbowOption::worst_of("A", "B", kind, strike, last), case);
            }
            "spread" => {
                check!(SpreadOption::new("A", "B", kind, strike, last), case);
            }
            _ => {
                let weights = [("A", 0.5), ("B", 0.5)];
                check!(BasketOption::new(&weights, kind, strike, last), case);
            }
        }
    }
}

/// Calls on the best of several independent prices, exercised now or on nine dates in three
/// years, against the 95% confidence intervals in table 2 of L. Andersen and M. Broadie, "Primal-dual simulation algorithm
/// for pricing multidimensional American options" (2004).
#[test]
fn bounds_hold_the_published_values() {
    let dates: Vec<Date> = (0..=9)
        .map(|i| d(TODAY).add_days(1095 * i / 9).unwrap())
        .collect();
    for (count, spot, low, high) in [
        (2, 90.0, 8.053, 8.082),
        (2, 100.0, 13.892, 13.934),
        (2, 110.0, 21.316, 21.359),
        (3, 90.0, 11.265, 11.308),
        (3, 100.0, 18.661, 18.728),
        (3, 110.0, 27.512, 27.663),
        (5, 90.0, 16.602, 16.655),
        (5, 100.0, 26.109, 26.292),
        (5, 110.0, 36.704, 36.832),
    ] {
        let names = &["A", "B", "C", "D", "E"][..count];
        let mut market = Market::new(d(TODAY))
            .with_curve("r", flat(0.05))
            .with_curve("q", flat(0.1));
        let mut pairs = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let share = Underlying::new(spot, "r").unwrap().with_dividend_curve("q");
            market = market
                .with_underlying(*name, share)
                .with_volatility(*name, Volatility::flat(0.2).unwrap())
                .unwrap();
            pairs.extend(names[..i].iter().map(|other| (*other, *name, 0.0)));
        }
        let market = market.with_correlations(&pairs).unwrap();
        let option = RainbowOption::of_many(names, Call, true, 100.0, dates[9]).unwrap();
        let option = option.exercisable_on(&dates).unwrap();
        let value = simulate(MC().with_upper_bound(), &option, &market);
        let (bound, error) = (value.upper_bound.unwrap(), value.upper_bound_error.unwrap());
        assert!(value.npv < high + 3.0 * value.standard_error, "{value:?}");
        assert!(bound > low - 3.0 * error, "{value:?}");
        // Little is left between them.
        assert!(
            (0.0..0.006 * spot * 0.3).contains(&(bound - value.npv)),
            "{value:?}"
        );
        let sold = option.with_quantity(-2.0).unwrap();
        let sold = simulate(MC().with_upper_bound(), &sold, &market);
        assert!((sold.upper_bound.unwrap() + 2.0 * bound).abs() < 1e-10);
    }
}

#[test]
fn bounds_hold_with_smiles_and_dividends() {
    let market = market(true, true);
    let grid = FiniteDifferenceEngine::default().with_local_volatility();
    for strike in [95.0, 115.0] {
        let option = BermudanOption::new("S", Put, strike, &quarters()).unwrap();
        let exact = grid.price(&option, &market).unwrap().npv;
        let engine = MC().with_local_volatility().with_upper_bound();
        let value = simulate(engine, &option, &market);
        let (bound, error) = (value.upper_bound.unwrap(), value.upper_bound_error.unwrap());
        assert!(
            bound > exact - 3.0 * error - 0.02 && bound < exact + 0.2,
            "{value:?} {exact}"
        );
    }
    let european = EuropeanOption::new("S", Put, 95.0, d(EXPIRY)).unwrap();
    let value = simulate(MC().with_upper_bound(), &european, &market);
    assert_eq!(value.upper_bound, None);
}

/// One underlying in a basket must give back what it is worth alone.
#[test]
fn baskets_of_one_match_a_grid() {
    let market = market(true, true);
    let grid = FiniteDifferenceEngine::default().with_local_volatility();
    let alone = BermudanOption::new("S", Put, 105.0, &quarters()).unwrap();
    let exact = grid.price(&alone, &market).unwrap().npv;
    let basket = BasketOption::new(&[("S", 1.0), ("T", 0.0)], Put, 105.0, d(EXPIRY)).unwrap();
    let basket = basket.exercisable_on(&quarters()).unwrap();
    let value = simulate(MC().with_local_volatility(), &basket, &market);
    below("basket", &value, exact, 0.02, 0.02);
}

fn greeks_match(what: &str, value: &SimulatedValue, exact: &OptionValue, share: f64) {
    let (found, errors) = (
        value.greeks.as_ref().unwrap(),
        value.greek_errors.as_ref().unwrap(),
    );
    let (own, own_errors) = (&found.underlyings[0], &errors.underlyings[0]);
    for (name, x, error, exact, share) in [
        ("delta", own.delta, own_errors.delta, exact.delta, share),
        (
            "gamma",
            own.gamma,
            own_errors.gamma,
            exact.gamma,
            5.0 * share,
        ),
        ("vega", own.vega, own_errors.vega, exact.vega, share),
        (
            "dividend rho",
            own.dividend_rho,
            own_errors.dividend_rho,
            exact.dividend_rho,
            share,
        ),
        ("rho", found.rho, errors.rho, exact.rho, 2.0 * share),
    ] {
        let limit = 4.0 * error + share * exact.abs();
        assert!(
            (x - exact).abs() <= limit,
            "{what} {name}: {x} {exact}, error {error}"
        );
        assert!(
            error < 0.15 * exact.abs(),
            "{what} {name}: {x} has an error of {error}"
        );
    }
}

#[test]
fn greeks_match_other_methods() {
    let engine = MC().with_greeks();
    for cash in [false, true] {
        let market = market(cash, false);
        for strike in [95.0, 108.0] {
            let some = BermudanOption::new("S", Put, strike, &quarters()).unwrap();
            let exact = some.price(&market).unwrap();
            greeks_match(
                "some dates",
                &simulate(engine, &some, &market),
                &exact,
                0.01,
            );
            let any = AmericanOption::new("S", Put, strike, d(EXPIRY)).unwrap();
            let exact = any.price(&market).unwrap();
            greeks_match("any time", &simulate(engine, &any, &market), &exact, 0.02);
        }
    }
}

#[test]
fn closed_forms_refuse_early_exercise() {
    let market = market(false, false);
    let option = SpreadOption::new("S", "T", Put, 5.0, d(EXPIRY)).unwrap();
    assert_eq!(option.exercise_dates(), Some(&[][..]));
    let any = option.clone().exercisable_at_any_time();
    assert_eq!(any.exercise_dates(), None);
    assert!(matches!(any.price(&market), Err(Error::Unsupported(_))));
    assert!(matches!(
        any.quote_sensitivities(&market, "r"),
        Err(Error::Unsupported(_))
    ));
    assert!(simulate(MC(), &any, &market).npv > 0.0);
    for bad in [&[][..], &[d("2027-03-20")]] {
        assert!(option.clone().exercisable_on(bad).is_err());
    }
    assert!(MC().with_exercise_paths(0).is_err());
}

/// The same bits on every platform and for any number of threads.
#[test]
fn values_never_change() {
    let market = market(true, true);
    let engine = MC()
        .with_paths(8192)
        .unwrap()
        .with_exercise_paths(8192)
        .unwrap();
    let bits = |value: SimulatedValue| {
        let more = value.upper_bound.or(value.greeks.map(|g| g.rho));
        [value.npv, value.standard_error, more.unwrap_or(0.0)].map(f64::to_bits)
    };
    let put = AmericanOption::new("S", Put, 105.0, d(EXPIRY)).unwrap();
    let some = BermudanOption::new("S", Put, 105.0, &quarters()).unwrap();
    let best = RainbowOption::best_of("S", "T", Call, 100.0, d(EXPIRY)).unwrap();
    let best = best.exercisable_on(&quarters()).unwrap();
    let found = [
        bits(simulate(engine.with_greeks(), &put, &market)),
        bits(simulate(
            engine.with_local_volatility().with_upper_bound(),
            &some,
            &market,
        )),
        bits(simulate(
            engine.with_random_numbers().with_upper_bound(),
            &best,
            &market,
        )),
    ];
    let expected = [
        [0x402c3cbb3d87618e, 0x3f7d3b41d735f86f, 0xc04d56e1d62f5bd4],
        [0x402bf830aa9defa2, 0x3f97585cf28e04dd, 0x402c03ba280122c8],
        [0x403136b1af5c7345, 0x3fbed762599b4e6c, 0x40313af1db887eef],
    ];
    assert_eq!(found, expected, "{found:#x?}");
}

#[test]
fn standard_errors_are_right() {
    let market = market(false, false);
    let option = BermudanOption::new("S", Put, 105.0, &quarters()).unwrap();
    let engine = MC().with_random_numbers().with_paths(2048).unwrap();
    let engine = engine.with_exercise_paths(1 << 14).unwrap();
    let runs = (0..400).map(|seed| simulate(engine.with_seed(seed), &option, &market));
    let runs: Vec<_> = runs.collect();
    let count = runs.len() as f64;
    let mean = runs.iter().map(|v| v.npv).sum::<f64>() / count;
    let spread = runs.iter().map(|v| (v.npv - mean).powi(2)).sum::<f64>() / (count - 1.0);
    let claimed = runs.iter().map(|v| v.standard_error.powi(2)).sum::<f64>() / count;
    let ratio = (spread / claimed).sqrt();
    assert!((0.87..1.13).contains(&ratio), "{ratio}");
    // Every rule loses a little, and none gains.
    let exact = option.price(&market).unwrap().npv;
    let error = (spread / count).sqrt();
    assert!(
        mean < exact + 3.0 * error && mean > exact - 0.02,
        "{mean} {exact} {error}"
    );
}
