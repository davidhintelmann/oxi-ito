// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/europeanoption.cpp
// Copyright (C) 2003, 2007 Ferdinando Ametrano
// Copyright (C) 2003, 2007 StatPro Italia srl
// Copyright (C) 2009 Klaus Spanderen
// Other cases read their expected values from fixtures/european_options.json.

//! European options, volatility by expiry and implied volatility.
//!
//! Cases of QuantLib's suite left out, with the reason:
//!
//! - Binomial, Monte Carlo, integral and FFT engines: not part of this milestone
//! - `testFdEngines`, `testPDESchemes` and other finite differences: later in it
//! - `testImpliedVolWithDividends`: needs cash dividends, later in it
//! - `testImpliedVolContainment`: markets never change, so nothing can leak
//! - `testLocalVolatility`: local volatility is not covered
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    Date, DayCount, DiscountCurve, Error, EuropeanOption, Instrument, Market, OptionKind,
    OptionValue, OvernightIndex, Underlying, Volatility, black_price, black_volatility, price_many,
};
use proptest::prelude::*;
use serde_json::Value;

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn nodes(v: &Value) -> Vec<(Date, f64)> {
    let rows = v.as_array().unwrap().iter();
    rows.map(|n| (d(n[0].as_str().unwrap()), num(&n[1])))
        .collect()
}

fn flat(date: Date, rate: f64, day_count: DayCount) -> DiscountCurve {
    DiscountCurve::flat(date, rate, day_count).unwrap()
}

#[test]
fn prices_and_greeks_match_quantlib() {
    let file: Value =
        serde_json::from_str(include_str!("../../../fixtures/european_options.json")).unwrap();
    assert_eq!(file["quantlib_version"], "1.44.1");
    let data = &file["data"];
    let today = d(data["as_of"].as_str().unwrap());
    let (act360, act365) = (DayCount::Actual360, DayCount::Actual365Fixed);
    let cases = data["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 150);
    for case in cases {
        let growth = match case["rate"].as_f64() {
            Some(rate) => flat(today, rate, act360),
            None => DiscountCurve::from_nodes(&nodes(&data["rate_nodes"]), act365).unwrap(),
        };
        let volatility = match case["volatility"].as_f64() {
            Some(v) => Volatility::flat(v),
            None => Volatility::by_expiry(&nodes(&data["volatility_nodes"])),
        };
        let spot = num(&case["spot"]);
        let underlying = Underlying::new(spot, "USD")
            .unwrap()
            .with_dividend_yield(num(&case["dividend_yield"]))
            .unwrap();
        let mut market = Market::new(today)
            .with_curve("USD", growth)
            .with_underlying("ACME", underlying)
            .with_volatility("ACME", volatility.unwrap())
            .unwrap();
        let other = case["discount_rate"].as_f64();
        if let Some(rate) = other {
            market = market.with_curve("COLLATERAL", flat(today, rate, act360));
        }
        let expiry = d(case["expiry"].as_str().unwrap());
        for (name, kind) in [("call", Call), ("put", Put)] {
            let mut option =
                EuropeanOption::new("ACME", kind, num(&case["strike"]), expiry).unwrap();
            if other.is_some() {
                option = option.with_discount_curve("COLLATERAL");
            }
            let value = option.price(&market).unwrap();
            let expected = &case[name];
            let check = |what: &str, ours: f64, size: f64| {
                let theirs = num(&expected[what]);
                assert!(
                    (ours - theirs).abs() <= 1e-12 * size,
                    "{name} {what}: {ours} is not {theirs} in {case}"
                );
            };
            check("npv", value.npv, spot);
            check("delta", value.delta, 1.0);
            check("gamma", value.gamma, 1.0);
            check("vega", value.vega, spot);
            check("theta", value.theta, spot);
            check("dividend_rho", value.dividend_rho, 10.0 * spot);
            // QuantLib measures both curves in the discount curve's day count.
            if other.is_none() {
                check("rho", value.rho, 10.0 * spot);
            }
        }
    }
}

struct Case(OptionKind, f64, f64, f64, f64, f64, f64);

/// As in QuantLib's test: every time in ACT/360, rounded to whole days.
fn haug(case: &Case) -> (EuropeanOption, Market) {
    let &Case(kind, strike, spot, q, r, t, v) = case;
    let today = Date::new(2026, 3, 16).unwrap();
    let dc = DayCount::Actual360;
    let expiry = today.add_days((t * 360.0).round() as i32).unwrap();
    let underlying = Underlying::new(spot, "r").unwrap().with_dividend_curve("q");
    let volatility = Volatility::flat(v).unwrap().with_day_count(dc).unwrap();
    let market = Market::new(today)
        .with_curve("r", flat(today, r, dc))
        .with_curve("q", flat(today, q, dc))
        .with_underlying("S", underlying)
        .with_volatility("S", volatility)
        .unwrap();
    let option = EuropeanOption::new("S", kind, strike, expiry).unwrap();
    (option, market)
}

fn value(case: Case) -> OptionValue {
    let (option, market) = haug(&case);
    option.price(&market).unwrap()
}

/// `testValues`: E. G. Haug, "Option pricing formulas" (1998).
#[test]
fn published_values() {
    let cases = [
        (Case(Call, 65.0, 60.0, 0.00, 0.08, 0.25, 0.30), 2.1334),
        (Case(Put, 95.0, 100.0, 0.05, 0.10, 0.50, 0.20), 2.4648),
        (Case(Put, 19.0, 19.0, 0.10, 0.10, 0.75, 0.28), 1.7011),
        (Case(Call, 19.0, 19.0, 0.10, 0.10, 0.75, 0.28), 1.7011),
        (Case(Call, 1.6, 1.56, 0.08, 0.06, 0.50, 0.12), 0.0291),
        (Case(Put, 70.0, 75.0, 0.05, 0.10, 0.50, 0.35), 4.0870),
        (Case(Call, 40.0, 42.0, 0.08, 0.04, 0.75, 0.35), 5.0975),
    ];
    for (case, expected) in cases {
        assert!((value(case).npv - expected).abs() <= 1e-4, "{expected}");
    }
    // Strike 100, all rates 10%: call and put for spots of 90, 100 and 110.
    let table = [
        (
            0.1,
            0.15,
            [0.0205, 1.8734, 9.9413],
            [9.9210, 1.8734, 0.0408],
        ),
        (
            0.1,
            0.25,
            [0.3150, 3.1217, 10.3556],
            [10.2155, 3.1217, 0.4551],
        ),
        (
            0.1,
            0.35,
            [0.9474, 4.3693, 11.1381],
            [10.8479, 4.3693, 1.2376],
        ),
        (
            0.5,
            0.15,
            [0.8069, 4.0232, 10.5769],
            [10.3192, 4.0232, 1.0646],
        ),
        (
            0.5,
            0.25,
            [2.7026, 6.6997, 12.7857],
            [12.2149, 6.6997, 3.2734],
        ),
        (
            0.5,
            0.35,
            [4.9329, 9.3679, 15.3086],
            [14.4452, 9.3679, 5.7963],
        ),
    ];
    for (t, v, calls, puts) in table {
        for (i, spot) in [90.0, 100.0, 110.0].into_iter().enumerate() {
            for (kind, expected) in [(Call, calls[i]), (Put, puts[i])] {
                let npv = value(Case(kind, 100.0, spot, 0.1, 0.1, t, v)).npv;
                assert!((npv - expected).abs() <= 1e-4, "{expected}");
            }
        }
    }
}

/// `testGreekValues`, from the same book.
#[test]
fn published_greeks() {
    let near = |ours: f64, expected: f64| {
        assert!((ours - expected).abs() <= 1e-4, "{ours} is not {expected}");
    };
    near(
        value(Case(Call, 100.0, 105.0, 0.1, 0.1, 0.5, 0.36)).delta,
        0.5946,
    );
    let put = value(Case(Put, 100.0, 105.0, 0.1, 0.1, 0.5, 0.36));
    near(put.delta, -0.3566);
    near(put.delta * 105.0 / put.npv, -4.8775);
    for kind in [Call, Put] {
        let option = value(Case(kind, 60.0, 55.0, 0.0, 0.1, 0.75, 0.3));
        near(option.gamma, 0.0278);
        near(option.vega, 18.9358);
    }
    let theta = value(Case(Put, 405.0, 430.0, 0.05, 0.07, 1.0 / 12.0, 0.2)).theta;
    near(theta, -31.1924);
    near(theta / 365.0, -0.0855);
    near(
        value(Case(Call, 75.0, 72.0, 0.0, 0.09, 1.0, 0.19)).rho,
        38.7325,
    );
    near(
        value(Case(Put, 490.0, 500.0, 0.05, 0.08, 0.25, 0.15)).dividend_rho,
        42.2254,
    );
}

fn kinds() -> impl Strategy<Value = OptionKind> {
    prop_oneof![Just(Call), Just(Put)]
}

proptest! {
    /// `testGreeks`, on random cases, with two curves in different day counts.
    #[test]
    fn greeks_match_differences(
        kind in kinds(), strike in 60.0f64..160.0, q in -0.02f64..0.06, r in -0.02f64..0.08,
        c in -0.02f64..0.08, days in 30i32..2000, v in 0.08f64..0.8,
    ) {
        let today = Date::new(2026, 3, 16).unwrap();
        let price = |ds: f64, dv: f64, dr: f64, dq: f64| {
            let underlying = Underlying::new(100.0 + ds, "USD").unwrap();
            let market = Market::new(today)
                .with_curve("USD", flat(today, r + dr, DayCount::Actual365Fixed))
                .with_curve("COLLATERAL", flat(today, c + dr, DayCount::Actual360))
                .with_underlying("S", underlying.with_dividend_yield(q + dq).unwrap())
                .with_volatility("S", Volatility::flat(v + dv).unwrap()).unwrap();
            let expiry = today.add_days(days).unwrap();
            let option = EuropeanOption::new("S", kind, strike, expiry).unwrap()
                .with_quantity(-3.0).unwrap().with_discount_curve("COLLATERAL");
            option.price(&market).unwrap()
        };
        let base = price(0.0, 0.0, 0.0, 0.0);
        let close = |ours: f64, up: f64, down: f64, h: f64| {
            let difference = (up - down) / (2.0 * h);
            (ours - difference).abs() < 1e-6 * (1.0 + difference.abs())
        };
        let (up, down) = (price(1e-3, 0.0, 0.0, 0.0), price(-1e-3, 0.0, 0.0, 0.0));
        prop_assert!(close(base.delta, up.npv, down.npv, 1e-3));
        prop_assert!(close(base.gamma, up.delta, down.delta, 1e-3));
        let h = 1e-5;
        prop_assert!(close(base.vega, price(0.0, h, 0.0, 0.0).npv, price(0.0, -h, 0.0, 0.0).npv, h));
        prop_assert!(close(base.rho, price(0.0, 0.0, h, 0.0).npv, price(0.0, 0.0, -h, 0.0).npv, h));
        prop_assert!(
            close(base.dividend_rho, price(0.0, 0.0, 0.0, h).npv, price(0.0, 0.0, 0.0, -h).npv, h));
    }

    #[test]
    fn prices_stay_within_bounds(
        kind in kinds(), forward in 1e-3f64..1e4, ratio in -6.0f64..6.0, v in 0.0f64..5.0,
        years in 0.0f64..30.0,
    ) {
        let strike = forward * ratio.exp();
        let price = |kind| black_price(kind, forward, strike, v, years, 0.9).unwrap();
        let (value, intrinsic, most) = match kind {
            Call => (price(Call), forward - strike, forward),
            Put => (price(Put), strike - forward, strike),
        };
        prop_assert!(value >= 0.9 * intrinsic.max(0.0) && value <= 0.9 * most * (1.0 + 1e-15));
        let parity = price(Call) - price(Put) - 0.9 * (forward - strike);
        prop_assert!(parity.abs() <= 1e-15 * (forward + strike));
    }

    /// Volatility comes back as accurately as the price can hold it.
    #[test]
    fn implied_volatility_inverts_the_price(
        kind in kinds(), ratio in -3.0f64..3.0, v in 0.001f64..4.0, years in 0.002f64..30.0,
    ) {
        let (forward, discount) = (100.0, 0.95);
        let strike = forward * ratio.exp();
        let price = black_price(kind, forward, strike, v, years, discount).unwrap();
        let sign = if kind == Call { 1.0 } else { -1.0 };
        let intrinsic = (sign * (forward - strike)).max(0.0);
        let most = intrinsic + forward.min(strike);
        let paid = price / discount;
        // Skip prices with no digits of time value left.
        if paid <= intrinsic * (1.0 + 1e-13) || paid >= most * (1.0 - 1e-13) || paid < 1e-300 {
            return Ok(());
        }
        let found = black_volatility(kind, price, forward, strike, years, discount).unwrap();
        let s = v * years.sqrt();
        let d1 = -ratio / s + 0.5 * s;
        let vega = forward * (-0.5 * d1 * d1).exp() * (years / (2.0 * std::f64::consts::PI)).sqrt();
        // The last digit of the price, seen through its slope, and rounding of the solver.
        let allowed = 1e-15 * (paid + intrinsic) / vega + 1e-13 * v;
        prop_assert!((found - v).abs() <= 8.0 * allowed, "{} is not {v}", found);
    }
}

/// `testImpliedVol`: through the option, on its own market.
#[test]
fn implied_volatility_of_an_option() {
    for kind in [Call, Put] {
        for strike in [90.0, 99.5, 100.0, 100.5, 110.0] {
            for (t, v) in [(1.0, 0.01), (0.1, 0.2), (1.0, 0.3), (2.0, 0.7), (1.0, 0.9)] {
                let (option, market) = haug(&Case(kind, strike, 100.0, 0.05, 0.01, t, v));
                let price = option.price(&market).unwrap();
                if price.vega < 1e-3 {
                    continue;
                }
                let found = option.implied_volatility(&market, price.npv).unwrap();
                assert!((found - v).abs() < 1e-10, "{found} is not {v}");
            }
        }
    }
}

#[test]
fn impossible_prices_are_errors() {
    let implied = |kind, price| black_volatility(kind, price, 100.0, 90.0, 1.0, 0.95);
    let below = implied(Call, 9.4).unwrap_err();
    assert_eq!(
        below,
        Error::ImpossiblePrice("price 9.4 is below the intrinsic value 9.5".into())
    );
    assert!(matches!(
        implied(Call, 95.0),
        Err(Error::ImpossiblePrice(_))
    ));
    assert!(matches!(implied(Put, 85.5), Err(Error::ImpossiblePrice(_))));
    assert!(matches!(
        implied(Put, f64::NAN),
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(implied(Call, 9.5), Ok(0.0));
    assert_eq!(implied(Put, 0.0), Ok(0.0));
    // The smallest and largest prices that still have a volatility.
    // Tiny prices are the difference of two nearly equal probabilities.
    for (price, tolerance) in [(1e-300, 1e-8), (1e-30, 1e-10), (85.4999, 1e-14)] {
        let v = implied(Put, price).unwrap();
        let back = black_price(Put, 100.0, 90.0, v, 1.0, 0.95).unwrap();
        assert!(
            (back / price - 1.0).abs() < tolerance,
            "{price:e} came back as {back:e}"
        );
    }
    assert!(black_price(Call, -1.0, 90.0, 0.2, 1.0, 1.0).is_err());
    assert!(black_price(Call, 100.0, 90.0, -0.2, 1.0, 1.0).is_err());
    assert_eq!(black_price(Call, 100.0, 0.0, 0.2, 1.0, 0.5), Ok(50.0));
}

/// Sensitivities to the quotes of the growth, dividend and discount curves.
#[test]
fn quote_sensitivities_match_differences() {
    let today = d("2026-03-16");
    let volatility = [(d("2026-12-18"), 0.12), (d("2030-03-18"), 0.10)];
    let market = Market::new(today)
        .with_ois_curve(
            OvernightIndex::Sofr,
            &[("1Y", 0.036), ("3Y", 0.035), ("5Y", 0.0358)],
        )
        .unwrap()
        .with_ois_curve(
            OvernightIndex::Estr,
            &[("6M", 0.0195), ("2Y", 0.0205), ("5Y", 0.0229)],
        )
        .unwrap()
        .with_ois_curve(OvernightIndex::Sonia, &[("1Y", 0.037), ("5Y", 0.0375)])
        .unwrap()
        .with_volatility("EURUSD", Volatility::by_expiry(&volatility).unwrap())
        .unwrap();
    let currency = Underlying::new(1.17, "SOFR")
        .unwrap()
        .with_dividend_curve("ESTR");
    let share = Underlying::new(1.17, "SOFR")
        .unwrap()
        .with_dividend_yield(0.01)
        .unwrap();
    for underlying in [currency, share] {
        let market = market.with_underlying("EURUSD", underlying);
        for kind in [Call, Put] {
            let option = EuropeanOption::new("EURUSD", kind, 1.2, d("2028-09-15")).unwrap();
            let option = option.with_quantity(1e6).unwrap();
            for option in [option.clone(), option.with_discount_curve("SONIA")] {
                let mut total = 0.0;
                for curve in ["SOFR", "ESTR", "SONIA"] {
                    let slopes = option.quote_sensitivities(&market, curve).unwrap();
                    let quotes = market.quotes(curve).unwrap();
                    assert_eq!(slopes.len(), quotes.len());
                    let size = slopes.iter().fold(1.0f64, |m, s| m.max(s.abs()));
                    for ((label, quote), slope) in quotes.iter().zip(&slopes) {
                        let npv = |h: f64| {
                            let moved = market.with_quote(curve, label, quote + h).unwrap();
                            option.npv(&moved).unwrap()
                        };
                        let difference = (npv(1e-5) - npv(-1e-5)) / 2e-5;
                        assert!((slope - difference).abs() < 1e-6 * size, "{curve} {label}");
                    }
                    total += size;
                }
                assert!(total > 1e5);
            }
        }
    }
    let missing = EuropeanOption::new("EURUSD", Call, 1.2, d("2027-03-15")).unwrap();
    assert!(matches!(
        missing.quote_sensitivities(&market, "SOFR"),
        Err(Error::MissingUnderlying(_))
    ));
}

#[test]
fn expiry_day_is_worth_the_intrinsic_value() {
    let today = d("2026-06-19");
    let market = Market::new(today)
        .with_curve("USD", flat(today, 0.04, DayCount::Actual360))
        .with_underlying("ACME", Underlying::new(100.0, "USD").unwrap())
        .with_volatility("ACME", Volatility::flat(0.3).unwrap())
        .unwrap();
    let option = |kind, strike, expiry| EuropeanOption::new("ACME", kind, strike, d(expiry));
    let value = |kind, strike, expiry| option(kind, strike, expiry).unwrap().price(&market);
    let call = value(Call, 90.0, "2026-06-19").unwrap();
    assert_eq!((call.npv, call.delta, call.gamma), (10.0, 1.0, 0.0));
    assert_eq!((call.vega, call.theta), (0.0, 0.0));
    let put = value(Put, 90.0, "2026-06-19").unwrap();
    assert_eq!((put.npv, put.delta), (0.0, 0.0));
    assert_eq!(value(Call, 100.0, "2026-06-19").unwrap().delta, 0.5);
    assert_eq!(
        value(Call, 90.0, "2026-06-18").unwrap(),
        OptionValue::default()
    );
    let expired = option(Call, 90.0, "2026-06-19").unwrap();
    assert!(matches!(
        expired.implied_volatility(&market, 10.0),
        Err(Error::OutOfRange(_))
    ));
}

#[test]
fn zero_volatility_gives_the_discounted_forward() {
    let (option, market) = haug(&Case(Call, 100.0, 100.0, 0.0, 0.05, 1.0, 0.0));
    let value = option.price(&market).unwrap();
    assert!((value.npv - 100.0 * (1.0 - (-0.05f64).exp())).abs() < 1e-13);
    assert_eq!((value.delta, value.gamma, value.vega), (1.0, 0.0, 0.0));
    assert!(value.theta.is_finite());
}

#[test]
fn volatility_by_expiry() {
    let today = d("2026-03-16");
    let points = [(d("2026-06-19"), 0.3), (d("2027-03-19"), 0.25)];
    let term = Volatility::by_expiry(&points).unwrap();
    let market = Market::new(today)
        .with_volatility("X", term.clone())
        .unwrap();
    let at = |date: &str| market.volatility("X", d(date), None);
    for (date, expected) in [
        ("2026-04-01", 0.3),
        ("2026-06-19", 0.3),
        ("2027-03-19", 0.25),
    ] {
        assert_eq!(at(date), Ok(expected));
    }
    let years = |date: &str| DayCount::Actual365Fixed.year_fraction(today, d(date));
    let variance = |date: &str| at(date).unwrap().powi(2) * years(date);
    let (first, middle, last) = ("2026-06-19", "2026-11-03", "2027-03-19");
    let share = (years(middle) - years(first)) / (years(last) - years(first));
    let expected = variance(first) + share * (variance(last) - variance(first));
    assert!((variance(middle) - expected).abs() < 1e-15);
    assert!(matches!(at("2027-03-20"), Err(Error::OutOfRange(_))));
    assert!(matches!(at("2026-03-13"), Err(Error::OutOfRange(_))));
    let further = market
        .with_volatility("X", term.with_extrapolation())
        .unwrap();
    assert_eq!(further.volatility("X", d("2030-01-02"), None), Ok(0.25));

    let falling = Volatility::by_expiry(&[(d("2026-06-19"), 0.5), (d("2026-07-17"), 0.3)]);
    let refused = market.with_volatility("X", falling.unwrap()).unwrap_err();
    assert!(refused.to_string().contains("arbitrage"), "{refused}");
    let past = Volatility::by_expiry(&[(today, 0.5)]).unwrap();
    assert!(market.with_volatility("X", past).is_err());
    assert!(Volatility::by_expiry(&[]).is_err());
    assert!(Volatility::by_expiry(&[points[1], points[0]]).is_err());
    assert!(Volatility::flat(-0.1).is_err());
    assert!(
        Volatility::flat(0.1)
            .unwrap()
            .with_day_count(DayCount::ActualActualIsma)
            .is_err()
    );
}

#[test]
fn missing_data_is_named() {
    let today = d("2026-03-16");
    let option = EuropeanOption::new("ACME", Call, 100.0, d("2027-03-19")).unwrap();
    let market = Market::new(today);
    let error = option.price(&market).unwrap_err();
    assert_eq!(
        (error.clone(), error.code()),
        (Error::MissingUnderlying("ACME".into()), 8)
    );
    let market = market.with_underlying("ACME", Underlying::new(100.0, "USD").unwrap());
    assert_eq!(
        option.price(&market),
        Err(Error::MissingCurve("USD".into()))
    );
    let market = market.with_curve("USD", flat(today, 0.04, DayCount::Actual360));
    let error = option.price(&market).unwrap_err();
    assert_eq!(
        (error.clone(), error.code()),
        (Error::MissingVolatility("ACME".into()), 9)
    );
    assert!(Underlying::new(0.0, "USD").is_err());
    assert!(market.with_spot("ACME", -1.0).is_err());
    assert!(market.with_spot("OTHER", 1.0).is_err());
    assert!(EuropeanOption::new("ACME", Put, 0.0, today).is_err());
}

#[test]
fn options_join_a_mixed_book() {
    let (option, market) = haug(&Case(Call, 100.0, 105.0, 0.1, 0.1, 0.5, 0.36));
    let bond = oxi_ito::Bond::zero_coupon(d("2027-03-16")).with_discount_curve("r");
    let book: [&dyn Instrument; 2] = [&option, &bond];
    let values = price_many(&book, &market).unwrap();
    assert_eq!(values[0], option.price(&market).unwrap().npv);
    // Moving a spot leaves the first market as it was.
    let moved = market.with_spot("S", 106.0).unwrap();
    assert!(option.npv(&moved).unwrap() > values[0]);
    assert_eq!(option.npv(&market).unwrap(), values[0]);
    assert_eq!(market.underlying_names().collect::<Vec<_>>(), ["S"]);
}
