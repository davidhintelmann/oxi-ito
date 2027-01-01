// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/optionletstripper.cpp
// Copyright (C) 2008 Ferdinando Ametrano
// Copyright (C) 2007, 2008 Laurent Hoffmann
// Copyright (C) 2015, 2016 Michael von den Driesch
// Copyright (C) 2026 Kyrylo Protsenko

//! Volatilities of single periods, solved from quotes for whole caps.
//!
//! Left out of QuantLib's tests: those of `OptionletStripper2`, which adds a spread for quotes at
//! the money to a surface by strike (here they are quotes like any other); the switch between caps
//! and floors at one strike (here each period uses the option out of the money); and the test that
//! replaces quotes without a solution by zero (here they are errors).

#![allow(clippy::unwrap_used, clippy::panic)]

use oxi_ito::CapStrike::{AtTheMoney, Rate};
use oxi_ito::OvernightIndex::{Estr, Sofr};
use oxi_ito::TermIndex::{Euribor1M, Euribor3M, Euribor6M};
use oxi_ito::{
    CapFloor, CapQuotes, CapStrike, CapletVolatility, Date, DayCount, DiscountCurve, Error,
    Instrument, Market, RateIndex, RateLimits, Tenor, UnusualQuote, VolatilityKind,
};
use serde_json::Value;

fn data() -> Value {
    let text = include_str!("../../../fixtures/cap_quotes.json");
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

fn tenor(text: &str) -> Tenor {
    text.parse().unwrap()
}

fn close(found: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (found - expected).abs() <= tolerance,
        "{what}: {found} is not {expected}"
    );
}

fn flat_from(as_of: Date, rate: f64) -> DiscountCurve {
    DiscountCurve::flat(as_of, rate, DayCount::Actual365Fixed).unwrap()
}

fn today() -> Date {
    Date::new(2026, 3, 16).unwrap()
}

/// Curves from quotes, so that they can be moved.
fn base() -> Market {
    Market::new(today())
        .with_ois_curve(Estr, &[("1Y", 0.020), ("5Y", 0.023), ("12Y", 0.027)])
        .unwrap()
        .with_ois_curve(Sofr, &[("1Y", 0.037), ("5Y", 0.036), ("12Y", 0.039)])
        .unwrap()
        .with_curve("EURIBOR-3M", flat_from(today(), 0.0225))
}

/// Strikes at 2%, 3% and 4% and at the money, for several lengths.
fn smiles() -> Vec<(Tenor, Vec<(CapStrike, f64)>)> {
    let rows = [
        ("1Y", 0.0070),
        ("2Y", 0.0080),
        ("3Y", 0.0084),
        ("5Y", 0.0086),
        ("10Y", 0.0080),
    ];
    rows.iter()
        .map(|&(length, level)| {
            let smile = vec![
                (Rate(0.02), level + 0.0006),
                (Rate(0.03), level + 0.0001),
                (AtTheMoney, level),
                (Rate(0.045), level + 0.0008),
            ];
            (tenor(length), smile)
        })
        .collect()
}

#[test]
fn solved_volatilities_match_quantlib() {
    let mut compared = 0;
    for case in list(&data()["cases"]) {
        let name = case["kind"].as_str().unwrap();
        let kind = match name {
            "normal" => VolatilityKind::Normal,
            _ => VolatilityKind::Lognormal {
                shift: num(&case["shift"]),
            },
        };
        let as_of = date(&case["as_of"]);
        let mut market = Market::new(as_of);
        for (name, nodes) in case["curves"].as_object().unwrap() {
            let nodes: Vec<_> = list(nodes)
                .iter()
                .map(|n| (date(&n[0]), num(&n[1])))
                .collect();
            let curve = DiscountCurve::from_nodes(&nodes, DayCount::Actual365Fixed).unwrap();
            market = market.with_curve(name, curve);
        }
        let strikes = numbers(&case["strikes"]);
        let lengths: Vec<Tenor> = list(&case["tenors"])
            .iter()
            .map(|t| tenor(t.as_str().unwrap()))
            .collect();
        let rows: Vec<_> = lengths
            .iter()
            .zip(list(&case["quotes"]))
            .map(|(&length, row)| {
                let strikes = strikes.iter().map(|&k| Rate(k));
                (length, strikes.zip(numbers(row)).collect())
            })
            .collect();
        let quotes = CapQuotes::by_strike(Euribor6M, &rows)
            .unwrap()
            .with_kind(kind)
            .unwrap()
            .with_discount_curve("DISCOUNT");
        let market = market.with_cap_quotes(quotes).unwrap();
        // Nothing jumps in QuantLib's tables.
        let unusual = market.unusual_cap_quotes(Euribor6M).unwrap();
        assert!(unusual.iter().all(|u| u.1 == UnusualQuote::FallingVariance));

        // Whole caps return QuantLib's prices at the quotes.
        for (&length, prices) in lengths.iter().zip(list(&case["prices"])) {
            for (&strike, price) in strikes.iter().zip(list(prices)) {
                let cap = CapFloor::new(Euribor6M, as_of, length, RateLimits::Cap(strike))
                    .unwrap()
                    .with_discount_curve("DISCOUNT");
                let what = format!("{name} {length} {strike}");
                close(cap.npv(&market).unwrap(), num(price), 1e-13, &what);
                compared += 1;
            }
        }
        // With a cap for every period, there is only one answer.
        if let Some(solved) = case["solved"].as_array() {
            for node in solved {
                for (&strike, expected) in strikes.iter().zip(list(&node[1])) {
                    let found = market.caplet_volatility(Euribor6M, date(&node[0]), strike, 0.02);
                    let what = format!("{name} {} {strike}", node[0]);
                    close(found.unwrap(), num(expected), 1e-9, &what);
                    compared += 1;
                }
            }
        }
    }
    assert_eq!(compared, 3 * 2 * 45 + 2 * 208);
}

#[test]
fn caps_return_their_quotes() {
    for index in [RateIndex::from(Estr), Sofr.into(), Euribor3M.into()] {
        for falling in [false, true] {
            for whole in [false, true] {
                for included in [false, true] {
                    let mut quotes = CapQuotes::by_strike(index, &smiles())
                        .unwrap()
                        .with_first_period(included)
                        .with_discount_curve("ESTR");
                    if falling {
                        quotes = quotes.with_falling_quotes();
                    }
                    if whole {
                        quotes = quotes.with_whole_periods();
                    }
                    let overnight = index != Euribor3M.into();
                    if overnight {
                        quotes = quotes.with_payment_lag(2);
                    }
                    let market = base().with_cap_quotes(quotes).unwrap();
                    for (length, smile) in smiles() {
                        for (strike, quote) in smile {
                            let cap = |strike| {
                                let limits = RateLimits::Cap(strike);
                                let mut cap = CapFloor::new(index, today(), length, limits)
                                    .unwrap()
                                    .with_first_period(included)
                                    .unwrap()
                                    .with_discount_curve("ESTR");
                                if overnight {
                                    cap = cap.with_payment_lag(2).unwrap();
                                }
                                cap
                            };
                            let strike = match strike {
                                Rate(rate) => rate,
                                AtTheMoney => cap(0.0).price(&market).unwrap().fair_rate.unwrap(),
                            };
                            let cap = cap(strike);
                            let price = cap.npv(&market).unwrap();
                            let kind = VolatilityKind::Normal;
                            let found = if falling {
                                cap.implied_falling_volatility(&market, price, kind)
                            } else {
                                cap.implied_volatility(&market, price, kind)
                            };
                            close(found.unwrap(), quote, 1e-11, &format!("{index} {length}"));
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn volatility_is_level_between_caps() {
    let quotes =
        CapQuotes::at_the_money(Euribor3M, &[(tenor("1Y"), 0.006), (tenor("3Y"), 0.008)]).unwrap();
    let market = base().with_cap_quotes(quotes).unwrap();
    let cap = CapFloor::new(Euribor3M, today(), tenor("3Y"), RateLimits::Cap(0.03)).unwrap();
    let caplets = cap.price(&market).unwrap().caplets;
    let found: Vec<f64> = caplets
        .iter()
        .map(|c| {
            market
                .caplet_volatility(Euribor3M, c.last_fixing, 0.03, c.forward)
                .unwrap()
        })
        .collect();
    assert_eq!(found.len(), 11);
    assert!(found[..3].iter().all(|v| *v == found[0]));
    assert!(found[3..].iter().all(|v| (v - found[3]).abs() < 1e-16));
    close(found[0], 0.006, 1e-12, "first cap");
    assert!(found[3] > 0.008);
    // Halfway along the ramp between the third and the fourth period.
    let (a, b) = (caplets[2].last_fixing, caplets[3].last_fixing);
    let middle = a.add_days((b.unix_days() - a.unix_days()) / 2).unwrap();
    let between = market
        .caplet_volatility(Euribor3M, middle, 0.03, 0.02)
        .unwrap();
    close(between, (found[0] + found[3]) / 2.0, 3e-5, "ramp");
}

#[test]
fn sensitivities_to_quotes_match_differences() {
    for index in [RateIndex::from(Sofr), Euribor3M.into()] {
        for kind in [
            VolatilityKind::Normal,
            VolatilityKind::Lognormal { shift: 0.02 },
        ] {
            let scale = if kind == VolatilityKind::Normal {
                1.0
            } else {
                20.0
            };
            let mut rows = smiles();
            for quote in rows.iter_mut().flat_map(|r| &mut r.1) {
                quote.1 *= scale;
            }
            let quotes = CapQuotes::by_strike(index, &rows)
                .unwrap()
                .with_kind(kind)
                .unwrap();
            let market = base().with_cap_quotes(quotes.with_extrapolation()).unwrap();
            let start = Date::new(2026, 7, 9).unwrap();
            let limits = RateLimits::Collar {
                cap: 0.041,
                floor: 0.024,
            };
            let option = CapFloor::starting(index, start, tenor("8Y"), limits).unwrap();
            let slopes = option.volatility_sensitivities(&market).unwrap();
            let given = market.caplet_volatility_quotes(index).unwrap();
            assert_eq!(slopes.len(), given.len());
            assert_eq!(given[2].0, "1Y ATM");
            assert_eq!(given[4].0, "2Y 0.02");
            let step = 1e-5 * scale;
            for (i, slope) in slopes.iter().enumerate() {
                let moved = |by: f64| {
                    let mut values: Vec<f64> = given.iter().map(|q| q.1).collect();
                    values[i] += by;
                    let market = market
                        .with_caplet_volatility_quotes(index, &values)
                        .unwrap();
                    option.npv(&market).unwrap()
                };
                let expected = (moved(step) - moved(-step)) / (2.0 * step);
                close(*slope, expected, 2e-5, &given[i].0);
            }
            assert!(slopes.iter().any(|s| s.abs() > 1e-3));
        }
    }
}

#[test]
fn a_change_of_curve_solves_quotes_again() {
    let quotes = CapQuotes::by_strike(Sofr, &smiles())
        .unwrap()
        .with_discount_curve("ESTR");
    let market = base().with_cap_quotes(quotes).unwrap();
    let cap = CapFloor::new(Sofr, today(), tenor("5Y"), RateLimits::Cap(0.03))
        .unwrap()
        .with_discount_curve("ESTR");
    let implied = |market: &Market| {
        let price = cap.npv(market).unwrap();
        cap.implied_volatility(market, price, VolatilityKind::Normal)
            .unwrap()
    };
    close(implied(&market), 0.0087, 1e-11, "before");
    for curve in ["SOFR", "ESTR"] {
        let moved = market.with_quote(curve, "5Y", 0.031).unwrap();
        close(implied(&moved), 0.0087, 1e-11, curve);
    }
    // A change of quotes moves whole caps by as much.
    let moved = market.with_caplet_volatility_shift(Sofr, 0.001).unwrap();
    close(implied(&moved), 0.0097, 1e-11, "shift");
    // The first rate is no option any more once it is fixed.
    let quotes = CapQuotes::by_strike(Euribor3M, &smiles())
        .unwrap()
        .with_first_period(true);
    let market = base().with_cap_quotes(quotes).unwrap();
    let first = CapFloor::new(Euribor3M, today(), tenor("1Y"), RateLimits::Cap(0.03))
        .unwrap()
        .with_first_period(true)
        .unwrap();
    for market in [
        market.clone(),
        market.with_fixings(Euribor3M, &[(today(), 0.024)]).unwrap(),
    ] {
        let price = first.npv(&market).unwrap();
        let found = first
            .implied_volatility(&market, price, VolatilityKind::Normal)
            .unwrap();
        close(found, 0.0071, 1e-11, "fixed");
    }
}

#[test]
fn unusual_quotes_are_reported_and_used() {
    // One-month LIBOR in February 2022, from arXiv 2605.05140, table 2, on another index.
    let quoted = [
        (2, 79.30),
        (3, 111.83),
        (4, 93.10),
        (5, 91.83),
        (6, 94.51),
        (9, 102.25),
        (12, 99.86),
        (24, 60.42),
        (36, 109.15),
        (60, 96.34),
        (84, 84.37),
        (120, 76.90),
        (180, 76.34),
    ];
    let rows = |skip: i32| -> Vec<(Tenor, f64)> {
        let kept = quoted.iter().filter(|q| q.0 != skip);
        kept.map(|&(months, v)| (tenor(&format!("{months}M")), v * 1e-4))
            .collect()
    };
    let market = Market::new(Date::new(2022, 2, 15).unwrap()).with_curve(
        "EURIBOR-1M",
        flat_from(Date::new(2022, 2, 15).unwrap(), 0.015),
    );
    let all = CapQuotes::at_the_money(Euribor1M, &rows(0)).unwrap();
    let all = market.with_cap_quotes(all).unwrap();
    let found = all.unusual_cap_quotes(Euribor1M).unwrap();
    // The paper doubts the first two lengths. The third makes up for the second.
    let expected = [
        ("3M ATM", UnusualQuote::Jump),
        ("24M ATM", UnusualQuote::FallingVariance),
        ("24M ATM", UnusualQuote::Jump),
        ("36M ATM", UnusualQuote::Jump),
    ];
    let expected = expected.map(|(label, why)| (label.to_owned(), why));
    assert_eq!(found, expected);
    let cap = CapFloor::new(
        Euribor1M,
        market.as_of(),
        tenor("24M"),
        RateLimits::Cap(0.015),
    );
    assert!(cap.unwrap().npv(&all).unwrap() > 0.0);
    let rest = CapQuotes::at_the_money(Euribor1M, &rows(24)).unwrap();
    let rest = market.with_cap_quotes(rest).unwrap();
    let found = rest.unusual_cap_quotes(Euribor1M).unwrap();
    assert_eq!(found, [("3M ATM".to_owned(), UnusualQuote::Jump)]);

    let jump = [("1Y", 0.008), ("2Y", 0.005), ("3Y", 0.008), ("5Y", 0.008)];
    let jump: Vec<_> = jump.iter().map(|q| (tenor(q.0), q.1)).collect();
    let quotes = CapQuotes::at_the_money(Euribor3M, &jump).unwrap();
    let market = base().with_cap_quotes(quotes).unwrap();
    let found = market.unusual_cap_quotes(Euribor3M).unwrap();
    assert!(found.contains(&("2Y ATM".to_owned(), UnusualQuote::FallingVariance)));
}

#[test]
fn strikes_can_change_by_period() {
    let data = &data()["changing"];
    let as_of = date(&data["as_of"]);
    let market = Market::new(as_of)
        .with_curve("EURIBOR-6M", flat_from(as_of, num(&data["rate"])))
        .with_caplet_volatility(
            Euribor6M,
            CapletVolatility::flat(num(&data["volatility"])).unwrap(),
        )
        .unwrap();
    let (caps, floors) = (numbers(&data["caps"]), numbers(&data["floors"]));
    let length = tenor(data["tenor"].as_str().unwrap());
    let base = CapFloor::starting(
        Euribor6M,
        date(&data["start"]),
        length,
        RateLimits::Cap(0.0),
    )
    .unwrap()
    .with_notional(num(&data["notional"]))
    .unwrap();
    let cap: Vec<_> = caps.iter().map(|&k| RateLimits::Cap(k)).collect();
    let floor: Vec<_> = floors.iter().map(|&k| RateLimits::Floor(k)).collect();
    let both = caps.iter().zip(&floors);
    let collar: Vec<_> = both
        .map(|(&cap, &floor)| RateLimits::Collar { cap, floor })
        .collect();
    for (name, limits) in [("cap", &cap), ("floor", &floor), ("collar", &collar)] {
        let option = base.clone().with_period_limits(limits).unwrap();
        assert_eq!(option.limits(), limits.as_slice());
        let value = option.price(&market).unwrap();
        close(value.npv, num(&data[name]), 1e-7, name);
        close(option.npv(&market).unwrap(), value.npv, 1e-8, name);
        let vega: f64 = option
            .volatility_sensitivities(&market)
            .unwrap()
            .iter()
            .sum();
        close(vega, value.vega, 1e-6, "vega");
        if name != "collar" {
            let found = option.implied_volatility(&market, value.npv, VolatilityKind::Normal);
            close(found.unwrap(), 0.008, 1e-12, "implied");
        }
    }
    let wrong = base.clone().with_period_limits(&cap[1..]).unwrap_err();
    assert_eq!(wrong.to_string(), "expected strikes for 6 periods, got 5");
    let fixed = base.with_period_limits(&cap).unwrap();
    assert!(fixed.clone().with_first_period(false).is_err());
    assert_eq!(
        fixed
            .with_limits(RateLimits::Cap(0.03))
            .unwrap()
            .limits()
            .len(),
        1
    );
}

#[test]
fn bad_quotes_are_errors() {
    let text = |r: Result<CapQuotes, Error>| r.unwrap_err().to_string();
    let y = |n: i32| tenor(&format!("{n}Y"));
    assert_eq!(text(CapQuotes::at_the_money(Estr, &[])), "no quotes given");
    assert!(text(CapQuotes::at_the_money(Estr, &[(y(1), 0.0)])).contains("more than zero"));
    assert!(text(CapQuotes::at_the_money(Estr, &[(y(1), f64::NAN)])).contains("more than zero"));
    assert!(text(CapQuotes::by_strike(Estr, &[(y(1), vec![])])).contains("no quotes given for 1Y"));
    let twice = vec![(Rate(0.02), 0.01), (Rate(0.02), 0.011)];
    assert!(text(CapQuotes::by_strike(Estr, &[(y(1), twice)])).contains("two quotes at 0.02"));

    let store =
        |q: &[(Tenor, f64)]| base().with_cap_quotes(CapQuotes::at_the_money(Estr, q).unwrap());
    let order = store(&[(y(2), 0.01), (y(1), 0.01)]).unwrap_err();
    assert_eq!(order.to_string(), "lengths must increase, got 1Y after 2Y");
    // Steps and lags that the index does not have.
    let quotes = CapQuotes::at_the_money(Euribor3M, &[(y(1), 0.01)]).unwrap();
    assert!(base().with_cap_quotes(quotes.with_payment_lag(2)).is_err());

    let low = store(&[(y(1), 0.02), (y(2), 0.001)]).unwrap();
    let cap = CapFloor::new(Estr, today(), y(2), RateLimits::Cap(0.02)).unwrap();
    let error = cap.price(&low).unwrap_err().to_string();
    assert!(error.contains("ESTR 2Y ATM quote is too low"), "{error}");

    let given = base()
        .with_caplet_volatility(Estr, CapletVolatility::flat(0.01).unwrap())
        .unwrap();
    assert!(given.unusual_cap_quotes(Estr).is_err());
    assert!(matches!(
        base().unusual_cap_quotes(Estr),
        Err(Error::MissingVolatility(_))
    ));

    let negative = CapQuotes::by_strike(Estr, &[(y(1), vec![(Rate(-0.01), 0.2)])]).unwrap();
    let negative = negative
        .with_kind(VolatilityKind::Lognormal { shift: 0.0 })
        .unwrap();
    let market = base().with_cap_quotes(negative).unwrap();
    let error = market
        .caplet_volatility_surface(Estr)
        .unwrap_err()
        .to_string();
    assert!(error.contains("needs a strike above"), "{error}");
}
