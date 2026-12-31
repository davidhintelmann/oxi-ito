// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1 (test-suite/hestonmodel.cpp, test-suite/batesmodel.cpp).
// Copyright (C) 2005, 2007, 2009, 2010, 2012, 2014, 2017 Klaus Spanderen
// Copyright (C) 2022 Ignacio Anguita
// Copyright (C) 2005, 2008 Klaus Spanderen
// Copyright (C) 2007 StatPro Italia srl

//! QuantLib's tests of closed forms under the models of Heston and Bates, with its
//! published values and tolerances, some of them tighter.
//!
//! Left out:
//! - calibration, simulation and finite differences, which are later parts of milestone 4,
//! - parameters that change over time, and Bates with other jumps than lognormal ones,
//! - `testExpansionOnAlanLewisReference`, `testExpansionOnFordeReference`,
//!   `testCosHestonCumulants`, `testCharacteristicFct` and all tests of control variates,
//!   contour shifts and single integration rules, which are about parts of QuantLib's
//!   engines that oxi-ito does not have,
//! - `testMultipleStrikesEngine`, which is about a cache.
//!
//! Other cases read their expected values from fixtures/heston.json.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    Date, DayCount, DigitalOption, DiscountCurve, EuropeanOption, Heston, Jumps, Market,
    OptionKind, Payout, Underlying, Volatility, black_price,
};
use serde_json::Value;

struct World {
    today: Date,
    spot: f64,
    rate: f64,
    dividends: f64,
    day_count: DayCount,
}

impl World {
    fn market(&self, model: Heston) -> Market {
        let flat = |rate| DiscountCurve::flat(self.today, rate, self.day_count).unwrap();
        let share = Underlying::new(self.spot, "r").unwrap();
        let volatility = Volatility::heston(model).unwrap();
        Market::new(self.today)
            .with_curve("r", flat(self.rate))
            .with_curve("q", flat(self.dividends))
            .with_underlying("S", share.with_dividend_curve("q"))
            .with_volatility("S", volatility.with_day_count(self.day_count).unwrap())
            .unwrap()
    }

    fn years(&self, expiry: Date) -> f64 {
        self.day_count.year_fraction(self.today, expiry)
    }

    /// Forward and discount factor.
    fn terms(&self, expiry: Date) -> (f64, f64) {
        let years = self.years(expiry);
        let growth = (self.rate - self.dividends) * years;
        (self.spot * growth.exp(), (-self.rate * years).exp())
    }
}

/// Parameters in QuantLib's order: v0, kappa, theta, sigma and rho.
fn heston([v0, kappa, theta, sigma, rho]: [f64; 5]) -> Heston {
    Heston {
        initial_variance: v0,
        mean_reversion: kappa,
        long_term_variance: theta,
        volatility_of_variance: sigma,
        correlation: rho,
        jumps: None,
    }
}

fn bates(model: [f64; 5], [per_year, mean, deviation]: [f64; 3]) -> Heston {
    Heston {
        jumps: Some(Jumps {
            per_year,
            mean,
            deviation,
        }),
        ..heston(model)
    }
}

fn day(year: i32, month: u32, day: u32) -> Date {
    Date::new(year, month, day).unwrap()
}

fn npv(market: &Market, kind: OptionKind, strike: f64, expiry: Date) -> f64 {
    let option = EuropeanOption::new("S", kind, strike, expiry).unwrap();
    option.price(market).unwrap().npv
}

fn close(found: f64, expected: f64, tolerance: f64) {
    let gap = (found - expected).abs();
    assert!(gap <= tolerance, "{found} instead of {expected}: {gap}");
}

/// `testAnalyticVsBlack` for both models.
#[test]
fn small_moves_of_variance_give_black() {
    let world = World {
        today: day(2026, 3, 16),
        spot: 32.0,
        rate: 0.1,
        dividends: 0.04,
        day_count: DayCount::ActualActualIsda,
    };
    let expiry = day(2026, 9, 16);
    let (forward, discount) = world.terms(expiry);
    let years = world.years(expiry);
    let expected = black_price(Put, forward, 30.0, 0.05f64.sqrt(), years, discount).unwrap();
    let model = [0.05, 5.0, 0.05, 1e-4, 0.0];
    let market = world.market(heston(model));
    close(npv(&market, Put, 30.0, expiry), expected, 2e-7);
    let market = world.market(bates(model, [1e-4, 0.0, 1e-4]));
    close(npv(&market, Put, 30.0, expiry), expected, 2e-7);
}

/// `testAnalyticVsCached`.
#[test]
fn cached_values() {
    let world = World {
        today: day(2004, 12, 27),
        spot: 1.0,
        rate: 0.0225,
        dividends: 0.02,
        day_count: DayCount::ActualActualIsda,
    };
    let market = world.market(heston([0.1, 3.16, 0.09, 0.4, -0.2]));
    let found = npv(&market, Call, 1.05, day(2005, 3, 28));
    close(found, 0.0404774515, 1e-8);

    let world = World {
        spot: (-0.03f64 * 0.7).exp(),
        rate: 0.05,
        ..world
    };
    let market = world.market(heston([0.09, 1.2, 0.08, 1.8, -0.45]));
    let (first, second) = (day(2005, 9, 8), day(2005, 9, 9));
    let (t1, t2) = (world.years(first), world.years(second));
    for (strike, expected) in [(0.9, 0.1330371), (1.0, 0.0641016), (1.1, 0.0270645)] {
        let (a, b) = (
            npv(&market, Call, strike, first),
            npv(&market, Call, strike, second),
        );
        close(a + (b - a) / (t2 - t1) * (0.7 - t1), expected, 1e-6);
    }
}

/// `testKahlJaeckelCase`, a long expiry at which careless logarithms go wrong.
#[test]
fn kahl_and_jaeckel() {
    let world = World {
        today: day(2007, 3, 30),
        spot: 100.0,
        rate: 0.0,
        dividends: 0.0,
        day_count: DayCount::ActualActualIsda,
    };
    let market = world.market(heston([0.16, 1.0, 0.16, 2.0, -0.8]));
    close(npv(&market, Call, 200.0, day(2017, 3, 30)), 4.95212, 2e-5);
}

/// `testAlanLewisReferencePrices`.
#[test]
#[allow(clippy::excessive_precision)]
fn alan_lewis() {
    let world = World {
        today: day(2002, 7, 5),
        spot: 100.0,
        rate: 0.01,
        dividends: 0.02,
        day_count: DayCount::Actual365Fixed,
    };
    let market = world.market(heston([0.04, 4.0, 0.25, 1.0, -0.5]));
    for (strike, put, call) in [
        (80.0, 7.958878113256768, 26.774758743998854),
        (90.0, 12.017966707346305, 20.933349000596710),
        (100.0, 17.055270961270109, 16.070154917028834),
        (110.0, 23.017825898442801, 12.132211516709845),
        (120.0, 29.811026202682472, 9.0249134834578356),
    ] {
        let expiry = day(2003, 7, 5);
        close(npv(&market, Put, strike, expiry) / put, 1.0, 1e-12);
        close(npv(&market, Call, strike, expiry) / call, 1.0, 1e-12);
    }
}

/// `testAllIntegrationMethods` and `testCosHestonEngine`.
#[test]
fn other_engines() {
    let mut world = World {
        today: day(2017, 2, 7),
        spot: 100.0,
        rate: 0.05,
        dividends: 0.075,
        day_count: DayCount::Actual365Fixed,
    };
    let expiry = day(2018, 2, 7);
    let market = world.market(heston([0.1, 4.0, 0.05, 0.4, -0.75]));
    close(npv(&market, Put, 100.0, expiry), 10.147041515497, 1e-11);

    (world.rate, world.dividends) = (0.15, 0.07);
    let market = world.market(heston([0.1, 4.0, 0.22, 1.8, -0.75]));
    for (kind, strike, expected) in [
        (Call, 120.0, 9.364410588426075),
        (Call, 250.0, 0.01036797658132471),
        (Put, 80.0, 5.319092971836708),
        (Put, 10.0, 0.01032681906278383),
    ] {
        close(npv(&market, kind, strike, expiry), expected, 1e-10);
    }
}

/// `testCosHestonEngineTruncation`: a strike that no path reaches in a day.
#[test]
fn unreachable_strike() {
    let world = World {
        today: day(2022, 8, 22),
        spot: 100.0,
        rate: 0.0,
        dividends: 0.0,
        day_count: DayCount::Actual365Fixed,
    };
    let market = world.market(heston([0.007, 0.8, 0.007, 0.1, -0.2]));
    let found = npv(&market, Call, 200.0, day(2022, 8, 23));
    assert!((0.0..1e-30).contains(&found), "{found}");
}

/// `testSmallSigmaExpansion`.
#[test]
fn hardly_any_moves_of_variance() {
    let world = World {
        today: day(2020, 3, 20),
        spot: 100.0,
        rate: 0.0,
        dividends: 0.0,
        day_count: DayCount::Actual365Fixed,
    };
    let expiry = day(2022, 3, 20);
    let (kappa, theta, v0, years) = (1.25, 0.01, 0.03, world.years(expiry));
    let variance = (1.0 - (-kappa * years).exp()) * (v0 - theta) / kappa + theta * years;
    let expected = black_price(Call, 100.0, 120.0, variance.sqrt(), 1.0, 1.0).unwrap();
    for sigma in [0.0, 1e-9] {
        let market = world.market(heston([v0, kappa, theta, sigma, -0.9]));
        close(npv(&market, Call, 120.0, expiry), expected, 1e-8);
    }
}

/// `testExponentialFitting4StrikesAndMaturities`, whose references were computed with many
/// digits. Here they are matched relative to their size, down to 1e-145.
///
/// Four of the smallest are not QuantLib's, which have an absolute error of up to 1e-39.
/// They were computed again with 60 digits, which confirmed those above 1e-40.
#[test]
#[allow(clippy::excessive_precision)]
fn far_strikes() {
    let world = World {
        today: day(2020, 5, 13),
        spot: 1.0,
        rate: 0.0507,
        dividends: 0.0469,
        day_count: DayCount::Actual365Fixed,
    };
    let market = world.market(heston([0.04, 2.5, 0.06, 0.75, -0.6]));
    let moneyness = [-20.0, -10.0, -5.0, 2.5, 1.0, 0.0, 1.0, 2.5, 5.0, 10.0, 20.0];
    let expected = [
        [
            2.6229465649825e-145,
            1.06426822273258466e-49,
            6.92896489110422086e-16,
            8.19515526286263236e-06,
            0.000625608178476390504,
            0.00417261379371945684,
            0.000625608178476390504,
            8.19515526286263236e-06,
            1.92308901296741414e-10,
            1.57327901822368115e-23,
            5.5532049827738e-58,
        ],
        [
            3.560819507061e-48,
            2.9489071194212509e-23,
            1.54181757781090727e-11,
            0.000367960011879847279,
            0.00493886106106039818,
            0.0227152343265593776,
            0.00493886106106039818,
            0.000367960011879847279,
            3.06653474407784574e-06,
            8.86665241279348934e-11,
            1.51206812371708868e-20,
        ],
        [
            4.18506719865401643e-29,
            2.46637786897559908e-15,
            1.75338784910563671e-08,
            0.00284789176080218294,
            0.0199133097064688458,
            0.0776848755698912041,
            0.0199133097064688458,
            0.00284789176080218294,
            0.00012462190796343504,
            2.59755319566692257e-07,
            1.13853114743124721e-12,
        ],
        [
            3.5665915961034e-55,
            1.08387452075906664e-25,
            4.15179522944463802e-11,
            0.00134157732880653131,
            0.029018582813884912,
            0.176405213088554197,
            0.029018582813884912,
            0.00134157732880653131,
            5.43674074281991917e-06,
            6.51443921040230507e-11,
            9.25756999394709285e-21,
        ],
    ];
    let expiries = [
        day(2020, 5, 14),
        day(2020, 6, 13),
        day(2021, 5, 13),
        day(2030, 5, 13),
    ];
    for (expiry, expected) in expiries.into_iter().zip(expected) {
        let (forward, discount) = world.terms(expiry);
        for (m, expected) in moneyness.into_iter().zip(expected) {
            let strike = (-m * (0.06 * world.years(expiry)).sqrt()).exp() * forward;
            let intrinsic = (forward - strike) * discount;
            let (call, put) = (
                npv(&market, Call, strike, expiry),
                npv(&market, Put, strike, expiry),
            );
            close(call, expected + intrinsic.max(0.0), 1e-14);
            close(put, expected + (-intrinsic).max(0.0), 1e-14);
            let tolerance = if expected < 1e-40 { 1e-8 } else { 1e-11 };
            close(call.min(put) / expected, 1.0, tolerance);
        }
    }
}

/// `testAnalyticAndMcVsJumpDiffusion`: with a variance that hardly moves, the model is that
/// of Merton, whose prices are a sum over the number of jumps.
#[test]
fn merton() {
    let world = World {
        today: day(2026, 3, 16),
        spot: 100.0,
        rate: 0.1,
        dividends: 0.04,
        day_count: DayCount::ActualActualIsda,
    };
    let (v0, often, mean, deviation) = (0.0433, 2.0, -0.2, 0.2f64);
    let market = world.market(bates([v0, 0.5, v0, 1e-4, 0.0], [often, mean, deviation]));
    for year in [2027, 2029, 2031] {
        let expiry = day(year, 3, 16);
        let (forward, discount) = world.terms(expiry);
        let years = world.years(expiry);
        let average = often * years;
        let jump = (mean + 0.5 * deviation * deviation).exp();
        let mut weight = (-average).exp();
        let mut expected = 0.0;
        for n in 0..200 {
            let n = f64::from(n);
            if n > 0.0 {
                weight *= average / n;
            }
            let moved = forward * jump.powf(n) * (-average * (jump - 1.0)).exp();
            let volatility = (v0 + n * deviation * deviation / years).sqrt();
            expected +=
                weight * black_price(Put, moved, 95.0, volatility, years, discount).unwrap();
        }
        close(npv(&market, Put, 95.0, expiry) / expected, 1.0, 2e-8);
    }
}

fn numbers<const N: usize>(value: &Value) -> [f64; N] {
    std::array::from_fn(|i| value[i].as_f64().unwrap())
}

/// `testDifferentIntegrals`, `testAndersenPiterbargPricing`, `testAnalyticPDFHestonEngine`
/// and `testHestonBlackVolSurfaceAtmLevel`.
#[test]
fn fixtures() {
    let text = include_str!("../../../fixtures/heston.json");
    let data = &serde_json::from_str::<Value>(text).unwrap()["data"];
    let number = |v: &Value| v.as_f64().unwrap();
    let date = |v: &Value| v.as_str().unwrap().parse::<Date>().unwrap();
    let world = World {
        today: date(&data["as_of"]),
        spot: number(&data["spot"]),
        rate: number(&data["rate"]),
        dividends: number(&data["dividend_yield"]),
        day_count: DayCount::Actual365Fixed,
    };
    let mut count = 0;
    for case in data["cases"].as_array().unwrap() {
        let model = numbers(&case["model"]);
        let market = world.market(match &case["jumps"] {
            Value::Null => heston(model),
            jumps => bates(model, numbers(jumps)),
        });
        for value in case["values"].as_array().unwrap() {
            let (strike, expiry) = (number(&value["strike"]), date(&value["expiry"]));
            let found = npv(&market, Call, strike, expiry);
            let expected = number(&value["call"]);
            let gap = (found - expected).abs();
            assert!(
                gap < 1e-10,
                "{} {expiry} {strike}: {found} {expected}",
                case["name"]
            );
            count += 1;
        }
    }
    assert_eq!(count, 200);

    let digitals = &data["digitals"];
    let market = world.market(heston(numbers(&digitals["model"])));
    for value in digitals["values"].as_array().unwrap() {
        let (strike, expiry) = (number(&value["strike"]), date(&digitals["expiry"]));
        let option = DigitalOption::new("S", Call, strike, expiry, Payout::Cash(1.0)).unwrap();
        let found = option.price(&market).unwrap().npv;
        close(found, number(&value["call"]), 1e-7);
    }

    let case = &data["cash_dividends"];
    let dividends = case["dividends"].as_array().unwrap().iter();
    let dividends: Vec<_> = dividends
        .map(|d| (date(&d["date"]), number(&d["amount"])))
        .collect();
    let share = Underlying::new(world.spot, "r").unwrap();
    let share = share.with_dividend_curve("q");
    let market = world
        .market(heston(numbers(&case["model"])))
        .with_underlying("S", share.with_cash_dividends(&dividends).unwrap());
    for value in case["values"].as_array().unwrap() {
        let found = npv(
            &market,
            Call,
            number(&value["strike"]),
            date(&case["expiry"]),
        );
        close(found, number(&value["call"]), 1e-10);
    }
}
