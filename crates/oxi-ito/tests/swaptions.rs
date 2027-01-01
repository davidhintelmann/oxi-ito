// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Swaptions against QuantLib.
//!
//! Cases of QuantLib's `test-suite/swaption.cpp` are under names that start with `quantlib`. Skipped
//! are the cached value of an overnight swaption whose fixed leg has a day count of its own, which
//! `OvernightSwap` does not offer, and the cases on caching and on an exercise calendar other than the
//! index's, for which any expiry date can be given here. Cubes of SABR volatilities in
//! `test-suite/swaptionvolatilitycube.cpp` wait for SABR.
#![allow(clippy::unwrap_used, clippy::panic)]

use oxi_ito::{
    Date, DayCount, DiscountCurve, Error, Instrument, Market, OvernightIndex, OvernightSwap,
    RateIndex, Side, Swaption, SwaptionExpiry, SwaptionSettlement, SwaptionStrike,
    SwaptionVolatility, Tenor, TermIndex, TermIndex::Euribor6M, TermSwap, VolatilityKind,
    price_many,
};
use serde_json::Value;

const SETTLEMENTS: [SwaptionSettlement; 3] = [
    SwaptionSettlement::Delivery,
    SwaptionSettlement::CollateralizedCash,
    SwaptionSettlement::ParYieldCash,
];

fn data() -> Value {
    let text = include_str!("../../../fixtures/swaptions.json");
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["quantlib_version"], "1.44.1");
    file["data"].clone()
}

fn date(v: &Value) -> Date {
    v.as_str().unwrap().parse().unwrap()
}

fn day(text: &str) -> Date {
    text.parse().unwrap()
}

fn tenor(text: &str) -> Tenor {
    text.parse().unwrap()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn list(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap()
}

fn tenors(v: &Value) -> Vec<Tenor> {
    list(v).iter().map(|t| tenor(t.as_str().unwrap())).collect()
}

fn close(found: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (found - expected).abs() <= tolerance,
        "{what}: {found} is not {expected}"
    );
}

fn flat(from: Date, rate: f64) -> DiscountCurve {
    DiscountCurve::flat(from, rate, DayCount::Actual365Fixed).unwrap()
}

fn kind(data: &Value, name: &str) -> VolatilityKind {
    match name {
        "normal" => VolatilityKind::Normal,
        _ => VolatilityKind::Lognormal {
            shift: num(&data["surfaces"][name]["shift"]),
        },
    }
}

/// Volatilities of one kind: the same everywhere, or at the money, with or without smiles.
fn volatility(data: &Value, name: &str, table: bool, smiles: bool) -> SwaptionVolatility {
    let surface = &data["surfaces"][name];
    if !table {
        let volatility = SwaptionVolatility::flat(num(&surface["flat"])).unwrap();
        return volatility.with_kind(kind(data, name)).unwrap();
    }
    let lengths = tenors(&data["lengths"]);
    let rows = tenors(&data["expiries"])
        .into_iter()
        .zip(list(&surface["rows"]));
    let rows: Vec<_> = rows
        .map(|(expiry, row)| {
            let row = lengths.iter().copied().zip(list(row).iter().map(num));
            (expiry.into(), row.collect())
        })
        .collect();
    let volatility = SwaptionVolatility::at_the_money(&rows).unwrap();
    let volatility = volatility.with_kind(kind(data, name)).unwrap();
    if !smiles {
        return volatility;
    }
    let lengths = tenors(&data["smile_lengths"]);
    let expiries = tenors(&data["smile_expiries"]).into_iter();
    let smiles: Vec<_> = expiries
        .zip(list(&surface["spreads"]))
        .map(|(expiry, table)| {
            let table = lengths.iter().zip(list(table)).map(|(length, row)| {
                let row = list(&data["offsets"]).iter().zip(list(row));
                let row = row.filter(|(offset, _)| num(offset) != 0.0);
                let row = row.map(|(k, v)| (SwaptionStrike::FromForward(num(k)), num(v)));
                (*length, row.collect())
            });
            (expiry.into(), table.collect())
        })
        .collect();
    volatility.with_smiles(&smiles).unwrap()
}

fn base(data: &Value) -> Market {
    let as_of = date(&data["as_of"]);
    let curves = data["curves"].as_object().unwrap().iter();
    curves.fold(Market::new(as_of), |market, (name, rate)| {
        market.with_curve(name, flat(as_of, num(rate)))
    })
}

#[test]
fn volatilities_match_quantlib() {
    let data = data();
    for name in ["normal", "lognormal", "shifted"] {
        let market = |smiles| {
            let volatility = volatility(&data, name, true, smiles);
            base(&data)
                .with_swaption_volatility(Euribor6M, volatility)
                .unwrap()
        };
        let (plain, smiling) = (market(false), market(true));
        for check in list(&data["surfaces"][name]["checks"]) {
            let (expiry, length) = (date(&check[0]), tenor(check[1].as_str().unwrap()));
            let forward = num(&check[2]);
            let expected: Vec<f64> = list(&check[3]).iter().map(num).collect();
            let at = |market: &Market, distance: f64| {
                let strike = forward + distance;
                let found = market.swaption_volatility(Euribor6M, expiry, length, strike, forward);
                found.unwrap()
            };
            close(at(&plain, 0.0), expected[0], 1e-15, name);
            for (i, distance) in [-0.0072, 0.0, 0.0031].into_iter().enumerate() {
                close(at(&smiling, distance), expected[i + 1], 1e-14, name);
            }
        }
    }
}

fn side(receive: bool) -> Side {
    if receive {
        Side::ReceiveFixed
    } else {
        Side::PayFixed
    }
}

fn from_case(case: &Value) -> Swaption {
    let (start, length) = (date(&case["start"]), tenor(case["tenor"].as_str().unwrap()));
    let side = side(case["receive"].as_bool().unwrap());
    let (rate, spread) = (num(&case["rate"]), num(&case["spread"]));
    let expiry = date(&case["expiry"]);
    match case["index"].as_str().unwrap().parse().unwrap() {
        RateIndex::Term(index) => {
            let swap = TermSwap::starting(index, start, length)
                .and_then(|s| s.with_fixed_rate(rate))
                .and_then(|s| s.with_spread(spread))
                .and_then(|s| s.with_notional(1e6))
                .unwrap();
            Swaption::new(swap.with_side(side).with_discount_curve("ESTR"), expiry)
        }
        RateIndex::Overnight(index) => {
            let lag = i32::try_from(case["payment_lag"].as_i64().unwrap()).unwrap();
            let swap = OvernightSwap::starting(index, start, length)
                .and_then(|s| s.with_fixed_rate(rate))
                .and_then(|s| s.with_spread(spread))
                .and_then(|s| s.with_notional(1e6))
                .and_then(|s| s.with_payment_lag(lag))
                .unwrap();
            Swaption::new(swap.with_side(side), expiry)
        }
        _ => panic!("no such index"),
    }
    .unwrap()
}

#[test]
fn swaptions_match_quantlib() {
    let data = data();
    let base = base(&data);
    let mut count = 0;
    for case in list(&data["cases"]) {
        let option = from_case(case);
        for expected in list(&case["values"]) {
            let name = expected["kind"].as_str().unwrap();
            let smile = expected["smile"].as_bool().unwrap();
            let settlement = match expected["settlement"].as_str().unwrap() {
                "delivery" => SETTLEMENTS[0],
                "cash" => SETTLEMENTS[1],
                _ => SETTLEMENTS[2],
            };
            let index = option.swap().index();
            let market = base
                .with_swaption_volatility(index, volatility(&data, name, smile, smile))
                .unwrap();
            let option = option.clone().with_settlement(settlement);
            let value = option.price(&market).unwrap();
            let what = format!("{case} {name} {settlement:?}");
            let same = |found: f64, key: &str, tolerance: f64| {
                close(
                    found,
                    num(&expected[key]),
                    tolerance,
                    &format!("{key} {what}"),
                );
            };
            same(value.forward.unwrap(), "forward", 1e-14);
            same(value.strike, "strike", 1e-15);
            same(value.annuity, "annuity", 1e-6);
            same(value.npv, "npv", 1e-6);
            same(value.vega, "vega", 1e-4);
            if settlement != SwaptionSettlement::ParYieldCash {
                same(value.delta, "delta", 1e-4);
            }
            close(option.npv(&market).unwrap(), value.npv, 1e-8, "batch");
            count += 1;
        }
    }
    assert!(count > 600, "{count}");
}

/// QuantLib's own market: 5% from the spot date.
fn quantlib_market(today: &str, settlement: &str, kind: VolatilityKind, level: f64) -> Market {
    let volatility = SwaptionVolatility::flat(level).unwrap();
    Market::new(day(today))
        .with_curve("EURIBOR-6M", flat(day(settlement), 0.05))
        .with_swaption_volatility(Euribor6M, volatility.with_kind(kind).unwrap())
        .unwrap()
}

const BLACK: VolatilityKind = VolatilityKind::Lognormal { shift: 0.0 };
const EXPIRIES: [&str; 6] = ["1Y", "2Y", "3Y", "5Y", "7Y", "10Y"];
const LENGTHS: [&str; 8] = ["1Y", "2Y", "3Y", "5Y", "7Y", "10Y", "15Y", "20Y"];

#[test]
fn quantlib_cached_value() {
    let market = quantlib_market("2002-03-13", "2002-03-15", BLACK, 0.20);
    let calendar = RateIndex::from(Euribor6M).calendar();
    // Its expiry is counted from the spot date.
    let (expiry, start) = Swaption::dates(Euribor6M, day("2002-03-15"), tenor("5Y")).unwrap();
    assert_eq!(start, calendar.add_business_days(expiry, 2).unwrap());
    let swap = TermSwap::starting(Euribor6M, start, tenor("10Y")).unwrap();
    let option = Swaption::new(swap.with_fixed_rate(0.06).unwrap(), expiry).unwrap();
    close(option.npv(&market).unwrap(), 0.036421429684, 1e-12, "npv");
}

/// Calls `check` for every expiry, length and side that QuantLib tests.
fn each(today: Date, check: impl Fn(Swaption, Side)) {
    for expiry in EXPIRIES {
        for length in LENGTHS {
            for side in [Side::ReceiveFixed, Side::PayFixed] {
                let option =
                    Swaption::from_tenors(Euribor6M, today, tenor(expiry), tenor(length)).unwrap();
                check(option.with_side(side), side);
            }
        }
    }
}

fn with_spread(option: &Swaption, rate: f64, spread: f64) -> Swaption {
    let swap = TermSwap::starting(
        Euribor6M,
        option.swap().fixed_schedule().dates()[0],
        tenor("5Y"),
    );
    let swap = swap.unwrap().with_side(option.swap().side());
    let swap = swap
        .with_spread(spread)
        .and_then(|s| s.with_fixed_rate(rate));
    Swaption::new(swap.unwrap(), option.expiry()).unwrap()
}

#[test]
fn quantlib_strikes_and_spreads() {
    let market = quantlib_market("2026-03-16", "2026-03-18", BLACK, 0.20);
    for settlement in [SETTLEMENTS[0], SETTLEMENTS[2]] {
        each(market.as_of(), |option, side| {
            let sign = if side == Side::PayFixed { 1.0 } else { -1.0 };
            let option = option.with_settlement(settlement);
            let values = [0.03, 0.04, 0.05, 0.06, 0.07].map(|rate| {
                let option = option.clone().with_fixed_rate(rate).unwrap();
                option.npv(&market).unwrap()
            });
            assert!(values.windows(2).all(|w| sign * (w[0] - w[1]) > 0.0));

            let mut last = None;
            for spread in [-0.002, -0.001, 0.0, 0.001, 0.002] {
                let spreading = with_spread(&option, 0.06, spread).with_settlement(settlement);
                let value = spreading.price(&market).unwrap();
                // A swap without spread whose fixed rate makes up for it.
                let same = with_spread(&option, value.strike, 0.0).with_settlement(settlement);
                close(same.npv(&market).unwrap(), value.npv, 1e-6, "spread");
                assert!(last.is_none_or(|last| sign * (value.npv - last) > 0.0));
                last = Some(value.npv);
            }
        });
    }
}

#[test]
fn quantlib_cash_settlement() {
    // The values of both settlements are in the ratio of their annuities.
    let market = quantlib_market("2026-03-16", "2026-03-18", BLACK, 0.20);
    each(market.as_of(), |option, _| {
        let option = option.with_fixed_rate(0.06).unwrap();
        let [delivery, cash, par] = SETTLEMENTS.map(|settlement| {
            let option = option.clone().with_settlement(settlement);
            option.price(&market).unwrap()
        });
        assert_eq!(delivery, cash);
        let forward = delivery.forward.unwrap();
        // One curve at the swap rate gives the annuity of the par yield.
        let start = option.swap().fixed_schedule().dates()[0];
        let at_start = market.curve("EURIBOR-6M").unwrap().discount(start).unwrap();
        let day_count = DayCount::Thirty360;
        let annuity: f64 = option
            .swap()
            .fixed_schedule()
            .periods()
            .map(|(from, to)| {
                let years = day_count.year_fraction(start, to);
                day_count.year_fraction(from, to) * oxi_ito_math::powf(1.0 + forward, -years)
            })
            .sum();
        close(par.annuity, annuity * at_start, 1e-12, "annuity");
        let ratio = (par.npv / delivery.npv, par.annuity / delivery.annuity);
        close(ratio.0, ratio.1, 1e-10, "ratio");
    });
}

#[test]
fn quantlib_vega_and_delta() {
    for (kind, scale) in [(BLACK, 1.0), (VolatilityKind::Normal, 0.04)] {
        for level in [0.01, 0.20, 0.30, 0.70, 0.90] {
            let today = day("2026-03-16");
            let at = |forecast: f64, level: f64| {
                let volatility = SwaptionVolatility::flat(level).unwrap();
                Market::new(today)
                    .with_curve("EURIBOR-6M", flat(today, forecast))
                    .with_curve("ESTR", flat(today, 0.03))
                    .with_swaption_volatility(Euribor6M, volatility.with_kind(kind).unwrap())
                    .unwrap()
            };
            let level = scale * level;
            let market = at(0.05, level);
            let (high, low) = (at(0.05 + 1e-5, level), at(0.05 - 1e-5, level));
            let (more, less) = (at(0.05, level + 1e-6), at(0.05, level - 1e-6));
            each(today, |option, _| {
                for (rate, settlement) in [(0.03, SETTLEMENTS[0]), (0.055, SETTLEMENTS[2])] {
                    let option = option
                        .clone()
                        .with_discount_curve("ESTR")
                        .with_settlement(settlement)
                        .with_fixed_rate(rate)
                        .unwrap();
                    let value = option.price(&market).unwrap();
                    let (up, down) = (option.price(&high).unwrap(), option.price(&low).unwrap());
                    let step = up.forward.unwrap() - down.forward.unwrap();
                    let size = value.annuity;
                    close(
                        value.delta,
                        (up.npv - down.npv) / step,
                        2e-6 * size,
                        "delta",
                    );
                    let steepest = size * (1.0 + value.gamma.abs() / size);
                    close(
                        value.gamma,
                        (up.delta - down.delta) / step,
                        3e-4 * steepest,
                        "gamma",
                    );
                    let vega = (option.npv(&more).unwrap() - option.npv(&less).unwrap()) / 2e-6;
                    close(
                        value.vega,
                        vega,
                        1e-6 * size * (1.0 + value.vega / size),
                        "vega",
                    );
                }
            });
        }
    }
}

#[test]
fn quantlib_implied_volatility() {
    for (kind, scale) in [(BLACK, 1.0), (VolatilityKind::Normal, 0.05)] {
        for level in [0.01, 0.05, 0.10, 0.20, 0.30, 0.70, 0.90] {
            let level = scale * level;
            let market = quantlib_market("2026-03-16", "2026-03-18", kind, level);
            for settlement in [SETTLEMENTS[0], SETTLEMENTS[2]] {
                each(market.as_of(), |option, _| {
                    for rate in [0.02, 0.05, 0.07] {
                        let option = option.clone().with_settlement(settlement);
                        // Sold, so that price and notional are negative.
                        let option = option
                            .with_fixed_rate(rate)
                            .and_then(|o| o.with_notional(-1e4))
                            .unwrap();
                        let price = option.npv(&market).unwrap();
                        let found = option.implied_volatility(&market, price, kind).unwrap();
                        if (found - level).abs() > 1e-8 {
                            // Deep in the money the price may not depend on volatility.
                            let other = quantlib_market("2026-03-16", "2026-03-18", kind, found);
                            close(option.npv(&other).unwrap(), price, 1e-8, "price");
                        }
                    }
                });
            }
        }
    }
}

/// Curves from quotes, and volatilities with smiles.
fn quoted(kind: VolatilityKind) -> Market {
    let level = |v: f64| match kind {
        VolatilityKind::Normal => v,
        VolatilityKind::Lognormal { shift } => v / (0.027 + shift),
        _ => panic!("no such kind"),
    };
    let points = |k: f64| SwaptionStrike::FromForward(k * 1e-4);
    let row = |v: f64| {
        vec![
            (tenor("2Y"), level(v)),
            (tenor("5Y"), level(v - 0.0002)),
            (tenor("10Y"), level(v - 0.0005)),
        ]
    };
    let smile = |v: f64| {
        vec![
            (points(-100.0), level(v)),
            (points(-50.0), level(0.4 * v)),
            (points(50.0), level(0.2 * v)),
            (points(100.0), level(0.7 * v)),
        ]
    };
    let volatility = SwaptionVolatility::at_the_money(&[
        (tenor("1Y").into(), row(0.0081)),
        (tenor("5Y").into(), row(0.0077)),
        (day("2036-03-17").into(), row(0.0069)),
    ])
    .and_then(|v| {
        v.with_smiles(&[
            (tenor("1Y").into(), vec![(tenor("5Y"), smile(0.0010))]),
            (
                tenor("10Y").into(),
                vec![(tenor("2Y"), smile(0.0008)), (tenor("10Y"), smile(0.0006))],
            ),
        ])
    })
    .and_then(|v| v.with_kind(kind))
    .unwrap();
    let rates = |k: f64| -> Vec<(SwaptionStrike, f64)> {
        [(0.01, 0.0012), (0.02, 0.0), (0.03, 0.0003), (0.05, 0.002)]
            .map(|(strike, v)| (SwaptionStrike::Rate(strike), level(k + v)))
            .to_vec()
    };
    let by_rate = SwaptionVolatility::by_strike(&[
        (tenor("1Y").into(), vec![(tenor("5Y"), rates(0.0080))]),
        (
            tenor("10Y").into(),
            vec![(tenor("2Y"), rates(0.0070)), (tenor("10Y"), rates(0.0072))],
        ),
    ])
    .and_then(|v| v.with_kind(kind))
    .unwrap();
    Market::new(day("2026-03-16"))
        .with_ois_curve(
            OvernightIndex::Estr,
            &[("1Y", 0.0201), ("5Y", 0.0229), ("20Y", 0.0262)],
        )
        .and_then(|m| {
            let quotes = [("DEP-6M", 0.0213), ("5Y", 0.0245), ("20Y", 0.0278)];
            m.with_term_curve(Euribor6M, "ESTR", &quotes)
        })
        .and_then(|m| m.with_swaption_volatility(Euribor6M, volatility))
        .and_then(|m| m.with_swaption_volatility(OvernightIndex::Estr, by_rate))
        .unwrap()
}

/// Options on both kinds of swap, in and out of the money, with every settlement.
fn options(market: &Market) -> Vec<Swaption> {
    let today = market.as_of();
    let mut all = Vec::new();
    for (i, settlement) in SETTLEMENTS.into_iter().enumerate() {
        let (expiry, start) = Swaption::dates(Euribor6M, today, tenor("3Y")).unwrap();
        for spread in [0.0, 0.0015] {
            let swap = TermSwap::starting(Euribor6M, start, tenor("7Y"))
                .and_then(|s| s.with_spread(spread))
                .and_then(|s| s.with_fixed_rate(0.024 + 0.006 * i as f64))
                .and_then(|s| s.with_notional(1e6))
                .unwrap()
                .with_side(side(i == 1))
                .with_discount_curve("ESTR");
            let option = Swaption::new(swap, expiry).unwrap();
            let option = option.with_settlement(settlement);
            all.push(option.at_the_money(market).unwrap());
            all.push(option);
        }
        let (expiry, start) = Swaption::dates(OvernightIndex::Estr, today, tenor("2Y")).unwrap();
        for rate in [0.0277, 0.03] {
            let swap = OvernightSwap::starting(OvernightIndex::Estr, start, tenor("5Y"))
                .and_then(|s| s.with_payment_lag(1))
                .and_then(|s| s.with_fixed_rate(rate))
                .and_then(|s| s.with_notional(-2e6))
                .unwrap();
            let option = Swaption::new(swap.with_side(side(i == 2)), expiry).unwrap();
            all.push(option.with_settlement(settlement));
        }
    }
    all
}

#[test]
fn sensitivities_match_differences() {
    for kind in [
        VolatilityKind::Normal,
        BLACK,
        VolatilityKind::Lognormal { shift: 0.02 },
    ] {
        let market = quoted(kind);
        for option in options(&market) {
            for curve in ["ESTR", "EURIBOR-6M"] {
                let exact = option.quote_sensitivities(&market, curve).unwrap();
                let quotes = market.quotes(curve).unwrap();
                let scale = option.price(&market).unwrap().annuity.abs();
                for (i, (label, quote)) in quotes.iter().enumerate() {
                    let at = |step: f64| {
                        let moved = market.with_quote(curve, label, quote + step).unwrap();
                        option.npv(&moved).unwrap()
                    };
                    // A kink at the money leaves an error of the order of the step.
                    let step = 1e-7;
                    let found = (at(step) - at(-step)) / (2.0 * step);
                    close(
                        exact[i],
                        found,
                        2e-6 * scale,
                        &format!("{option:?} {curve} {label}"),
                    );
                }
            }
            let index = option.swap().index();
            let exact = option.volatility_sensitivities(&market).unwrap();
            let surface = market.swaption_volatility_surface(index).unwrap();
            let quotes: Vec<f64> = surface.quotes().iter().map(|q| q.1).collect();
            let scale = exact.iter().fold(0.0f64, |a, b| a.max(b.abs()));
            let step = 1e-4 * quotes[0];
            for i in 0..quotes.len() {
                let at = |step: f64| {
                    let mut moved = quotes.clone();
                    moved[i] += step;
                    let moved = market.with_swaption_volatility_quotes(index, &moved);
                    option.npv(&moved.unwrap()).unwrap()
                };
                let found = (at(step) - at(-step)) / (2.0 * step);
                close(exact[i], found, 1e-6 * scale, "volatility");
            }
            let sum: f64 = exact[..surface.quotes().len().min(9)].iter().sum();
            if index == Euribor6M.into() {
                let vega = option.price(&market).unwrap().vega;
                close(sum, vega, 1e-9 * vega.abs(), "sum over the table");
            }
        }
    }
}

#[test]
fn relations_hold() {
    let market = quoted(VolatilityKind::Normal);
    let options = options(&market);
    let batch = price_many(&options, &market).unwrap();
    for (option, npv) in options.iter().zip(batch) {
        let value = option.price(&market).unwrap();
        close(npv, value.npv, 1e-8, "batch");
        // Paying less receiving is the swap itself.
        let other = match option.swap().side() {
            Side::PayFixed => Side::ReceiveFixed,
            Side::ReceiveFixed => Side::PayFixed,
        };
        let sign = if other == Side::ReceiveFixed {
            1.0
        } else {
            -1.0
        };
        let other = option.clone().with_side(other).npv(&market).unwrap();
        let swap = value.annuity * (value.forward.unwrap() - value.strike);
        close(sign * (value.npv - other), swap, 1e-8, "parity");
        let found = option
            .implied_volatility(&market, value.npv, VolatilityKind::Normal)
            .unwrap();
        close(found, value.volatility, 1e-12, "implied volatility");
        let start = option.swap().fixed_schedule().dates()[0];
        let discount = market.curve(option.swap().discount_curve()).unwrap();
        let later = value.forward_premium * discount.discount(start).unwrap();
        close(later, value.npv, 1e-8, "premium");
    }
    // At the money, both sides are worth the same, with a spread or without.
    for option in [&options[0], &options[2]] {
        let value = option.price(&market).unwrap();
        close(value.strike, value.forward.unwrap(), 1e-15, "strike");
    }
}

#[test]
fn volatility_follows_expiry_and_length() {
    let market = quoted(VolatilityKind::Normal);
    let at = |expiry: &str, length: &str, strike: f64| {
        market
            .swaption_volatility(Euribor6M, day(expiry), tenor(length), strike, 0.03)
            .unwrap()
    };
    close(at("2027-03-16", "5Y", 0.03), 0.0079, 1e-16, "quote");
    close(
        at("2026-06-16", "1Y", 0.03),
        0.0081,
        1e-16,
        "before the first",
    );
    close(
        at("2027-03-16", "42M", 0.03),
        0.0080,
        1e-16,
        "between lengths",
    );
    close(
        at("2027-03-16", "5Y", 0.0325),
        0.0079 + 0.0001,
        1e-15,
        "smile",
    );
    close(
        at("2027-03-16", "5Y", 0.09),
        0.0079 + 0.0007,
        1e-15,
        "far out",
    );
    close(
        at("2027-03-16", "10Y", 0.02),
        0.0076 + 0.0010,
        1e-15,
        "smile of 5Y",
    );

    let surface = market.swaption_volatility_surface(Euribor6M).unwrap();
    let labels: Vec<String> = surface.quotes().into_iter().map(|q| q.0).collect();
    assert_eq!(labels.len(), 9 + 12);
    assert_eq!(labels[0], "1Y 2Y ATM");
    assert_eq!(labels[8], "2036-03-17 10Y ATM");
    assert_eq!(labels[9], "1Y 5Y ATM-100 SMILE");
    let moved = market
        .with_swaption_volatility_shift(Euribor6M, 1e-4)
        .unwrap();
    let moved = moved
        .swaption_volatility(Euribor6M, day("2027-03-16"), tenor("5Y"), 0.0325, 0.03)
        .unwrap();
    close(moved, 0.0081, 1e-15, "shift");

    for text in ["ATM", "ATM+50", "ATM-12.5", "ATM+35"] {
        let strike: SwaptionStrike = text.parse().unwrap();
        assert_eq!(strike.to_string(), text);
    }
    assert!("ATM50".parse::<SwaptionStrike>().is_err());
    assert!("50".parse::<SwaptionStrike>().is_err());
}

#[test]
fn expiry_ends_the_option() {
    let today = day("2026-03-16");
    let swap = TermSwap::starting(Euribor6M, day("2026-03-18"), tenor("5Y"))
        .and_then(|s| s.with_fixed_rate(0.02))
        .and_then(|s| s.with_notional(1e6))
        .unwrap();
    // No volatility is needed on the day itself.
    let market = Market::new(today).with_curve("EURIBOR-6M", flat(today, 0.025));
    let value = swap.price(&market).unwrap();
    let option = Swaption::new(swap.clone(), today).unwrap();
    let found = option.price(&market).unwrap();
    close(found.npv, value.npv, 1e-8, "intrinsic");
    assert_eq!((found.vega, found.volatility), (0.0, 0.0));
    close(found.delta, found.annuity, 1e-8, "delta");
    let other = option.clone().with_side(Side::ReceiveFixed);
    assert_eq!(other.npv(&market).unwrap(), 0.0);
    let error = option.implied_volatility(&market, value.npv, VolatilityKind::Normal);
    assert!(matches!(error, Err(Error::OutOfRange(_))));

    let later = Market::new(day("2026-03-17")).with_curve("EURIBOR-6M", flat(today, 0.025));
    let found = option.price(&later).unwrap();
    assert_eq!((found.npv, found.forward), (0.0, None));
    assert_eq!(option.npv(&later).unwrap(), 0.0);
}

#[test]
fn mistakes_are_reported() {
    let invalid = |r: Result<SwaptionVolatility, Error>| {
        let Err(Error::InvalidInput(text)) = r else {
            panic!("expected an error, got {r:?}");
        };
        text
    };
    let (one, ten) = (tenor("1Y"), tenor("10Y"));
    let atm = SwaptionStrike::AT_THE_MONEY;
    let rate = SwaptionStrike::Rate(0.03);
    invalid(SwaptionVolatility::flat(-0.1));
    invalid(SwaptionVolatility::at_the_money(&[]));
    invalid(SwaptionVolatility::at_the_money(&[(one.into(), vec![])]));
    let text = invalid(SwaptionVolatility::at_the_money(&[(
        one.into(),
        vec![(ten, 0.008), (one, 0.008)],
    )]));
    assert!(text.contains("10Y comes before 1Y"), "{text}");
    invalid(SwaptionVolatility::at_the_money(&[(
        one.into(),
        vec![(tenor("2W"), 0.008)],
    )]));
    let text = invalid(SwaptionVolatility::by_strike(&[(
        one.into(),
        vec![(ten, vec![(atm, 0.008), (rate, 0.008)])],
    )]));
    assert!(text.contains("all distances"), "{text}");
    let table = SwaptionVolatility::at_the_money(&[
        (one.into(), vec![(ten, 0.008)]),
        (tenor("5Y").into(), vec![(ten, 0.007)]),
    ])
    .unwrap();
    let smile = |strike: SwaptionStrike, v: f64| {
        let smile = vec![(ten, vec![(strike, v)])];
        table.clone().with_smiles(&[(one.into(), smile)])
    };
    invalid(smile(atm, 0.0));
    invalid(smile(rate, 0.0));

    let today = day("2026-03-16");
    let market = Market::new(today)
        .with_curve("EURIBOR-6M", flat(today, 0.025))
        .with_swaption_volatility(Euribor6M, table.clone())
        .unwrap();
    let option = |expiry: &str, length: &str| {
        Swaption::from_tenors(Euribor6M, today, tenor(expiry), tenor(length))
            .and_then(|o| o.with_fixed_rate(0.025))
            .unwrap()
    };
    for late in [option("6Y", "10Y"), option("2Y", "11Y")] {
        let error = late.price(&market).unwrap_err();
        assert!(matches!(error, Error::OutOfRange(_)), "{error}");
        let wide = table.clone().with_extrapolation();
        let wide = market.with_swaption_volatility(Euribor6M, wide).unwrap();
        assert!(late.npv(&wide).unwrap() > 0.0);
    }
    // Strikes so low that the smile makes volatility negative.
    let falling = smile(SwaptionStrike::FromForward(-0.01), -0.009).unwrap();
    let falling = market.with_swaption_volatility(Euribor6M, falling).unwrap();
    let low = option("1Y", "10Y").with_fixed_rate(0.01).unwrap();
    let error = low.price(&falling).unwrap_err().to_string();
    assert!(error.contains("negative"), "{error}");

    let past: SwaptionExpiry = day("2026-03-16").into();
    let past = SwaptionVolatility::at_the_money(&[(past, vec![(ten, 0.008)])]).unwrap();
    assert!(market.with_swaption_volatility(Euribor6M, past).is_err());
    let missing = Swaption::from_tenors(TermIndex::Euribor3M, today, one, one).unwrap();
    let curve = market.with_curve("EURIBOR-3M", flat(today, 0.025));
    let error = missing.price(&curve).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the market has no volatility for \"swaps on EURIBOR-3M\""
    );
    let swap = TermSwap::starting(Euribor6M, today, one).unwrap();
    assert!(Swaption::new(swap, day("2026-03-17")).is_err());
    let two = TermSwap::starting(Euribor6M, day("2027-03-18"), ten)
        .and_then(|s| s.with_fixed_step(tenor("2Y")))
        .unwrap();
    let two = Swaption::new(two, day("2027-03-16")).unwrap();
    let par = two
        .clone()
        .with_settlement(SwaptionSettlement::ParYieldCash);
    assert!(two.npv(&market).is_ok());
    assert!(matches!(par.npv(&market), Err(Error::Unsupported(_))));
}
