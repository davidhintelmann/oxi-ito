// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1 (test-suite/asianoptions.cpp, test-suite/basketoption.cpp,
// test-suite/mclongstaffschwartzengine.cpp).
// Copyright (C) 2006 Klaus Spanderen
// Copyright (C) 2007 StatPro Italia srl
// Copyright (C) 2015 Thema Consulting SA
// Copyright (C) 2003, 2004 Ferdinando Ametrano
// Copyright (C) 2005, 2007, 2008, 2017 StatPro Italia srl
// Copyright (C) 2009, 2011 Master IMAFA - Polytech'Nice Sophia - Université de Nice Sophia Antipolis
// Copyright (C) 2014 Bernd Lewerenz
// Copyright (C) 2020, 2021 Jack Gillett
// Copyright (C) 2021 Skandinaviska Enskilda Banken AB (publ)
// Copyright (C) 2003, 2004, 2005, 2008 StatPro Italia srl
// Copyright (C) 2004 Ferdinando Ametrano
// Copyright (C) 2004 Neil Firth
// Copyright (C) 2026 Yassine Idyiahia

//! QuantLib's tests of simulated options, with its published values and tolerances.
//!
//! Left out: averages of 500 and 1,000 prices, which fall on the same days more than once;
//! exercise probabilities, which oxi-ito does not report; and Heston, which belongs to a later
//! part of milestone 4. Other cases read their expected values from fixtures/simulated.json.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    AmericanOption, AsianOption, BasketOption, Date, DayCount, DiscountCurve, Market,
    MonteCarloEngine, OptionKind, PricingEngine, RainbowOption, Tenor, TimeUnit, Underlying,
    Volatility,
};

fn today() -> Date {
    Date::new(2026, 3, 16).unwrap()
}

fn later(days: i32) -> Date {
    today().add_days(days).unwrap()
}

fn market(shares: &[(&str, f64, f64)], r: f64, q: f64) -> Market {
    let flat = |rate| DiscountCurve::flat(today(), rate, DayCount::Actual360).unwrap();
    let mut market = Market::new(today())
        .with_curve("r", flat(r))
        .with_curve("q", flat(q));
    for &(name, spot, volatility) in shares {
        let share = Underlying::new(spot, "r").unwrap().with_dividend_curve("q");
        let volatility = Volatility::flat(volatility).unwrap();
        market = market
            .with_underlying(name, share)
            .with_volatility(
                name,
                volatility.with_day_count(DayCount::Actual360).unwrap(),
            )
            .unwrap();
    }
    market
}

/// Levy's dates: the first one, and others evenly spaced over eleven months.
fn dates(first: i32, count: usize) -> Vec<Date> {
    let one = |i| later((f64::from(first) + 330.0 * i as f64 / (count - 1) as f64).round() as i32);
    (0..count).map(one).collect()
}

fn simulate<T>(option: &T, market: &Market) -> f64
where
    MonteCarloEngine: PricingEngine<T, Output = oxi_ito::SimulatedValue>,
{
    MonteCarloEngine::default()
        .price(option, market)
        .unwrap()
        .npv
}

/// Days to the first price, number of prices and value, from Levy, "Asian Option", in
/// "Exotic Options: The State of the Art" (1997).
const AVERAGE_PRICE: [(i32, usize, f64); 24] = [
    (0, 2, 1.3942835683),
    (0, 4, 1.5852442983),
    (0, 8, 1.66970673),
    (0, 12, 1.6980019214),
    (0, 26, 1.7255070456),
    (0, 52, 1.7401553533),
    (0, 100, 1.7478303712),
    (0, 250, 1.7490291943),
    (30, 2, 1.8496053697),
    (30, 4, 2.0111495205),
    (30, 8, 2.0852138818),
    (30, 12, 2.1105094397),
    (30, 26, 2.1346526695),
    (30, 52, 2.147489651),
    (30, 100, 2.154728109),
    (30, 250, 2.1564276565),
    (90, 2, 2.63315092584),
    (90, 4, 2.76723962361),
    (90, 8, 2.83124836881),
    (90, 12, 2.84290301412),
    (90, 26, 2.88179560417),
    (90, 52, 2.88447044543),
    (90, 100, 2.89985329603),
    (90, 250, 2.90047296063),
];
const AVERAGE_STRIKE: [(i32, usize, f64); 24] = [
    (0, 2, 1.51917595129),
    (0, 4, 1.67940165674),
    (0, 8, 1.75371215251),
    (0, 12, 1.77595318693),
    (0, 26, 1.81430536630),
    (0, 52, 1.82269246898),
    (0, 100, 1.83822402464),
    (0, 250, 1.83875059026),
    (30, 2, 1.51154400089),
    (30, 4, 1.67103508506),
    (30, 8, 1.74529684070),
    (30, 12, 1.76667074564),
    (30, 26, 1.80528400613),
    (30, 52, 1.81400883891),
    (30, 100, 1.82922901451),
    (30, 250, 1.82937111773),
    (90, 2, 1.49648170891),
    (90, 4, 1.65443100462),
    (90, 8, 1.72817806731),
    (90, 12, 1.74877367895),
    (90, 26, 1.78733801988),
    (90, 52, 1.79624826757),
    (90, 100, 1.81114186876),
    (90, 250, 1.81101152587),
];

#[test]
fn arithmetic_average_price() {
    let market = market(&[("S", 90.0, 0.13)], 0.025, 0.06);
    for (first, count, expected) in AVERAGE_PRICE {
        let dates = dates(first, count);
        let last = dates[count - 1];
        let option = AsianOption::new("S", Put, 87.0, last, &dates).unwrap();
        let found = simulate(&option, &market);
        assert!(
            (found - expected).abs() < 2e-2,
            "{first} {count}: {found} {expected}"
        );
    }
}

#[test]
fn arithmetic_average_strike() {
    let market = market(&[("S", 90.0, 0.13)], 0.025, 0.06);
    for (first, count, expected) in AVERAGE_STRIKE {
        let dates = dates(first, count);
        let option = AsianOption::floating("S", Call, dates[count - 1], &dates).unwrap();
        let found = simulate(&option, &market);
        assert!(
            (found - expected).abs() < 2e-2,
            "{first} {count}: {found} {expected}"
        );
    }
}

#[test]
fn average_strike_depends_on_the_expiry() {
    let market = market(&[("S", 90.0, 0.2)], 0.0, 0.0);
    let month = |n| today().add_tenor(Tenor::new(n, TimeUnit::Months)).unwrap();
    let dates: Vec<Date> = (0..=6).map(month).collect();
    let value = |expiry| {
        let option = AsianOption::floating("S", Call, expiry, &dates).unwrap();
        simulate(&option, &market)
    };
    assert!(value(month(9)) > value(month(6)));
}

/// Months of 30 days, strike, correlation and value, from Barraquand and Martineau,
/// "Numerical Valuation of High Dimensional American Securities" (1995).
#[test]
fn best_of_three() {
    let shares = [("A", 40.0, 0.2), ("B", 40.0, 0.3), ("C", 40.0, 0.5)];
    let market = market(&shares, 0.05, 0.0);
    for (months, strike, rho, expected) in [
        (1, 35.0, 0.0, 0.00),
        (1, 40.0, 0.0, 0.13),
        (1, 45.0, 0.0, 2.26),
        (4, 40.0, 0.0, 0.25),
        (4, 45.0, 0.0, 1.55),
        (7, 45.0, 0.0, 1.41),
        (7, 40.0, 0.5, 0.91),
    ] {
        let pairs = [("A", "B", rho), ("A", "C", rho), ("B", "C", rho)];
        let market = market.with_correlations(&pairs).unwrap();
        let expiry = later(30 * months);
        let option = RainbowOption::of_many(&["A", "B", "C"], Put, true, strike, expiry).unwrap();
        let found = simulate(&option, &market);
        assert!(
            (found - expected).abs() < 0.01 * 40.0,
            "{months} {strike}: {found}"
        );
        // The published values have two digits.
        assert!(
            (found - expected).abs() < 0.015,
            "{months} {strike}: {found} {expected}"
        );
    }
}

fn fixture() -> serde_json::Value {
    let text = include_str!("../../../fixtures/simulated.json");
    let file: serde_json::Value = serde_json::from_str(text).unwrap();
    file["data"].clone()
}

fn date(value: &serde_json::Value) -> Date {
    value.as_str().unwrap().parse().unwrap()
}

/// A market of the fixtures, whose times count 365 days.
fn fixture_market(case: &serde_json::Value, spots: &[f64], volatilities: &[f64]) -> Market {
    let flat = |name: &str| {
        DiscountCurve::flat(
            today(),
            case[name].as_f64().unwrap(),
            DayCount::Actual365Fixed,
        )
    };
    let mut market = Market::new(today())
        .with_curve("r", flat("rate").unwrap())
        .with_curve("q", flat("dividend_yield").unwrap());
    for ((name, &spot), &volatility) in ["A", "B", "C"].iter().zip(spots).zip(volatilities) {
        let share = Underlying::new(spot, "r").unwrap().with_dividend_curve("q");
        market = market
            .with_underlying(*name, share)
            .with_volatility(*name, Volatility::flat(volatility).unwrap())
            .unwrap();
    }
    market
}

#[test]
fn average_strikes_match_quantlib() {
    let data = fixture();
    let dates: Vec<Date> = data["dates"].as_array().unwrap().iter().map(date).collect();
    for case in data["average_strikes"].as_array().unwrap() {
        let number = |name: &str| case[name].as_f64().unwrap();
        let market = fixture_market(case, &[100.0], &[number("volatility")]);
        let kind = case["kind"].as_str().unwrap().parse().unwrap();
        let option = AsianOption::floating("A", kind, date(&data["expiry"]), &dates).unwrap();
        let engine = MonteCarloEngine::default();
        let value = engine.price(&option, &market).unwrap();
        let limit = 4.0 * value.standard_error.hypot(number("arithmetic_error"));
        assert!(
            (value.npv - number("arithmetic")).abs() < limit,
            "{value:?} {case}"
        );
        // QuantLib has a closed form for the geometric average. It takes the first date of the
        // average for today, which leaves out the dividends up to then. With them it agrees
        // with Margrabe's formula for the exchange of two assets.
        let first = f64::from(dates[0].unix_days() - today().unix_days()) / 365.0;
        let exact = number("geometric") * (-number("dividend_yield") * first).exp();
        let option = option.with_geometric_average();
        let seeds = 32;
        let (mut mean, mut variance) = (0.0, 0.0);
        for seed in 0..seeds {
            let value = engine.with_seed(seed).price(&option, &market).unwrap();
            mean += value.npv / seeds as f64;
            variance += (value.standard_error / seeds as f64).powi(2);
        }
        assert!(
            (mean - exact).abs() < 4.0 * variance.sqrt(),
            "{mean} {exact} {case}"
        );
    }
}

#[test]
fn best_and_worst_of_three_match_quantlib() {
    let data = fixture();
    let three = &data["three"];
    let numbers = |name: &str| -> Vec<f64> {
        let list = three[name].as_array().unwrap().iter();
        list.map(|x| x.as_f64().unwrap()).collect()
    };
    let rho = numbers("correlations");
    let market = fixture_market(three, &numbers("spots"), &numbers("volatilities"))
        .with_correlations(&[("A", "B", rho[0]), ("A", "C", rho[1]), ("B", "C", rho[2])])
        .unwrap();
    for case in three["values"].as_array().unwrap() {
        let kind = case["kind"].as_str().unwrap().parse().unwrap();
        let (best, expiry) = (case["pick"] == "best", date(&data["expiry"]));
        let option = RainbowOption::of_many(&["A", "B", "C"], kind, best, 100.0, expiry).unwrap();
        let value = MonteCarloEngine::default().price(&option, &market).unwrap();
        let limit = 4.0 * value.standard_error.hypot(case["error"].as_f64().unwrap());
        let error = value.npv - case["npv"].as_f64().unwrap();
        assert!(error.abs() < limit, "{value:?} {case}");
    }
}

/// Kind, strike, spot price, dividend yield, rate, years, volatility, value and tolerance as a
/// share of the spot price.
type OneAsset = (OptionKind, f64, f64, f64, f64, f64, f64, f64, f64);

const ONE_ASSET: [OneAsset; 30] = [
    (Put, 100.0, 80.0, 0.0, 0.06, 0.5, 0.4, 21.6059, 1e-2),
    (Put, 100.0, 85.0, 0.0, 0.06, 0.5, 0.4, 18.0374, 1e-2),
    (Put, 100.0, 90.0, 0.0, 0.06, 0.5, 0.4, 14.9187, 1e-2),
    (Put, 100.0, 95.0, 0.0, 0.06, 0.5, 0.4, 12.2314, 1e-2),
    (Put, 100.0, 100.0, 0.0, 0.06, 0.5, 0.4, 9.9458, 1e-2),
    (Put, 100.0, 105.0, 0.0, 0.06, 0.5, 0.4, 8.0281, 1e-2),
    (Put, 100.0, 110.0, 0.0, 0.06, 0.5, 0.4, 6.4352, 1e-2),
    (Put, 100.0, 115.0, 0.0, 0.06, 0.5, 0.4, 5.1265, 1e-2),
    (Put, 100.0, 120.0, 0.0, 0.06, 0.5, 0.4, 4.0611, 1e-2),
    (Put, 40.0, 36.0, 0.0, 0.06, 1.0, 0.2, 4.478, 1e-2),
    (Put, 40.0, 36.0, 0.0, 0.06, 2.0, 0.2, 4.84, 1e-2),
    (Put, 40.0, 36.0, 0.0, 0.06, 1.0, 0.4, 7.101, 1e-2),
    (Put, 40.0, 36.0, 0.0, 0.06, 2.0, 0.4, 8.508, 1e-2),
    (Put, 40.0, 38.0, 0.0, 0.06, 1.0, 0.2, 3.25, 1e-2),
    (Put, 40.0, 38.0, 0.0, 0.06, 2.0, 0.2, 3.745, 1e-2),
    (Put, 40.0, 38.0, 0.0, 0.06, 1.0, 0.4, 6.148, 1e-2),
    (Put, 40.0, 38.0, 0.0, 0.06, 2.0, 0.4, 7.67, 1e-2),
    (Put, 40.0, 40.0, 0.0, 0.06, 1.0, 0.2, 2.314, 1e-2),
    (Put, 40.0, 40.0, 0.0, 0.06, 2.0, 0.2, 2.885, 1e-2),
    (Put, 40.0, 40.0, 0.0, 0.06, 1.0, 0.4, 5.312, 1e-2),
    (Put, 40.0, 40.0, 0.0, 0.06, 2.0, 0.4, 6.92, 1e-2),
    (Put, 40.0, 42.0, 0.0, 0.06, 1.0, 0.2, 1.617, 1e-2),
    (Put, 40.0, 42.0, 0.0, 0.06, 2.0, 0.2, 2.212, 1e-2),
    (Put, 40.0, 42.0, 0.0, 0.06, 1.0, 0.4, 4.582, 1e-2),
    (Put, 40.0, 42.0, 0.0, 0.06, 2.0, 0.4, 6.248, 1e-2),
    (Put, 40.0, 44.0, 0.0, 0.06, 1.0, 0.2, 1.11, 1e-2),
    (Put, 40.0, 44.0, 0.0, 0.06, 2.0, 0.2, 1.69, 1e-2),
    (Put, 40.0, 44.0, 0.0, 0.06, 1.0, 0.4, 3.948, 1e-2),
    (Put, 40.0, 44.0, 0.0, 0.06, 2.0, 0.4, 5.647, 1e-2),
    (Put, 100.0, 80.0, 0.0, 0.06, 0.5, 0.4, 21.6059, 1e-2),
];

#[test]
fn american_options_on_one_underlying() {
    for (kind, strike, spot, q, r, years, volatility, expected, tolerance) in ONE_ASSET {
        let market = market(&[("S", spot, volatility)], r, q);
        let expiry = later((years * 360.0_f64).round() as i32);
        let option = AmericanOption::new("S", kind, strike, expiry).unwrap();
        let found = simulate(&option, &market);
        let error = (found - expected).abs() / spot;
        assert!(
            error < tolerance,
            "{strike} {spot} {years}: {found} {expected}"
        );
    }
}

/// Months of 30 days, strike, correlation and value, from Barraquand and Martineau (1995). A
/// put that is worth what exercise pays now is exercised now.
#[test]
fn american_best_of_three() {
    let shares = [("A", 40.0, 0.2), ("B", 40.0, 0.3), ("C", 40.0, 0.5)];
    let market = market(&shares, 0.05, 0.0);
    for (months, strike, rho, expected) in [
        (1, 35.0, 0.0, 0.00),
        (1, 40.0, 0.0, 0.23),
        (1, 45.0, 0.0, 5.00),
        (4, 40.0, 0.0, 0.44),
        (4, 45.0, 0.0, 5.00),
        (7, 45.0, 0.0, 5.00),
        (7, 40.0, 0.5, 1.19),
    ] {
        let pairs = [("A", "B", rho), ("A", "C", rho), ("B", "C", rho)];
        let market = market.with_correlations(&pairs).unwrap();
        let expiry = later(30 * months);
        let option = RainbowOption::of_many(&["A", "B", "C"], Put, true, strike, expiry).unwrap();
        let found = simulate(&option.exercisable_at_any_time(), &market);
        assert!(
            (found - expected).abs() < 0.01 * 40.0,
            "{months} {strike}: {found}"
        );
    }
}

/// From Tavella, "Quantitative Methods in Derivatives Pricing" (2002).
#[test]
fn american_best_of_three_by_tavella() {
    let shares = [("A", 100.0, 0.2), ("B", 100.0, 0.2), ("C", 100.0, 0.2)];
    let market = market(&shares, 0.05, 0.1)
        .with_correlations(&[("A", "B", -0.25), ("A", "C", 0.25), ("B", "C", 0.3)])
        .unwrap();
    let option = RainbowOption::of_many(&["A", "B", "C"], Call, true, 100.0, later(1080)).unwrap();
    let found = simulate(&option.exercisable_at_any_time(), &market);
    assert!((found - 18.082).abs() < 0.01 * 100.0, "{found}");
}

/// From Glasserman, "Monte Carlo Methods in Financial Engineering" (2004), page 462. QuantLib
/// allows 2.34 of its standard errors, which are about 0.1 with 4,096 paths.
#[test]
fn american_best_of_two_by_glasserman() {
    for (spot, expected) in [(90.0, 8.08), (100.0, 13.90), (110.0, 21.34)] {
        let market = market(&[("A", spot, 0.2), ("B", spot, 0.2)], 0.05, 0.1)
            .with_correlations(&[("A", "B", 0.0)])
            .unwrap();
        let option = RainbowOption::of_many(&["A", "B"], Call, true, 100.0, later(1080)).unwrap();
        // The published values are for exercise on nine dates and now.
        let dates: Vec<Date> = (0..=9).map(|i| later(120 * i)).collect();
        let option = option.exercisable_on(&dates).unwrap();
        let found = simulate(&option, &market);
        assert!(
            (found - expected).abs() < 0.06,
            "{spot}: {found} {expected}"
        );
    }
}

#[test]
fn american_puts_match_finite_differences() {
    for strike in [36.0, 40.0] {
        for volatility in [0.2, 0.3, 0.4] {
            let market = market(&[("S", 36.0, volatility)], 0.06, 0.0);
            let option = AmericanOption::new("S", Put, strike, later(360)).unwrap();
            let expected = option.price(&market).unwrap().npv;
            let found = simulate(&option, &market);
            // QuantLib asks for a standard error of 0.02 and allows 2.34 of them.
            assert!((found - expected).abs() < 2.34 * 0.02, "{found} {expected}");
        }
    }
}

/// A spread of three prices with a negative strike.
#[test]
fn american_basket_of_three() {
    let flat = |rate| DiscountCurve::flat(today(), rate, DayCount::Actual365Fixed).unwrap();
    let mut market = Market::new(today()).with_curve("r", flat(0.1));
    for (name, spot, q, volatility) in [
        ("A", 100.0, 0.02, 0.4),
        ("B", 25.0, 0.035, 0.5),
        ("C", 90.0, 0.08, 0.25),
    ] {
        let share = Underlying::new(spot, "r")
            .unwrap()
            .with_dividend_curve(name);
        market = market
            .with_curve(name, flat(q))
            .with_underlying(name, share)
            .with_volatility(name, Volatility::flat(volatility).unwrap())
            .unwrap();
    }
    let market = market
        .with_correlations(&[("A", "B", 0.2), ("A", "C", 0.6), ("B", "C", -0.3)])
        .unwrap();
    // Nine months from 28 October 2024 have 273 days.
    let weights = [("A", 1.0), ("B", -2.0), ("C", -1.0)];
    let option = BasketOption::new(&weights, Put, -30.0, later(273)).unwrap();
    let engine = MonteCarloEngine::default();
    let value = engine
        .price(&option.exercisable_at_any_time(), &market)
        .unwrap();
    // QuantLib allows 0.01 for its grid. The exercise rule and its days take a little more.
    let limit = 0.01 + 0.03 + 3.0 * value.standard_error;
    assert!((value.npv - 15.1858).abs() < limit, "{value:?}");
}
