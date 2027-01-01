// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Caps, floors and collars against QuantLib.
//!
//! Every case of QuantLib's `test-suite/capfloor.cpp` is here, under names that start with
//! `quantlib`. Of `test-suite/overnightindexedcoupon.cpp`, the cases of options on averaged rates
//! are replaced by a comparison with the same pricers in more settings. Its options on each daily
//! rate are skipped, because no such option exists here.
#![allow(clippy::unwrap_used, clippy::panic)]

use oxi_ito::{
    CapFloor, CapFloorValue, CapletVolatility, Date, DayCount, DiscountCurve, Error, Instrument,
    Market, OptionKind, OvernightAccrual, OvernightIndex, RateIndex, RateLimits, Side,
    TermIndex::Euribor6M, TermSwap, VolatilityKind, bachelier_price, bachelier_volatility,
    price_many,
};
use proptest::prelude::*;
use serde_json::Value;

fn data() -> Value {
    let text = include_str!("../../../fixtures/caps_and_floors.json");
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["quantlib_version"], "1.44.1");
    file["data"].clone()
}

fn date(v: &Value) -> Date {
    v.as_str().unwrap().parse().unwrap()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn list(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap()
}

fn numbers(v: &Value) -> Vec<f64> {
    list(v).iter().map(num).collect()
}

fn close(found: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (found - expected).abs() <= tolerance,
        "{what}: {found} is not {expected}"
    );
}

/// The market without volatilities.
fn base(data: &Value) -> Market {
    let as_of = date(&data["as_of"]);
    let mut market = Market::new(as_of);
    for (name, rate) in data["curves"].as_object().unwrap() {
        let curve = DiscountCurve::flat(as_of, num(rate), DayCount::Actual365Fixed).unwrap();
        market = market.with_curve(name, curve);
    }
    for (name, rates) in data["fixings"].as_object().unwrap() {
        let index: RateIndex = name.parse().unwrap();
        let rates: Vec<_> = list(rates)
            .iter()
            .map(|r| (date(&r[0]), num(&r[1])))
            .collect();
        market = market.with_fixings(index, &rates).unwrap();
    }
    market
}

fn kind(data: &Value, name: &str) -> VolatilityKind {
    match name {
        "normal" => VolatilityKind::Normal,
        _ => VolatilityKind::Lognormal {
            shift: num(&data["surfaces"][name]["shift"]),
        },
    }
}

/// The volatilities of one kind, which are the same everywhere or depend on date and strike.
fn volatility(data: &Value, name: &str, smile: bool) -> CapletVolatility {
    let surface = &data["surfaces"][name];
    let volatility = if smile {
        let strikes = numbers(&surface["strikes"]);
        let rows = list(&data["dates"]).iter().zip(list(&surface["rows"]));
        let rows: Vec<_> = rows
            .map(|(d, row)| (date(d), strikes.iter().copied().zip(numbers(row)).collect()))
            .collect();
        CapletVolatility::by_strike(&rows).unwrap()
    } else {
        CapletVolatility::flat(num(&surface["flat"])).unwrap()
    };
    volatility
        .with_kind(kind(data, name))
        .unwrap()
        .with_extrapolation()
}

fn limits(case: &Value) -> RateLimits {
    match (case["cap"].as_f64(), case["floor"].as_f64()) {
        (Some(cap), Some(floor)) => RateLimits::Collar { cap, floor },
        (Some(cap), None) => RateLimits::Cap(cap),
        (None, Some(floor)) => RateLimits::Floor(floor),
        _ => panic!("no strike"),
    }
}

#[test]
fn volatilities_match_quantlib() {
    let data = data();
    for (name, surface) in data["surfaces"].as_object().unwrap() {
        let volatility = volatility(&data, name, true);
        let market = base(&data)
            .with_caplet_volatility(Euribor6M, volatility)
            .unwrap();
        for check in list(&surface["checks"]) {
            let found = market.caplet_volatility(Euribor6M, date(&check[0]), num(&check[1]), 0.02);
            close(found.unwrap(), num(&check[2]), 1e-15, name);
        }
    }
}

#[test]
fn term_rates_match_quantlib() {
    let data = data();
    let base = base(&data);
    let mut count = 0;
    for case in list(&data["term"]) {
        let name = case["kind"].as_str().unwrap();
        let index: RateIndex = case["index"].as_str().unwrap().parse().unwrap();
        let tenor = case["tenor"].as_str().unwrap().parse().unwrap();
        let option = CapFloor::starting(index, date(&case["start"]), tenor, limits(case))
            .unwrap()
            .with_notional(1e6)
            .unwrap()
            .with_discount_curve("ESTR");
        for (label, smile) in [("flat", false), ("smile", true)] {
            // QuantLib goes on in straight lines before the first date, and we do not.
            let expected = &case[label];
            let market = base
                .with_caplet_volatility(index, volatility(&data, name, smile))
                .unwrap();
            let value = option.price(&market).unwrap();
            close(
                value.fair_rate.unwrap(),
                num(&case["fair_rate"]),
                1e-14,
                "fair rate",
            );
            let first = market.as_of().add_days(184).unwrap();
            let later = |c: &&oxi_ito::CapletValue| !smile || c.last_fixing >= first;
            // Settled periods have a price of zero there and are missing here.
            let skipped = list(&expected["prices"]).len() - value.caplets.len();
            let prices = &numbers(&expected["prices"])[skipped..];
            let deltas = &numbers(&expected["deltas"])[skipped..];
            let forwards = &numbers(&expected["forwards"])[skipped..];
            for (i, caplet) in value.caplets.iter().enumerate() {
                close(caplet.forward, forwards[i], 1e-15, "forward");
                if !later(&caplet) {
                    continue;
                }
                count += 1;
                close(caplet.npv, prices[i], 1e-7, "price");
                // QuantLib leaves out the discount factor and the length of the period.
                if caplet.last_fixing > market.as_of() {
                    let own = market
                        .curve("ESTR")
                        .unwrap()
                        .discount(caplet.payment)
                        .unwrap();
                    let years = DayCount::Actual360.year_fraction(caplet.start, caplet.end);
                    close(
                        caplet.delta / (own * years * 1e6),
                        deltas[i],
                        1e-13,
                        "delta",
                    );
                }
            }
            if !smile {
                close(value.npv, num(&expected["npv"]), 1e-6, "npv");
                close(value.vega, num(&expected["vega"]), 1e-6, "vega");
            }
            let sum: f64 = value.caplets.iter().map(|c| c.npv).sum();
            close(sum, value.npv, 1e-9, "sum");
            close(option.npv(&market).unwrap(), value.npv, 1e-8, "batch");
        }
    }
    assert!(count > 800, "{count}");
}

#[test]
fn overnight_rates_match_quantlib() {
    let data = data();
    let base = base(&data);
    for case in list(&data["overnight"]) {
        let name = case["kind"].as_str().unwrap();
        let index: OvernightIndex = case["index"].as_str().unwrap().parse().unwrap();
        let a = &case["accrual"];
        let rules = if a["averaging"] == "simple" {
            OvernightAccrual::simple()
        } else {
            OvernightAccrual::compounded()
        };
        let days = |v: &Value| v.as_i64().unwrap() as i32;
        let mut rules = rules
            .with_lookback(days(&a["lookback"]))
            .unwrap()
            .with_lockout(days(&a["lockout"]))
            .unwrap();
        if a["observation_shift"].as_bool().unwrap() {
            rules = rules.with_observation_shift();
        }
        for option in list(&case["options"]) {
            let strike = num(&option["strike"]);
            let limits = if option["side"] == "cap" {
                RateLimits::Cap(strike)
            } else {
                RateLimits::Floor(strike)
            };
            let start = date(&case["start"]);
            let cap = CapFloor::starting(index, start, "3M".parse().unwrap(), limits)
                .unwrap()
                .with_accrual(rules)
                .unwrap()
                .with_payment_lag(days(&case["payment_lag"]))
                .unwrap()
                .with_notional(1e6)
                .unwrap();
            let smile = option["smile"].as_bool().unwrap();
            if smile && start < date(&data["dates"][0]) {
                continue; // before the first date, as above
            }
            let mut volatility = volatility(&data, name, smile);
            if case["whole_periods"].as_bool().unwrap() {
                volatility = volatility.with_whole_periods();
            }
            let market = base.with_caplet_volatility(index, volatility).unwrap();
            let value = cap.price(&market).unwrap();
            assert_eq!(value.caplets[0].end, date(&case["end"]));
            close(
                value.fair_rate.unwrap(),
                num(&option["forward"]),
                1e-14,
                "forward",
            );
            close(value.npv, num(&option["npv"]), 1e-6, &case.to_string());
        }
    }
}

#[test]
fn bachelier_matches_quantlib() {
    for case in list(&data()["formula"]) {
        let kind: OptionKind = case[0].as_str().unwrap().parse().unwrap();
        let [forward, strike, deviation, expected] = [1, 2, 3, 4].map(|i| num(&case[i]));
        let found = bachelier_price(kind, forward, strike, deviation, 1.0, 0.97).unwrap();
        close(found, expected, 1e-16, "price");
    }
}

/// `CommonVars` of QuantLib's `test-suite/capfloor.cpp`.
fn quantlib_market(as_of: &str, settlement: &str, rate: f64, day_count: DayCount) -> Market {
    let curve = DiscountCurve::flat(settlement.parse().unwrap(), rate, day_count).unwrap();
    Market::new(as_of.parse().unwrap()).with_curve("EURIBOR-6M", curve)
}

fn with_volatility(market: &Market, volatility: f64, kind: VolatilityKind) -> Market {
    let volatility = CapletVolatility::flat(volatility)
        .unwrap()
        .with_kind(kind)
        .unwrap();
    market
        .with_caplet_volatility(Euribor6M, volatility)
        .unwrap()
}

const BLACK: VolatilityKind = VolatilityKind::Lognormal { shift: 0.0 };

fn option(start: &str, years: i32, limits: RateLimits) -> CapFloor {
    let tenor = format!("{years}Y").parse().unwrap();
    CapFloor::starting(Euribor6M, start.parse().unwrap(), tenor, limits)
        .unwrap()
        .with_notional(100.0)
        .unwrap()
}

/// `testCachedValue` and `testCachedValueFromOptionLets`.
#[test]
fn quantlib_cached_values() {
    let market = quantlib_market("2002-03-14", "2002-03-18", 0.05, DayCount::Actual360);
    let market = with_volatility(&market, 0.20, BLACK);
    let expected = [
        (RateLimits::Cap(0.07), 6.87630307745),
        (RateLimits::Floor(0.03), 2.65796764715),
    ];
    for (limits, expected) in expected {
        let value = option("2002-03-18", 20, limits).price(&market).unwrap();
        close(value.npv, expected, 1e-11, "npv");
        assert_eq!(value.caplets.len(), 40);
        let sum: f64 = value.caplets.iter().map(|c| c.npv).sum();
        close(sum, expected, 1e-11, "sum");
    }
}

/// `testStrikeDependency`, `testConsistency`, `testParity` and `testATMRate`.
#[test]
fn quantlib_relations() {
    let start = "2026-03-18";
    let market = quantlib_market("2026-03-16", start, 0.05, DayCount::ActualActualIsda);
    let strikes = [0.0, 0.03, 0.04, 0.05, 0.06, 0.07];
    for years in [1, 2, 3, 5, 7, 10, 15, 20] {
        for volatility in [0.01, 0.05, 0.10, 0.15, 0.20] {
            let market = with_volatility(&market, volatility, BLACK);
            let price = |limits| option(start, years, limits).price(&market).unwrap();
            let caps = strikes.map(|k| price(RateLimits::Cap(k)));
            let floors = strikes.map(|k| price(RateLimits::Floor(k)));
            assert!(caps.windows(2).all(|w| w[0].npv >= w[1].npv));
            assert!(floors.windows(2).all(|w| w[0].npv <= w[1].npv));
            let swap = |rate| {
                TermSwap::starting(
                    Euribor6M,
                    start.parse().unwrap(),
                    format!("{years}Y").parse().unwrap(),
                )
                .and_then(|s| s.with_side(Side::PayFixed).with_notional(100.0))
                .and_then(|s| s.with_fixed_step("6M".parse().unwrap()))
                .and_then(|s| s.with_fixed_day_count(DayCount::Actual360))
                .and_then(|s| s.with_fixed_rate(rate))
                .and_then(|s| s.price(&market))
                .unwrap()
                .npv
            };
            for (i, &k) in strikes.iter().enumerate() {
                close(caps[i].npv - floors[i].npv, swap(k), 1e-10, "parity");
                close(swap(caps[i].fair_rate.unwrap()), 0.0, 1e-10, "at the money");
                assert_eq!(caps[i].fair_rate, floors[i].fair_rate);
                for (j, &floor) in strikes.iter().enumerate() {
                    let collar = price(RateLimits::Collar { cap: k, floor });
                    close(caps[i].npv - floors[j].npv, collar.npv, 1e-10, "collar");
                }
            }
        }
    }
}

/// `testVega`.
#[test]
fn quantlib_vega() {
    let start = "2026-03-18";
    let market = quantlib_market("2026-03-16", start, 0.05, DayCount::ActualActualIsda);
    for years in [1, 2, 3, 4, 5, 6, 7, 10, 15, 20, 30] {
        for volatility in [0.01, 0.05, 0.10, 0.15, 0.20] {
            for strike in 1..10 {
                let strike = f64::from(strike) * 0.01;
                for limits in [RateLimits::Cap(strike), RateLimits::Floor(strike)] {
                    let option = option(start, years, limits);
                    let at = |v| option.price(&with_volatility(&market, v, BLACK)).unwrap();
                    let slope = (at(volatility + 1e-6).npv - at(volatility - 1e-6).npv) / 2e-6;
                    close(at(volatility).vega, slope, 1e-6 * slope.max(1.0), "vega");
                }
            }
        }
    }
}

/// `testImpliedVolatility`, for every kind of volatility.
#[test]
fn quantlib_implied_volatility() {
    let start = "2026-03-18";
    let shifted = VolatilityKind::Lognormal { shift: 0.02 };
    for rate in [0.02, 0.03, 0.04, 0.05, 0.06, 0.07] {
        let market = quantlib_market("2026-03-16", start, rate, DayCount::Actual360);
        for (kind, scale) in [(BLACK, 1.0), (shifted, 0.5), (VolatilityKind::Normal, 0.03)] {
            for volatility in [0.01, 0.05, 0.10, 0.20, 0.30, 0.70, 0.90].map(|v| v * scale) {
                let market = with_volatility(&market, volatility, kind);
                for (years, strike) in [(1, 0.02), (5, 0.03), (10, 0.04), (10, 0.02)] {
                    for limits in [RateLimits::Cap(strike), RateLimits::Floor(strike)] {
                        let option = option(start, years, limits)
                            .with_first_period(false)
                            .unwrap();
                        let value = option.price(&market).unwrap();
                        let found = option.implied_volatility(&market, value.npv, kind).unwrap();
                        // The price holds no more digits of the volatility than vega tells.
                        let tolerance = 1e-11 + 1e-13 * value.npv.max(1.0) / value.vega;
                        if value.vega > 1e-9 {
                            close(found, volatility, tolerance, "volatility");
                        }
                    }
                }
            }
        }
    }
}

/// `testOptionLetsDelta` and `testBachelierOptionLetsDelta`, and gamma as well.
#[test]
fn quantlib_deltas() {
    let start = "2002-03-18";
    for (kind, volatility) in [(BLACK, 0.20), (VolatilityKind::Normal, 0.01)] {
        for limits in [RateLimits::Cap(0.05), RateLimits::Floor(0.05)] {
            let at = |rate| {
                let market = quantlib_market("2002-03-14", start, rate, DayCount::Actual360);
                let market = with_volatility(&market, volatility, kind);
                let value = option(start, 20, limits).price(&market).unwrap();
                let discount = market.curve("EURIBOR-6M").unwrap().clone();
                value
                    .caplets
                    .iter()
                    .map(|c| (*c, discount.discount(c.payment).unwrap()))
                    .collect::<Vec<_>>()
            };
            let (down, mid, up) = (at(0.05 - 1e-6), at(0.05), at(0.05 + 1e-6));
            for i in 1..mid.len() {
                let move_ = up[i].0.forward - down[i].0.forward;
                let slope = |get: fn(&oxi_ito::CapletValue) -> f64| {
                    (get(&up[i].0) / up[i].1 - get(&down[i].0) / down[i].1) / move_
                };
                close(mid[i].0.delta / mid[i].1, slope(|c| c.npv), 1e-6, "delta");
                close(mid[i].0.gamma / mid[i].1, slope(|c| c.delta), 1e-4, "gamma");
            }
        }
    }
}

/// A market with curves from quotes, and an option on each kind of rate.
fn quoted() -> (Market, Vec<CapFloor>) {
    let today = Date::new(2026, 3, 16).unwrap();
    let day = |y, m, d| Date::new(y, m, d).unwrap();
    let smile = |at: f64| {
        vec![
            (0.01, at + 0.001),
            (0.02, at),
            (0.03, at + 0.0004),
            (0.05, at + 0.002),
        ]
    };
    let surface = CapletVolatility::by_strike(&[
        (day(2026, 9, 16), smile(0.0065)),
        (day(2028, 9, 16), smile(0.0080)),
        (day(2033, 9, 16), smile(0.0072)),
    ])
    .unwrap();
    let past: Vec<_> = OvernightIndex::Estr
        .calendar()
        .business_days(day(2025, 12, 1), today)
        .map(|d| (d, 0.0195))
        .collect();
    let market = Market::new(today)
        .with_ois_curve(
            OvernightIndex::Estr,
            &[
                ("6M", 0.0197),
                ("1Y", 0.0201),
                ("5Y", 0.0229),
                ("10Y", 0.0256),
            ],
        )
        .and_then(|m| {
            m.with_term_curve(
                Euribor6M,
                "ESTR",
                &[
                    ("DEP-6M", 0.0213),
                    ("2Y", 0.0223),
                    ("5Y", 0.0245),
                    ("10Y", 0.0271),
                ],
            )
        })
        .and_then(|m| m.with_fixings(OvernightIndex::Estr, &past))
        .and_then(|m| m.with_caplet_volatility(Euribor6M, surface.clone()))
        .and_then(|m| m.with_caplet_volatility(OvernightIndex::Estr, surface))
        .unwrap();
    let limits = RateLimits::Collar {
        cap: 0.027,
        floor: 0.0214,
    };
    let options = vec![
        CapFloor::new(Euribor6M, today, "7Y".parse().unwrap(), limits)
            .unwrap()
            .with_discount_curve("ESTR"),
        CapFloor::starting(
            OvernightIndex::Estr,
            day(2026, 1, 20),
            "5Y".parse().unwrap(),
            RateLimits::Cap(0.0214),
        )
        .unwrap()
        .with_payment_lag(1)
        .unwrap(),
        CapFloor::new(
            OvernightIndex::Estr,
            today,
            "3Y".parse().unwrap(),
            RateLimits::Floor(0.0214),
        )
        .unwrap()
        .with_step("6M".parse().unwrap())
        .unwrap(),
    ];
    (
        market,
        options
            .into_iter()
            .map(|o| o.with_notional(1e4).unwrap())
            .collect(),
    )
}

#[test]
fn sensitivities_match_differences() {
    let (market, options) = quoted();
    for option in &options {
        for curve in ["ESTR", "EURIBOR-6M"] {
            if curve != "ESTR" && option.index() != Euribor6M.into() {
                continue;
            }
            let slopes = option.quote_sensitivities(&market, curve).unwrap();
            for (i, (label, quote)) in market.quotes(curve).unwrap().iter().enumerate() {
                let at = |x| {
                    option
                        .npv(&market.with_quote(curve, label, quote + x).unwrap())
                        .unwrap()
                };
                let difference = (at(1e-5) - at(-1e-5)) / 2e-5;
                close(
                    slopes[i],
                    difference,
                    1e-6 * difference.abs().max(1e4),
                    label,
                );
            }
        }
        let index = option.index();
        let surface = market.caplet_volatility_surface(index).unwrap();
        let slopes = option.volatility_sensitivities(&market).unwrap();
        let values: Vec<f64> = surface.quotes().iter().map(|q| q.1).collect();
        for i in 0..values.len() {
            let at = |x: f64| {
                let mut values = values.clone();
                values[i] += x;
                let moved = market
                    .with_caplet_volatility_quotes(index, &values)
                    .unwrap();
                option.npv(&moved).unwrap()
            };
            let difference = (at(1e-6) - at(-1e-6)) / 2e-6;
            close(
                slopes[i],
                difference,
                1e-6 * difference.abs().max(1e4),
                "volatility",
            );
        }
        let value = option.price(&market).unwrap();
        close(slopes.iter().sum(), value.vega, 1e-9 * 1e4, "vega");
        let moved = market.with_caplet_volatility_shift(index, 1e-6).unwrap();
        let change = (option.npv(&moved).unwrap() - value.npv) / 1e-6;
        close(
            change,
            value.vega,
            1e-3 * value.vega.abs().max(1.0),
            "shift",
        );
    }
}

#[test]
fn batches_take_caps() {
    let (market, options) = quoted();
    let all = price_many(&options, &market).unwrap();
    for (npv, option) in all.iter().zip(&options) {
        close(*npv, option.price(&market).unwrap().npv, 1e-9, "npv");
    }
}

/// A rate that is averaged moves less than one that is fixed at the end of its period, and
/// more than one fixed at its start.
#[test]
fn averaging_lowers_variance() {
    let today = Date::new(2026, 3, 16).unwrap();
    let curve = DiscountCurve::flat(today, 0.02, DayCount::Actual365Fixed).unwrap();
    let market = Market::new(today).with_curve("ESTR", curve);
    let start = Date::new(2027, 3, 16).unwrap();
    let cap = CapFloor::starting(
        OvernightIndex::Estr,
        start,
        "3M".parse().unwrap(),
        RateLimits::Cap(0.02),
    )
    .unwrap();
    let at = |v: CapletVolatility| {
        let market = market
            .with_caplet_volatility(OvernightIndex::Estr, v)
            .unwrap();
        cap.price(&market).unwrap()
    };
    let falling = at(CapletVolatility::flat(0.008).unwrap());
    let whole = at(CapletVolatility::flat(0.008).unwrap().with_whole_periods());
    let years = |v: &CapFloorValue| (v.vega / whole.vega).powi(2);
    // Near the money, vega grows with the root of the time.
    let expected = (365.0 + 91.0 / 3.0) / (365.0 + 91.0);
    close(years(&falling), expected, 1e-4, "variance");
}

#[test]
fn known_rates_need_no_volatility() {
    let (market, _) = quoted();
    let bare = Market::new(market.as_of())
        .with_curve("ESTR", market.curve("ESTR").unwrap().clone())
        .with_fixings(OvernightIndex::Estr, &[])
        .unwrap();
    let cap = CapFloor::new(
        OvernightIndex::Estr,
        market.as_of(),
        "1Y".parse().unwrap(),
        RateLimits::Cap(0.01),
    )
    .unwrap();
    assert_eq!(
        cap.price(&bare),
        Err(Error::MissingVolatility("ESTR".to_owned()))
    );

    // The rate of the first period was set, so only its payment is left.
    let start = Date::new(2025, 11, 18).unwrap();
    let curve = DiscountCurve::flat(market.as_of(), 0.02, DayCount::Actual365Fixed).unwrap();
    let fixing = Date::new(2025, 11, 14).unwrap();
    let bare = Market::new(market.as_of())
        .with_curve("EURIBOR-6M", curve.clone())
        .with_fixings(Euribor6M, &[(fixing, -0.004)])
        .unwrap();
    let floor = CapFloor::starting(
        Euribor6M,
        start,
        "6M".parse().unwrap(),
        RateLimits::Floor(0.0),
    )
    .unwrap();
    let value = floor.price(&bare).unwrap();
    let years = DayCount::Actual360.year_fraction(start, value.caplets[0].end);
    let expected = 0.004 * years * curve.discount(value.caplets[0].payment).unwrap();
    close(value.npv, expected, 1e-17, "npv");
    assert_eq!((value.vega, value.gamma), (0.0, 0.0));
    assert!(
        floor
            .implied_volatility(&bare, 0.01, VolatilityKind::Normal)
            .is_err()
    );
}

/// A quoted volatility of a cap on averaged rates acts until the end of each period. The one that
/// falls during each period is larger for the same price.
#[test]
fn implied_volatilities_of_averaged_rates() {
    let normal = VolatilityKind::Normal;
    let market = base(&data());
    let flat = CapletVolatility::flat(0.008).unwrap();
    let falling = market
        .with_caplet_volatility(OvernightIndex::Sofr, flat.clone())
        .unwrap();
    let whole = market
        .with_caplet_volatility(OvernightIndex::Sofr, flat.with_whole_periods())
        .unwrap();
    let today = market.as_of();
    let under_way = today.add_days(-20).unwrap();
    for start in [today, under_way] {
        for limits in [RateLimits::Cap(0.04), RateLimits::Floor(0.03)] {
            let option =
                CapFloor::starting(OvernightIndex::Sofr, start, "2Y".parse().unwrap(), limits)
                    .unwrap()
                    .with_payment_lag(2)
                    .unwrap();
            let price = option.price(&falling).unwrap().npv;
            let found = option.implied_falling_volatility(&whole, price, normal);
            close(found.unwrap(), 0.008, 1e-12, "falling");
            let quote = option.implied_volatility(&falling, price, normal).unwrap();
            assert!(quote < 0.0079, "{quote}");
            let price = option.price(&whole).unwrap().npv;
            let found = option.implied_volatility(&falling, price, normal);
            close(found.unwrap(), 0.008, 1e-12, "quoted");
        }
    }
}

#[test]
fn mistakes_are_reported() {
    let (market, options) = quoted();
    let day = |y, m, d| Date::new(y, m, d).unwrap();
    let tenor = |t: &str| t.parse().unwrap();
    let cap = RateLimits::Cap(0.02);
    assert!(CapletVolatility::flat(-0.1).is_err());
    assert!(CapletVolatility::by_date(&[]).is_err());
    let falling = vec![(0.02, 0.01), (0.01, 0.01)];
    assert!(CapletVolatility::by_strike(&[(day(2027, 1, 4), falling)]).is_err());
    let flat = CapletVolatility::flat(0.2).unwrap();
    assert!(
        flat.clone()
            .with_kind(VolatilityKind::Lognormal { shift: -0.01 })
            .is_err()
    );
    let early = CapletVolatility::by_date(&[(market.as_of(), 0.01)]).unwrap();
    assert!(market.with_caplet_volatility(Euribor6M, early).is_err());

    // The only period is left out.
    assert!(CapFloor::new(Euribor6M, market.as_of(), tenor("6M"), cap).is_err());
    let term = CapFloor::new(Euribor6M, market.as_of(), tenor("2Y"), cap).unwrap();
    assert!(term.clone().with_step(tenor("3M")).is_err());
    assert!(term.clone().with_payment_lag(2).is_err());
    assert!(
        CapFloor::new(
            Euribor6M,
            market.as_of(),
            tenor("2Y"),
            RateLimits::Cap(f64::NAN)
        )
        .is_err()
    );

    // After the last date, and a rate that the shift does not allow.
    let long = CapFloor::new(Euribor6M, market.as_of(), tenor("9Y"), cap).unwrap();
    assert!(matches!(long.price(&market), Err(Error::OutOfRange(_))));
    let low = DiscountCurve::flat(market.as_of(), -0.01, DayCount::Actual365Fixed).unwrap();
    let low = market.with_curve("EURIBOR-6M", low);
    let kind = VolatilityKind::Lognormal { shift: 0.005 };
    let shifted = low
        .with_caplet_volatility(Euribor6M, flat.with_kind(kind).unwrap())
        .unwrap();
    assert!(matches!(term.price(&shifted), Err(Error::OutOfRange(_))));

    let collar = &options[0];
    let implied = collar.implied_volatility(&market, 1.0, VolatilityKind::Normal);
    assert!(matches!(implied, Err(Error::Unsupported(_))));
    let price = |p| term.implied_volatility(&market, p, BLACK);
    assert!(matches!(price(1e-6), Err(Error::ImpossiblePrice(_))));
    assert!(matches!(price(1.0), Err(Error::ImpossiblePrice(_))));
    // More than a lognormal rate allows is possible for a normal one.
    assert!(
        term.implied_volatility(&market, 1.0, VolatilityKind::Normal)
            .unwrap()
            > 1.0
    );
}

proptest! {
    #[test]
    fn bachelier_volatility_returns(
        forward in -0.02f64..0.08,
        distance in -20.0f64..20.0,
        volatility in 1e-5f64..0.05,
        years in 0.01f64..30.0,
        call in any::<bool>(),
    ) {
        let kind = if call { OptionKind::Call } else { OptionKind::Put };
        let strike = forward + distance * volatility * years.sqrt();
        let price = bachelier_price(kind, forward, strike, volatility, years, 0.9).unwrap();
        let intrinsic = 0.9 * (if call { forward - strike } else { strike - forward }).max(0.0);
        let extra = price - intrinsic;
        let found = bachelier_volatility(kind, price, forward, strike, years, 0.9).unwrap();
        // Out of the money the price is exact; in the money it holds the time value plus rounding.
        let digits = 1e-12 + 4.0 * f64::EPSILON * intrinsic / extra.max(1e-300);
        prop_assert!((found / volatility - 1.0).abs() < digits || extra < 1e-3 * f64::EPSILON,
            "{found} for {volatility}, extra {extra}");
    }
}
