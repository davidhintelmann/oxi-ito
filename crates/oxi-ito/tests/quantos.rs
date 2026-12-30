// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/quantooption.cpp
// Copyright (C) 2004 Ferdinando Ametrano
// Copyright (C) 2004, 2007 StatPro Italia srl
// Copyright (C) 2008 Paul Farrington
// Copyright (C) 2014 Thema Consulting SA
// Copyright (C) 2019 Klaus Spanderen
// Other cases read their expected values from fixtures/several_underlyings.json.

//! Options paid in another currency at a fixed rate.
//!
//! Cases of QuantLib's suite left out, with the reason:
//!
//! - `testForwardValues`, `testForwardGreeks`, `testForwardPerformanceValues`: options
//!   whose strike is set later are not covered
//! - `testFDMQuantoHelper`: part of QuantLib's implementation without a public counterpart
#![allow(clippy::unwrap_used, clippy::approx_constant)]

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    AmericanOption, Barrier, BarrierOption, Currency, Date, DayCount, DiscountCurve, Error,
    EuropeanOption, FiniteDifferenceEngine, Instrument, Knock, Market, OptionKind, OptionValue,
    OvernightIndex, QuantoRisk, Underlying, Volatility, price_many,
};
use serde_json::Value;

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn assert_near(a: f64, b: f64, limit: f64, what: &str) {
    assert!((a - b).abs() <= limit, "{what}: {a} is not {b}");
}

/// A share in dollars and options on it that pay yen.
#[derive(Debug, Clone, Copy)]
struct Case {
    today: Date,
    day_count: DayCount,
    spot: f64,
    dividend: f64,
    /// Rate of the currency in which the option is paid.
    payout_rate: f64,
    /// Rate of the currency of the share.
    rate: f64,
    volatility: f64,
    fx_volatility: f64,
    correlation: f64,
}

impl Case {
    fn market(&self) -> Market {
        let flat = |rate| DiscountCurve::flat(self.today, rate, self.day_count).unwrap();
        let level = |x| {
            let level = Volatility::flat(x).unwrap();
            level.with_day_count(self.day_count).unwrap()
        };
        let pair = "USDJPY".parse().unwrap();
        Market::new(self.today)
            .with_curve("USD", flat(self.rate))
            .with_curve("JPY", flat(self.payout_rate))
            .with_curve("dividends", flat(self.dividend))
            .with_underlying(
                "S",
                Underlying::new(self.spot, "USD")
                    .unwrap()
                    .with_dividend_curve("dividends"),
            )
            .with_underlying("USDJPY", Underlying::fx(pair, 150.0, "USD", "JPY").unwrap())
            .with_volatility("S", level(self.volatility))
            .unwrap()
            .with_volatility("USDJPY", level(self.fx_volatility))
            .unwrap()
            .with_correlation("S", "USDJPY", self.correlation)
            .unwrap()
    }

    fn days(&self, years: f64) -> Date {
        self.today.add_days((years * 360.0).round() as i32).unwrap()
    }
}

/// Years of 360 days from today.
#[allow(clippy::too_many_arguments)]
fn case(
    spot: f64,
    dividend: f64,
    payout_rate: f64,
    volatility: f64,
    rate: f64,
    fx_volatility: f64,
    correlation: f64,
) -> Case {
    Case {
        today: d("2019-04-21"),
        day_count: DayCount::Actual360,
        spot,
        dividend,
        payout_rate,
        rate,
        volatility,
        fx_volatility,
        correlation,
    }
}

fn european(kind: OptionKind, strike: f64, expiry: Date) -> EuropeanOption {
    EuropeanOption::new("S", kind, strike, expiry)
        .unwrap()
        .paid_in(Currency::Jpy, "USDJPY", 1.0)
        .unwrap()
}

#[test]
fn published_values() {
    let case = case(100.0, 0.04, 0.08, 0.2, 0.05, 0.1, 0.3);
    let (market, expiry) = (case.market(), case.days(0.5));
    for (kind, expected) in [(Call, 5.3280 / 1.5), (Put, 8.1636)] {
        let npv = european(kind, 105.0, expiry).npv(&market).unwrap();
        assert_near(npv, expected, 1e-4, "npv");
    }
    // Haug's example has a fixed rate of 1.5.
    let call = EuropeanOption::new("S", Call, 105.0, expiry).unwrap();
    let call = call.paid_in(Currency::Jpy, "USDJPY", 1.5).unwrap();
    assert_near(call.npv(&market).unwrap(), 5.3280, 1.5e-4, "npv");
}

#[test]
fn barrier_values() {
    let case = case(100.0, 0.04, 0.0212, 0.25, 0.05, 0.2, 0.3);
    let market = case.market();
    for (knock, rebate, kind, expected) in [
        (Knock::Out, 3.0, Call, 8.247),
        (Knock::Out, 3.0, Put, 2.274),
        (Knock::In, 0.0, Put, 2.85),
    ] {
        let barrier = Barrier::below(95.0).unwrap();
        let option = BarrierOption::new("S", kind, 90.0, case.days(0.5), knock, barrier)
            .unwrap()
            .with_rebate(rebate)
            .unwrap()
            .paid_in(Currency::Jpy, "USDJPY", 1.0)
            .unwrap();
        assert_near(option.npv(&market).unwrap(), expected, 0.5, "npv");
    }
}

#[test]
fn double_barrier_values() {
    for (knock, low, high, kind, strike, years, volatility, expected) in [
        (Knock::Out, 50.0, 150.0, Call, 100.0, 0.25, 0.15, 3.4623),
        (Knock::Out, 90.0, 110.0, Call, 100.0, 0.5, 0.15, 0.5236),
        (Knock::Out, 90.0, 110.0, Put, 100.0, 0.25, 0.15, 1.1320),
        (Knock::In, 80.0, 120.0, Call, 102.0, 0.25, 0.25, 2.6313),
        (Knock::In, 80.0, 120.0, Call, 102.0, 0.5, 0.15, 1.9305),
    ] {
        let case = case(100.0, 0.0, 0.1, volatility, 0.05, 0.2, 0.3);
        let barrier = Barrier::outside(low, high).unwrap();
        let option = BarrierOption::new("S", kind, strike, case.days(years), knock, barrier)
            .unwrap()
            .paid_in(Currency::Jpy, "USDJPY", 1.0)
            .unwrap();
        assert_near(option.npv(&case.market()).unwrap(), expected, 1e-4, "npv");
    }
}

#[test]
fn finite_differences_match_the_closed_form() {
    for (kind, strike, dividend, years, volatility, fx_volatility, correlation) in [
        (Call, 105.0, 0.04, 0.5, 0.2, 0.1, 0.3),
        (Call, 100.0, 0.16, 0.25, 0.15, 0.2, -0.3),
        (Put, 105.0, 0.04, 0.5, 0.2, 0.1, 0.3),
        // QuantLib has a strike of zero here.
        (Call, 1.0, 0.04, 0.3, 0.3, 0.1, 0.75),
    ] {
        let case = case(
            100.0,
            dividend,
            0.08,
            volatility,
            0.05,
            fx_volatility,
            correlation,
        );
        let market = case.market();
        let option = european(kind, strike, case.days(years));
        let exact = option.price(&market).unwrap();
        let grid = option.with_finite_differences(FiniteDifferenceEngine::default());
        let found = grid.price(&market).unwrap();
        assert_near(found.npv, exact.npv, 2e-4, "npv");
        assert_near(found.delta, exact.delta, 1e-4, "delta");
        assert_near(found.gamma, exact.gamma, 1e-4, "gamma");
        assert_near(found.theta, exact.theta, 5e-3, "theta");
        assert_near(found.vega, exact.vega, 5e-3, "vega");
        assert_near(found.rho, exact.rho, 5e-3, "rho");
        assert_near(found.dividend_rho, exact.dividend_rho, 5e-3, "dividend rho");
    }
}

#[test]
fn american_option_with_a_cash_dividend() {
    let case = Case {
        day_count: DayCount::Actual365Fixed,
        ..case(100.0, 0.03, 0.025, 0.3, 0.075, 0.15, -0.75)
    };
    let market = case.market();
    let share = market.underlying("S").unwrap().clone();
    let share = share.with_cash_dividends(&[(d("2019-10-21"), 8.0)]);
    let market = market.with_underlying("S", share.unwrap());
    let option = AmericanOption::new("S", Call, 105.0, d("2020-01-21"))
        .unwrap()
        .paid_in(Currency::Jpy, "USDJPY", 1.0)
        .unwrap();
    // QuantLib's value has an error of its own, from a grid of 100 by 400.
    assert_near(option.npv(&market).unwrap(), 8.90611734, 1.5e-3, "npv");
}

#[test]
fn values_match_quantlib() {
    let text = include_str!("../../../fixtures/several_underlyings.json");
    let file: Value = serde_json::from_str(text).unwrap();
    let mut largest = [0.0f64; 3];
    for x in file["data"]["quantos"].as_array().unwrap() {
        let case = Case {
            today: d("2026-03-16"),
            day_count: DayCount::Actual365Fixed,
            spot: 100.0,
            dividend: num(&x["dividend_yield"]),
            payout_rate: num(&x["payout_rate"]),
            rate: num(&x["rate"]),
            volatility: num(&x["volatility"]),
            fx_volatility: num(&x["fx_volatility"]),
            correlation: num(&x["correlation"]),
        };
        let market = case.market();
        let kind: OptionKind = x["kind"].as_str().unwrap().parse().unwrap();
        let (strike, expiry) = (num(&x["strike"]), d(x["expiry"].as_str().unwrap()));
        let option = european(kind, strike, expiry);
        let value = option.price(&market).unwrap();
        let risk = option.quanto_risk(&market).unwrap();
        for (name, found) in [
            ("npv", value.npv),
            ("delta", value.delta),
            ("gamma", value.gamma),
            ("vega", value.vega),
            ("fx_vega", risk.fx_vega),
            ("correlation", risk.correlation),
            ("rho", value.rho),
            ("dividend_rho", value.dividend_rho),
        ] {
            let expected = num(&x["european"][name]);
            assert_near(found, expected, 1e-11 * expected.abs().max(1.0), name);
        }
        let american = AmericanOption::new("S", kind, strike, expiry).unwrap();
        let american = american.paid_in(Currency::Jpy, "USDJPY", 1.0).unwrap();
        let error = (american.npv(&market).unwrap() - num(&x["american"])).abs();
        largest[0] = largest[0].max(error);
        for (i, name, barrier) in [
            (1, "above_80", Barrier::below(80.0)),
            (2, "below_130", Barrier::above(130.0)),
        ] {
            let option =
                BarrierOption::new("S", kind, strike, expiry, Knock::Out, barrier.unwrap())
                    .unwrap()
                    .with_rebate(1.5)
                    .unwrap()
                    .paid_in(Currency::Jpy, "USDJPY", 1.0)
                    .unwrap();
            let error = (option.npv(&market).unwrap() - num(&x[name])).abs();
            largest[i] = largest[i].max(error);
        }
    }
    println!(
        "american {:.1e}, barriers {:.1e} {:.1e}",
        largest[0], largest[1], largest[2]
    );
    assert!(largest[0] < 1e-6, "{largest:?}");
    assert!(largest[1] < 1e-11 && largest[2] < 1e-11, "{largest:?}");
}

/// Everything quoted: two curves, smiles for both, and dividends in cash if asked for.
fn rich_market(today: Date, cash: bool) -> Market {
    let expiries = [d("2026-06-19"), d("2027-06-18")];
    let smile = |center: f64, level: f64| {
        let one = |v: f64| {
            let skew = [(0.6, 0.05), (1.0, 0.0), (1.5, -0.02)];
            skew.map(|(k, s)| (k * center, v + s * level * 4.0))
                .to_vec()
        };
        Volatility::by_strike(&[(expiries[0], one(level * 1.05)), (expiries[1], one(level))])
            .unwrap()
    };
    let share = Underlying::new(100.0, "SOFR").unwrap();
    let share = if cash {
        share.with_cash_dividends(&[(d("2026-08-14"), 2.0)])
    } else {
        share.with_dividend_yield(0.01)
    };
    let pair = "EURUSD".parse().unwrap();
    Market::new(today)
        .with_ois_curve(OvernightIndex::Sofr, &[("6M", 0.036), ("2Y", 0.038)])
        .unwrap()
        .with_ois_curve(OvernightIndex::Estr, &[("6M", 0.02), ("2Y", 0.023)])
        .unwrap()
        .with_underlying("S", share.unwrap())
        .with_volatility("S", smile(100.0, 0.25))
        .unwrap()
        .with_underlying(
            "EURUSD",
            Underlying::fx(pair, 1.17, "ESTR", "SOFR").unwrap(),
        )
        .with_volatility("EURUSD", smile(1.17, 0.08))
        .unwrap()
        .with_correlation("S", "EURUSD", 0.4)
        .unwrap()
}

type On<T> = Box<dyn Fn(&Market) -> T>;

/// How an option is priced, and what it does with the exchange rate.
struct Item {
    name: &'static str,
    price: On<OptionValue>,
    risk: On<QuantoRisk>,
    option: Box<dyn Instrument>,
    volatilities: On<Vec<f64>>,
    strike: f64,
}

fn book(expiry: Date) -> Vec<Item> {
    macro_rules! item {
        ($name:literal, $strike:expr, $option:expr) => {{
            let option = $option
                .paid_in(Currency::Eur, "EURUSD", 0.9)
                .unwrap()
                .with_quantity(-2.0)
                .unwrap();
            let (a, b, c) = (option.clone(), option.clone(), option.clone());
            Item {
                name: $name,
                price: Box::new(move |m| a.price(m).unwrap()),
                risk: Box::new(move |m| b.quanto_risk(m).unwrap()),
                volatilities: Box::new(move |m| c.volatility_sensitivities(m).unwrap()),
                option: Box::new(option),
                strike: $strike,
            }
        }};
    }
    let grid = FiniteDifferenceEngine::default();
    let european = EuropeanOption::new("S", Call, 95.0, expiry).unwrap();
    let barrier = Barrier::below(80.0).unwrap();
    let barrier = BarrierOption::new("S", Put, 105.0, expiry, Knock::Out, barrier).unwrap();
    let barrier = barrier.with_rebate(1.0).unwrap();
    vec![
        item!("european", 95.0, european.clone()),
        item!(
            "european grid",
            95.0,
            european.with_finite_differences(grid)
        ),
        item!(
            "american",
            105.0,
            AmericanOption::new("S", Put, 105.0, expiry).unwrap()
        ),
        item!("barrier", 105.0, barrier.clone()),
        item!("barrier grid", 105.0, barrier.with_finite_differences(grid)),
    ]
}

#[test]
fn risks_match_differences() {
    let (today, expiry) = (d("2026-03-16"), d("2027-03-16"));
    for cash in [false, true] {
        let market = rich_market(today, cash);
        for item in book(expiry) {
            // Values on a grid are smooth only up to its error.
            let limit = if item.name == "european" { 1.0 } else { 20.0 };
            let what = |x: &str| format!("{} {x} cash {cash}", item.name);
            let (value, risk) = ((item.price)(&market), (item.risk)(&market));
            assert_eq!(value.npv, item.option.npv(&market).unwrap());
            let at = |m: Market| (item.price)(&m).npv;

            let moved = |h: f64| at(market.with_spot("S", 100.0 + h).unwrap());
            assert_near(
                value.delta,
                (moved(0.1) - moved(-0.1)) / 0.2,
                1e-5 * limit,
                &what("delta"),
            );

            let moved = |h: f64| at(market.with_correlation("S", "EURUSD", 0.4 + h).unwrap());
            let slope = (moved(1e-3) - moved(-1e-3)) / 2e-3;
            assert_near(risk.correlation, slope, 1e-4 * limit, &what("correlation"));

            for (name, vega) in [("EURUSD", risk.fx_vega), ("S", value.vega)] {
                let quotes = market.volatility_surface(name).unwrap().quotes();
                let strike = (name == "S").then_some(item.strike);
                let shifted = |h: f64| {
                    let moved: Vec<f64> = quotes.iter().map(|q| q.1 + h).collect();
                    let market = market.with_volatility_quotes(name, &moved).unwrap();
                    let found = market.volatility(name, expiry, strike).unwrap();
                    ((item.price)(&market).npv, found)
                };
                let (up, down) = (shifted(1e-3), shifted(-1e-3));
                let slope = (up.0 - down.0) / (up.1 - down.1);
                assert_near(vega, slope, 1e-3 * limit, &what(name));
            }

            let slopes = (item.volatilities)(&market);
            let quotes = market.volatility_surface("S").unwrap().quotes();
            for ((label, quote), slope) in quotes.iter().zip(&slopes) {
                let at = |h: f64| at(market.with_volatility_quote("S", label, quote + h).unwrap());
                let expected = (at(1e-3) - at(-1e-3)) / 2e-3;
                assert_near(*slope, expected, 1e-3 * limit, &what(label));
            }
            for curve in ["SOFR", "ESTR"] {
                let quotes = market.quotes(curve).unwrap();
                let slopes = item.option.quote_sensitivities(&market, curve).unwrap();
                for ((label, quote), slope) in quotes.iter().zip(&slopes) {
                    let at = |h: f64| at(market.with_quote(curve, label, quote + h).unwrap());
                    let expected = (at(1e-4) - at(-1e-4)) / 2e-4;
                    assert_near(
                        *slope,
                        expected,
                        2e-3 * limit,
                        &what(&format!("{curve} {label}")),
                    );
                }
            }
        }
    }
}

#[test]
fn theta_matches_differences() {
    let expiry = d("2027-03-16");
    let at = |days: i32| Case {
        today: d("2026-03-16").add_days(days).unwrap(),
        day_count: DayCount::Actual365Fixed,
        ..case(100.0, 0.01, 0.02, 0.25, 0.05, 0.12, -0.5)
    };
    let grid = FiniteDifferenceEngine::default();
    let option = european(Call, 95.0, expiry);
    let american = AmericanOption::new("S", Put, 105.0, expiry).unwrap();
    let american = american.paid_in(Currency::Jpy, "USDJPY", 1.0).unwrap();
    let barrier = Barrier::above(130.0).unwrap();
    let barrier = BarrierOption::new("S", Call, 95.0, expiry, Knock::Out, barrier).unwrap();
    let barrier = barrier.paid_in(Currency::Jpy, "USDJPY", 1.0).unwrap();
    let items: [(&str, On<OptionValue>); 4] = [
        (
            "european",
            Box::new({
                let option = option.clone();
                move |m: &Market| option.price(m).unwrap()
            }),
        ),
        (
            "grid",
            Box::new(move |m: &Market| {
                option
                    .clone()
                    .with_finite_differences(grid)
                    .price(m)
                    .unwrap()
            }),
        ),
        (
            "american",
            Box::new(move |m: &Market| american.price(m).unwrap()),
        ),
        (
            "barrier",
            Box::new(move |m: &Market| barrier.price(m).unwrap()),
        ),
    ];
    for (name, price) in items {
        let slope = (price(&at(1).market()).npv - price(&at(-1).market()).npv) * 365.0 / 2.0;
        assert_near(price(&at(0).market()).theta, slope, 2e-2, name);
    }
}

#[test]
fn the_sign_follows_from_the_pair() {
    // The same exchange rate, quoted both ways.
    let today = d("2026-03-16");
    let flat = |rate| DiscountCurve::flat(today, rate, DayCount::Actual365Fixed).unwrap();
    let level = |x| Volatility::flat(x).unwrap();
    let share = Underlying::new(100.0, "CAD").unwrap();
    let market = Market::new(today)
        .with_curve("USD", flat(0.04))
        .with_curve("CAD", flat(0.025))
        .with_underlying("S", share)
        .with_volatility("S", level(0.2))
        .unwrap();
    let npv = |pair: &str, spot: f64, base: &str, quote: &str, correlation: f64| {
        let rate = Underlying::fx(pair.parse().unwrap(), spot, base, quote).unwrap();
        let market = market
            .with_underlying("rate", rate)
            .with_volatility("rate", level(0.07))
            .unwrap()
            .with_correlation("S", "rate", correlation)
            .unwrap();
        let option = EuropeanOption::new("S", Call, 100.0, d("2027-03-16")).unwrap();
        let option = option.paid_in(Currency::Usd, "rate", 1.0).unwrap();
        option.npv(&market).unwrap()
    };
    // Paid in the base currency, whose price in Canadian dollars rises with the share.
    // The Canadian dollar then falls when the share rises, which helps.
    let up = npv("USDCAD", 1.36, "USD", "CAD", 0.5);
    let none = npv("USDCAD", 1.36, "USD", "CAD", 0.0);
    let down = npv("USDCAD", 1.36, "USD", "CAD", -0.5);
    assert!(up > none && none > down, "{up} {none} {down}");
}

#[test]
fn mistakes_are_reported() {
    let expiry = d("2027-03-16");
    let market = rich_market(d("2026-03-16"), false);
    let option = EuropeanOption::new("S", Call, 100.0, expiry).unwrap();
    let paid = |currency, fx: &str| option.clone().paid_in(currency, fx, 1.0).unwrap();
    assert!(
        option
            .clone()
            .paid_in(Currency::Eur, "EURUSD", 0.0)
            .is_err()
    );
    assert!(
        option
            .clone()
            .paid_in(Currency::Eur, "EURUSD", f64::NAN)
            .is_err()
    );
    // Neither side of the pair, no pair at all, and an unknown one.
    assert!(paid(Currency::Gbp, "EURUSD").npv(&market).is_err());
    assert!(paid(Currency::Eur, "S").npv(&market).is_err());
    assert!(matches!(
        paid(Currency::Eur, "GBPUSD").npv(&market),
        Err(Error::MissingUnderlying(_))
    ));
    let eur = paid(Currency::Eur, "EURUSD");
    assert!(matches!(
        eur.implied_volatility(&market, 5.0),
        Err(Error::Unsupported(_))
    ));
    assert_eq!(eur.payout(), Some((Currency::Eur, "EURUSD", 1.0)));
    assert_eq!(option.payout(), None);
    let none = option.quanto_risk(&market).unwrap();
    assert_eq!((none.fx_vega, none.correlation), (0.0, 0.0));
}

#[test]
fn many_prices_equal_single_ones() {
    let market = rich_market(d("2026-03-16"), false);
    let book: Vec<_> = (book(d("2027-03-16")).into_iter())
        .map(|item| item.option)
        .collect();
    let all = price_many(&book, &market).unwrap();
    for (option, npv) in book.iter().zip(all) {
        assert_eq!(option.npv(&market).unwrap(), npv);
    }
}

#[test]
fn nothing_is_left_after_expiry() {
    let market = rich_market(d("2026-03-16"), false);
    let option = EuropeanOption::new("S", Call, 80.0, d("2026-03-16")).unwrap();
    let option = option.paid_in(Currency::Eur, "EURUSD", 0.5).unwrap();
    assert_near(option.price(&market).unwrap().npv, 10.0, 1e-12, "today");
    let option = EuropeanOption::new("S", Call, 80.0, d("2026-03-13")).unwrap();
    let option = option.paid_in(Currency::Eur, "EURUSD", 0.5).unwrap();
    assert_eq!(option.price(&market).unwrap().npv, 0.0);
    assert_eq!(option.quanto_risk(&market).unwrap().fx_vega, 0.0);
}
