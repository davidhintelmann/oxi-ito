// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/gsr.cpp
// Copyright (C) 2013 Peter Caspers
// Copyright (C) 2026 Kyrylo Protsenko
// Other cases read their expected values from fixtures/hull_white.json.

//! The Hull-White model against QuantLib and against numerical integration.
//!
//! Cases of QuantLib's suites left out, with the reason:
//!
//! - of `testGsrModel`, simulated paths of the state, and the numerical method for swaptions
//!   against closed forms: this model has only closed forms, and the fixtures compare them with
//!   QuantLib's
//! - `testSwaps` of `shortratemodels.cpp`: values swaps on a tree, which needs no model here
//! - `testFuturesConvexityBias` is a unit test in `hull_white.rs`, and the cached calibrations are
//!   in `tests/hull_white_fit.rs`
#![allow(clippy::disallowed_methods, clippy::unwrap_used, clippy::panic)]

use oxi_ito::{
    CapFloor, Date, DayCount, DiscountCurve, Error, HullWhite, HullWhiteOption, HullWhiteValue,
    Market, OptionKind, OvernightAccrual, OvernightIndex, OvernightSwap, RateFuture, RateIndex,
    RateLimits, RateSwap, Side, Swaption, SwaptionSettlement, Tenor, TermIndex::Euribor6M,
    TermSwap, black_price,
};
use serde_json::Value;

const NOTIONAL: f64 = 1e6;

fn data() -> Value {
    let text = include_str!("../../../fixtures/hull_white.json");
    let file: Value = serde_json::from_str(text).unwrap();
    assert_eq!(file["quantlib_version"], "1.44.1");
    file["data"].clone()
}

fn day(text: &str) -> Date {
    text.parse().unwrap()
}

fn date(v: &Value) -> Date {
    day(v.as_str().unwrap())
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

fn close(found: f64, expected: f64, tolerance: f64, what: &str) {
    assert!(
        (found - expected).abs() <= tolerance,
        "{what}: {found} is not {expected}"
    );
}

/// QuantLib takes a reversion of almost zero for zero.
fn reversion(v: &Value) -> f64 {
    let speed = num(v);
    if speed < 1e-8 { 0.0 } else { speed }
}

fn nodes(data: &Value, shift: f64) -> DiscountCurve {
    let start = date(&data["as_of"]);
    let years = |d: Date| DayCount::Actual365Fixed.year_fraction(start, d);
    let one = |n: &Value| {
        (
            date(&n[0]),
            num(&n[1]) * (-shift * years(date(&n[0]))).exp(),
        )
    };
    let nodes: Vec<_> = list(&data["nodes"]).iter().map(one).collect();
    DiscountCurve::from_nodes(&nodes, DayCount::Actual365Fixed).unwrap()
}

/// One curve for payments and overnight rates and another for EURIBOR, both moved by `shift`.
fn market(data: &Value, shift: f64) -> Market {
    let as_of = date(&data["as_of"]);
    let day_count = DayCount::Actual365Fixed;
    let other = DiscountCurve::flat(as_of, num(&data["forecast"]) + shift, day_count).unwrap();
    Market::new(as_of)
        .with_curve("SOFR", nodes(data, shift))
        .with_curve("EURIBOR-6M", other)
}

fn swaption(case: &Value) -> Swaption {
    let (start, length) = (date(&case["start"]), tenor(case["tenor"].as_str().unwrap()));
    let swap: RateSwap = if case["index"] == "EURIBOR-6M" {
        let swap = TermSwap::starting(Euribor6M, start, length).unwrap();
        swap.with_discount_curve("SOFR").into()
    } else {
        let lag = case["payment_lag"].as_i64().unwrap_or(0) as i32;
        let swap = OvernightSwap::starting(OvernightIndex::Sofr, start, length).unwrap();
        swap.with_payment_lag(lag).unwrap().into()
    };
    let side = match case["receive"].as_bool().unwrap() {
        true => Side::ReceiveFixed,
        false => Side::PayFixed,
    };
    Swaption::new(swap, date(&case["expiry"]))
        .unwrap()
        .with_fixed_rate(num(&case["rate"]))
        .unwrap()
        .with_notional(NOTIONAL)
        .unwrap()
        .with_side(side)
}

#[test]
fn bond_options_match_quantlib() {
    let data = data();
    let market = market(&data, 0.0);
    let today = market.as_of();
    for case in list(&data["bonds"]) {
        let model = HullWhite::new(reversion(&case[0]), num(&case[1])).unwrap();
        let after = |v: &Value| today.add_days(v.as_i64().unwrap() as i32).unwrap();
        let dates = (after(&case[2]), after(&case[3]));
        for (kind, expected) in [(OptionKind::Call, &case[5]), (OptionKind::Put, &case[6])] {
            let found = model.bond_option(&market, "SOFR", kind, num(&case[4]), dates);
            close(
                found.unwrap(),
                num(expected),
                1e-14,
                &format!("{kind:?} {case}"),
            );
        }
    }
}

#[test]
fn swaptions_match_quantlib() {
    let data = data();
    let market = market(&data, 0.0);
    for case in list(&data["swaptions"]) {
        let model =
            HullWhite::new(reversion(&case["reversion"]), num(&case["volatility"])).unwrap();
        let found = model.price(&swaption(case), &market).unwrap();
        close(
            found.npv,
            num(&case["exact"]),
            1e-12 * NOTIONAL,
            &format!("{case}"),
        );
        // QuantLib finds the rate at which the option is at the money within 1e-8.
        close(
            found.npv,
            num(&case["npv"]),
            1e-8 * NOTIONAL,
            &format!("{case}"),
        );
    }
}

#[test]
fn changing_volatility_matches_quantlib() {
    let data = data();
    let market = market(&data, 0.0);
    let today = market.as_of();
    let levels = list(&data["levels"]).iter().map(num);
    let dates = list(&data["steps"]).iter().map(date);
    let last = day("2099-01-01");
    let volatilities: Vec<_> = dates.chain([last]).zip(levels).collect();
    for case in list(&data["stepped"]) {
        let model = HullWhite::by_date(num(&case["reversion"]), &volatilities).unwrap();
        for v in list(&case["variances"]) {
            let date = today.add_days(v[0].as_i64().unwrap() as i32).unwrap();
            let found = model.rate_deviation(today, date).powi(2);
            close(found, num(&v[1]), 1e-16, &format!("variance {v}"));
        }
        for case in list(&case["swaptions"]) {
            let found = model.price(&swaption(case), &market).unwrap();
            // QuantLib lets payments on other days than those of the rate change the value of the
            // swap, by a few hundredths of a basis point of its rate.
            let tolerance = if case["index"] == "SOFR" {
                1.7e-5
            } else {
                2.5e-6
            };
            close(
                found.npv,
                num(&case["npv"]),
                tolerance * NOTIONAL,
                &format!("{case}"),
            );
        }
    }
}

/// A market of quoted curves with published rates, for trades that started before.
fn quoted() -> Market {
    let today = day("2026-03-16");
    let calendar = OvernightIndex::Estr.calendar();
    let past = calendar.business_days(day("2025-09-01"), today);
    let overnight: Vec<_> = past.map(|d| (d, 0.0195)).collect();
    let term: Vec<_> = overnight.iter().map(|&(d, _)| (d, 0.0212)).collect();
    Market::new(today)
        .with_ois_curve(
            OvernightIndex::Estr,
            &[
                ("1Y", 0.0201),
                ("3Y", 0.022),
                ("10Y", 0.0256),
                ("30Y", 0.0270),
            ],
        )
        .unwrap()
        .with_term_curve(
            Euribor6M,
            "ESTR",
            &[
                ("DEP-6M", 0.0213),
                ("2Y", 0.0225),
                ("10Y", 0.0271),
                ("30Y", 0.0280),
            ],
        )
        .unwrap()
        .with_fixings(OvernightIndex::Estr, &overnight)
        .unwrap()
        .with_fixings(Euribor6M, &term)
        .unwrap()
}

fn rules() -> [OvernightAccrual; 4] {
    let plain = OvernightAccrual::default();
    [
        plain,
        plain.with_lookback(5).unwrap(),
        plain.with_lookback(2).unwrap().with_observation_shift(),
        OvernightAccrual::simple(),
    ]
}

/// Options to pay, on every kind of swap.
fn swaptions() -> Vec<Swaption> {
    let mut all = Vec::new();
    for (expiry, start) in [("2027-03-16", "2027-03-18"), ("2033-03-16", "2033-03-18")] {
        for rules in rules() {
            let swap = OvernightSwap::starting(OvernightIndex::Estr, day(start), tenor("5Y"));
            let swap = swap
                .unwrap()
                .with_accrual(rules)
                .with_payment_lag(1)
                .unwrap();
            let swap = swap
                .with_spread(0.001)
                .unwrap()
                .with_fixed_rate(0.027)
                .unwrap();
            all.push(Swaption::new(swap, day(expiry)).unwrap());
        }
        let swap = TermSwap::starting(Euribor6M, day(start), tenor("10Y")).unwrap();
        let swap = swap.with_discount_curve("ESTR").with_spread(0.002).unwrap();
        let swap = swap.with_fixed_rate(0.03).unwrap();
        all.push(Swaption::new(swap, day(expiry)).unwrap());
    }
    all.into_iter()
        .map(|s| s.with_side(Side::PayFixed).with_notional(NOTIONAL).unwrap())
        .collect()
}

/// Caps on every kind of rate, one of which has started.
fn caps(limits: RateLimits) -> Vec<CapFloor> {
    let mut all = Vec::new();
    for start in ["2026-01-19", "2027-03-18"] {
        for rules in rules() {
            let cap = CapFloor::starting(OvernightIndex::Estr, day(start), tenor("3Y"), limits);
            let cap = cap.unwrap().with_accrual(rules).unwrap();
            all.push(cap.with_payment_lag(1).unwrap());
        }
        let cap = CapFloor::starting(Euribor6M, day(start), tenor("5Y"), limits).unwrap();
        all.push(cap.with_discount_curve("ESTR"));
    }
    all.into_iter()
        .map(|c| c.with_notional(NOTIONAL).unwrap())
        .collect()
}

fn model() -> HullWhite {
    let volatilities = [
        (day("2025-01-02"), 0.02),
        (day("2027-09-16"), 0.0075),
        (day("2030-03-18"), 0.0105),
        (day("2035-03-16"), 0.0085),
    ];
    HullWhite::by_date(0.04, &volatilities).unwrap()
}

#[test]
fn calls_less_puts_are_worth_the_swap() {
    let market = quoted();
    let model = model();
    for payer in swaptions() {
        let receiver = payer.clone().with_side(Side::ReceiveFixed);
        let swap = match payer.swap() {
            RateSwap::Overnight(s) => s.price(&market).unwrap().npv,
            RateSwap::Term(s) => s.price(&market).unwrap().npv,
            _ => unreachable!(),
        };
        let (payer, receiver) = (
            model.price(&payer, &market),
            model.price(&receiver, &market),
        );
        let (payer, receiver) = (payer.unwrap(), receiver.unwrap());
        close(payer.npv - receiver.npv, swap, 1e-12 * NOTIONAL, "swap");
        close(payer.vega, receiver.vega, 1e-7 * payer.vega, "vega");
    }
    // A cap less a floor does not depend on the model.
    let calm = HullWhite::new(0.04, 0.0).unwrap();
    for collar in caps(RateLimits::Collar {
        cap: 0.024,
        floor: 0.024,
    }) {
        let found = model.price(&collar, &market).unwrap();
        let expected = calm.price(&collar, &market).unwrap();
        close(found.npv, expected.npv, 1e-12 * NOTIONAL, "collar");
        close(found.delta, expected.delta, 1e-8 * NOTIONAL, "delta");
        close(found.vega, 0.0, 1e-8 * NOTIONAL, "vega");
    }
}

/// Integral of `f` over time by the middle rule, with volatility squared.
fn over_time(model: &HullWhite, today: Date, end: Date, f: impl Fn(f64) -> f64) -> f64 {
    let days = end.unix_days() - today.unix_days();
    let mut total = 0.0;
    for d in 0..days {
        let variance = model.volatility(today.add_days(d).unwrap()).powi(2);
        for part in 0..4 {
            let time = (f64::from(d) + (f64::from(part) + 0.5) / 4.0) / 365.0;
            total += variance * f(time) / 4.0 / 365.0;
        }
    }
    total
}

/// Volatility at time `s` of a discount factor that ends at `t`, over that of the short rate.
fn reach(a: f64, s: f64, t: f64) -> f64 {
    if t > s {
        (1.0 - (-a * (t - s)).exp()) / a
    } else {
        0.0
    }
}

#[test]
fn caps_match_integrals_over_time() {
    // The formulas of theorem 4 of Henrard (2004), with every integral as a sum over days.
    let market = quoted();
    let today = market.as_of();
    let model = model();
    let a = model.reversion();
    let years = |d: Date| DayCount::Actual365Fixed.year_fraction(today, d);
    let estr = market.curve("ESTR").unwrap();
    let euribor = market.curve("EURIBOR-6M").unwrap();
    let strike = 0.024;
    for (kind, limits) in [
        (OptionKind::Call, RateLimits::Cap(strike)),
        (OptionKind::Put, RateLimits::Floor(strike)),
    ] {
        for (index, start, length) in [
            (true, day("2027-03-18"), "2Y"),
            (true, day("2030-01-17"), "1Y"),
            (false, day("2027-03-18"), "2Y"),
            (false, day("2034-06-15"), "6M"),
        ] {
            let cap = if index {
                CapFloor::starting(OvernightIndex::Estr, start, tenor(length), limits)
            } else {
                let cap = CapFloor::starting(Euribor6M, start, tenor(length), limits);
                cap.map(|c| c.with_discount_curve("ESTR"))
            };
            let cap = cap.unwrap();
            let mut expected = 0.0;
            for (from, to) in cap.periods() {
                let tau = DayCount::Actual360.year_fraction(from, to);
                let (known, curve, end) = if index {
                    (to, estr, to)
                } else {
                    let fixing = RateIndex::from(Euribor6M).fixing_date(from).unwrap();
                    (
                        fixing,
                        euribor,
                        RateIndex::from(Euribor6M).maturity_date(from).unwrap(),
                    )
                };
                let own = DayCount::Actual360.year_fraction(from, end);
                let (s, e) = (years(from), years(end));
                let moved = |t: f64| (reach(a, t, e) - reach(a, t, s)).powi(2);
                let variance = over_time(&model, today, known, moved);
                let growth = curve.discount(from).unwrap() / curve.discount(end).unwrap();
                let paid = estr.discount(to).unwrap() * tau / own;
                let at = (growth, 1.0 + strike * own);
                expected += black_price(kind, at.0, at.1, variance.sqrt(), 1.0, paid).unwrap();
            }
            let found = model.price(&cap, &market).unwrap().npv;
            close(found, expected, 2e-9, &format!("{index} {start} {kind:?}"));
        }
    }
}

#[test]
fn averaging_rules_matter_little() {
    // Options on simple averages and on rates of other days are close to plain ones, at strikes
    // moved by as much as the forward rates.
    let market = quoted();
    let model = model();
    let prices: Vec<f64> = rules()
        .into_iter()
        .map(|rules| {
            let swap =
                OvernightSwap::starting(OvernightIndex::Estr, day("2031-03-18"), tenor("5Y"));
            let swap = swap.unwrap().with_accrual(rules);
            let swaption = Swaption::new(swap, day("2031-03-14")).unwrap();
            let swaption = swaption.at_the_money(&market).unwrap();
            model.price(&swaption, &market).unwrap().npv
        })
        .collect();
    // Simple averages move less, because they leave out interest on interest.
    for (price, factor) in prices[1..].iter().zip([1.0, 1.0, 1.0 / 1.0285]) {
        close(price / prices[0], factor, 2e-3, "price");
    }
    let prices: Vec<f64> = rules()
        .into_iter()
        .map(|rules| {
            let cap = CapFloor::starting(
                OvernightIndex::Estr,
                day("2031-03-18"),
                tenor("3M"),
                RateLimits::Cap(0.0),
            );
            let cap = cap.unwrap().with_accrual(rules).unwrap();
            let calm = HullWhite::new(0.04, 0.0).unwrap();
            let forward = calm.price(&cap, &market).unwrap();
            let bond = market
                .curve("ESTR")
                .unwrap()
                .discount(day("2031-06-18"))
                .unwrap();
            let tau = DayCount::Actual360.year_fraction(day("2031-03-18"), day("2031-06-18"));
            let cap = cap
                .with_limits(RateLimits::Cap(forward.npv / bond / tau))
                .unwrap();
            model.price(&cap, &market).unwrap().npv
        })
        .collect();
    for price in &prices[1..] {
        close(price / prices[0], 1.0, 0.01, "caplet");
    }
}

/// Compares every derivative of an option with differences of its value.
fn check<I: HullWhiteOption<Value = HullWhiteValue>>(option: &I, market: &Market, what: &str) {
    let model = model();
    let npv = |model: &HullWhite, market: &Market| model.price(option, market).unwrap().npv;
    let value = model.price(option, market).unwrap();
    let scale = value.delta.abs().max(0.01 * NOTIONAL);
    for curve in ["ESTR", "EURIBOR-6M"] {
        let slopes = model.quote_sensitivities(option, market, curve).unwrap();
        for ((label, quote), slope) in market.quotes(curve).unwrap().iter().zip(slopes) {
            let h = 3e-6;
            let at = |x: f64| npv(&model, &market.with_quote(curve, label, quote + x).unwrap());
            let expected = (at(h) - at(-h)) / (2.0 * h);
            close(
                slope,
                expected,
                1e-6 * scale,
                &format!("{what} {curve} {label}"),
            );
        }
    }
    let changed = |reversion: f64, i: usize, by: f64| {
        let last = [day("2099-01-01")];
        let dates = model.changes().iter().chain(&last).copied();
        let mut all: Vec<_> = dates.zip(model.volatilities().iter().copied()).collect();
        if let Some(one) = all.get_mut(i) {
            one.1 += by;
        }
        npv(&HullWhite::by_date(reversion, &all).unwrap(), market)
    };
    let a = model.reversion();
    let slopes = model.volatility_sensitivities(option, market).unwrap();
    close(slopes.iter().sum(), value.vega, 1e-9 * scale, "vega");
    let (h, tolerance) = (1e-6, 2e-6 * scale.max(value.vega));
    for (i, slope) in slopes.iter().enumerate() {
        let expected = (changed(a, i, h) - changed(a, i, -h)) / (2.0 * h);
        close(
            *slope,
            expected,
            tolerance,
            &format!("{what} volatility {i}"),
        );
    }
    let expected = (changed(a + 1e-5, 9, 0.0) - changed(a - 1e-5, 9, 0.0)) / 2e-5;
    close(
        value.by_reversion,
        expected,
        tolerance,
        &format!("{what} reversion"),
    );
}

#[test]
fn sensitivities_match_differences() {
    let market = quoted();
    for (i, option) in swaptions().iter().enumerate() {
        check(option, &market, &format!("swaption {i}"));
    }
    for (i, option) in caps(RateLimits::Cap(0.024)).iter().enumerate() {
        check(option, &market, &format!("cap {i}"));
    }
}

#[test]
fn delta_and_gamma_match_moves_of_all_rates() {
    let data = data();
    let model = model();
    let h = 1e-5;
    let [down, still, up] = [-h, 0.0, h].map(|shift| market(&data, shift));
    let compare = |values: [oxi_ito::HullWhiteValue; 3], what: &str| {
        let [down, still, up] = values;
        let delta = (up.npv - down.npv) / (2.0 * h);
        // Delta leaves out a day's interest on moves of simple averages, a factor of 1.00008 here,
        // and that other days than those of a lookback are a little longer or shorter.
        close(
            still.delta,
            delta,
            1e-4 * delta.abs().max(0.01 * NOTIONAL),
            &format!("delta of {what}"),
        );
        let gamma = (up.delta - down.delta) / (2.0 * h);
        close(
            still.gamma,
            gamma,
            2e-4 * gamma.abs().max(NOTIONAL),
            &format!("gamma of {what}"),
        );
    };
    for case in list(&data["stepped"][0]["swaptions"]) {
        let option = swaption(case);
        let value = |m: &Market| model.price(&option, m).unwrap();
        compare(
            [value(&down), value(&still), value(&up)],
            &format!("{case}"),
        );
    }
    for rules in rules() {
        let sofr = OvernightIndex::Sofr;
        let swap = OvernightSwap::starting(sofr, day("2029-03-20"), tenor("5Y")).unwrap();
        let swap = swap.with_accrual(rules).with_fixed_rate(0.026).unwrap();
        let option = Swaption::new(swap, day("2029-03-16")).unwrap();
        let option = option.with_notional(NOTIONAL).unwrap();
        let value = |m: &Market| model.price(&option, m).unwrap();
        compare(
            [value(&down), value(&still), value(&up)],
            &format!("{rules:?}"),
        );
        let limits = RateLimits::Cap(0.026);
        let cap = CapFloor::starting(sofr, day("2029-03-20"), tenor("2Y"), limits).unwrap();
        let cap = cap
            .with_accrual(rules)
            .unwrap()
            .with_notional(NOTIONAL)
            .unwrap();
        let value = |m: &Market| model.price(&cap, m).unwrap();
        compare(
            [value(&down), value(&still), value(&up)],
            &format!("cap {rules:?}"),
        );
    }
}

/// `testGsrModel` of QuantLib's `test-suite/gsr.cpp`: dates on which nothing changes have no
/// effect, and discount factors of later dates follow the short rate.
#[test]
fn quantlib_steps_without_change() {
    let market = quoted();
    let plain = HullWhite::new(0.01, 0.01).unwrap();
    let dates = (1..60).map(|i| market.as_of().add_days(i * 183).unwrap());
    let steps: Vec<_> = dates.map(|d| (d, 0.01)).collect();
    let stepped = HullWhite::by_date(0.01, &steps).unwrap();
    for option in swaptions() {
        let (a, b) = (
            plain.price(&option, &market),
            stepped.price(&option, &market),
        );
        close(a.unwrap().npv, b.unwrap().npv, 1e-12 * NOTIONAL, "swaption");
    }
    for option in caps(RateLimits::Floor(0.022)) {
        let (a, b) = (
            plain.price(&option, &market),
            stepped.price(&option, &market),
        );
        close(a.unwrap().npv, b.unwrap().npv, 1e-12 * NOTIONAL, "floor");
    }
    // On average over the distribution of the short rate that belongs to payment on `date`, later
    // discount factors are what the curve says.
    let (date, maturity) = (day("2031-03-17"), day("2041-03-18"));
    let deviation = stepped.rate_deviation(market.as_of(), date);
    let (mut average, step) = (0.0, 0.01);
    for i in -900..=900 {
        let z = f64::from(i) * step;
        let density = (-0.5 * z * z).exp() / (2.0 * std::f64::consts::PI).sqrt();
        let found = stepped.future_discount(&market, "ESTR", (date, maturity), z * deviation);
        average += found.unwrap() * density * step;
    }
    let curve = market.curve("ESTR").unwrap();
    let forward = curve.discount(maturity).unwrap() / curve.discount(date).unwrap();
    close(average, forward, 1e-13, "average");
}

#[test]
fn futures_match_integrals_over_time() {
    // Theorem 1 of Henrard (2005), and the same for a rate that is averaged during its period.
    let market = quoted();
    let today = market.as_of();
    let model = model();
    let a = model.reversion();
    let years = |d: Date| DayCount::Actual365Fixed.year_fraction(today, d);
    let day_count = DayCount::Actual360;
    let estr = market.curve("ESTR").unwrap();
    for (year, month) in [(2026, 6), (2029, 3), (2035, 12)] {
        let future = RateFuture::new(OvernightIndex::Estr, year, month).unwrap();
        let (from, to) = (future.start(), future.end());
        let (s, e) = (years(from), years(to));
        let moved = |t: f64| (reach(a, t, e) - reach(a, t, s)) * reach(a, t, e);
        let extra = over_time(&model, today, to, moved).exp_m1();
        let growth = estr.discount(from).unwrap() / estr.discount(to).unwrap();
        let expected = growth * extra / day_count.year_fraction(from, to);
        let found = model.futures_convexity(&future, &market).unwrap();
        close(found, expected, 1e-9, &format!("{year}-{month}"));
        assert!(found > 0.0);
        let price = |f: &RateFuture| f.price(&market).unwrap().price;
        let adjusted = future.clone().with_convexity(found).unwrap();
        close(
            price(&future) - price(&adjusted),
            100.0 * found,
            1e-11,
            "price",
        );
    }
}

#[test]
fn expiry_ends_the_option() {
    let data = data();
    let market = market(&data, 0.0);
    let today = market.as_of();
    let model = model();
    let start = day("2026-03-18");
    let swap = OvernightSwap::starting(OvernightIndex::Sofr, start, tenor("5Y")).unwrap();
    let swap = swap
        .with_side(Side::PayFixed)
        .with_fixed_rate(0.01)
        .unwrap();
    let worth = swap.price(&market).unwrap().npv;
    let on = |expiry: Date| Swaption::new(swap.clone(), expiry).unwrap();
    let value = model.price(&on(today), &market).unwrap();
    close(value.npv, worth, 1e-15, "today");
    assert_eq!((value.vega, value.gamma > 0.0), (0.0, false));
    let over = model.price(&on(day("2026-03-13")), &market).unwrap();
    assert_eq!(over, oxi_ito::HullWhiteValue::default());
    let never = on(today).with_side(Side::ReceiveFixed);
    assert_eq!(model.price(&never, &market).unwrap().npv, 0.0);
}

#[test]
fn mistakes_are_reported() {
    let market = quoted();
    let soon = day("2027-03-16");
    assert!(HullWhite::new(f64::NAN, 0.01).is_err());
    assert!(HullWhite::new(0.03, -0.01).is_err());
    assert!(HullWhite::by_date(0.03, &[]).is_err());
    assert!(HullWhite::by_date(0.03, &[(soon, 0.01), (soon, 0.01)]).is_err());
    let option = swaptions().swap_remove(0);
    let cash = option
        .clone()
        .with_settlement(SwaptionSettlement::ParYieldCash);
    let found = model().price(&cash, &market);
    assert!(matches!(found, Err(Error::Unsupported(_))), "{found:?}");
    let wild = HullWhite::new(-9.0, 0.01).unwrap().price(&option, &market);
    assert!(matches!(wild, Err(Error::OutOfRange(_))), "{wild:?}");
    let dates = (day("2028-03-16"), soon);
    let found = model().bond_option(&market, "ESTR", OptionKind::Call, 1.0, dates);
    assert!(matches!(found, Err(Error::InvalidInput(_))), "{found:?}");
}
