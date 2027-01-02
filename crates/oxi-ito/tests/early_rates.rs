// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/bermudanswaption.cpp, test-suite/callablebonds.cpp
// Copyright (C) 2005, 2007 StatPro Italia srl
// Copyright (C) 2016 Klaus Spanderen
// Copyright (C) 2021, 2022 Ralf Konrad Eckel
// Copyright (C) 2018 StatPro Italia srl
// Other cases read their expected values from fixtures/bermudan_swaptions.json and
// fixtures/callable_bonds.json.

//! Bermudan swaptions and callable bonds under Hull-White, against QuantLib and by simulation.
//!
//! Cases of QuantLib's suites left out or changed, with the reason:
//!
//! - `testCachedValues` and `testCached`: the stored values have the errors of trees with 50 and 240
//!   steps, so values are compared with finer grids instead
//! - `testCachedG2Values`, `testBermudanOISSwaptionWithG2`: there is no model with two factors yet
//! - `testTreeEngineTimeSnapping`: compares QuantLib's tree with its other grid, and there is no
//!   tree here
//! - `testObservability`: markets never change
//! - `testBlackEngine`, `testImpliedVol`, `testBlackEngineDeepInTheMoney`: Black's formula for bonds
//!   that can end on one date is not included
//! - `testCallableFixedRateBondWithArbitrarySchedule`: checks that no error is raised, as the other
//!   cases do with schedules given as dates
#![allow(clippy::disallowed_methods, clippy::unwrap_used, clippy::panic)]

use oxi_ito::{
    BermudanSwaption, Bond, Calendar, CallableBond, CallableBondValue, Convention, Date, DayCount,
    DiscountCurve, Error, HullWhite, HullWhiteOption, HullWhiteValue, Market,
    OvernightIndex::{Estr, Sofr},
    OvernightSwap, RateSwap, Schedule, Side, Tenor,
    TermIndex::Euribor6M,
    TermSwap,
};
use serde_json::Value;

const NOTIONAL: f64 = 1e6;

fn read(text: &str) -> Value {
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

fn dates(v: &Value) -> Vec<Date> {
    list(v).iter().map(date).collect()
}

fn side(receive: bool) -> Side {
    if receive {
        Side::ReceiveFixed
    } else {
        Side::PayFixed
    }
}

fn flat(reference: Date, rate: f64) -> DiscountCurve {
    DiscountCurve::flat(reference, rate, DayCount::Actual365Fixed).unwrap()
}

#[test]
fn bermudan_swaptions_match_quantlib() {
    let data = read(include_str!("../../../fixtures/bermudan_swaptions.json"));
    let nodes = list(&data["nodes"])
        .iter()
        .map(|n| (date(&n[0]), num(&n[1])));
    let nodes: Vec<_> = nodes.collect();
    let as_of = date(&data["as_of"]);
    let market = Market::new(as_of)
        .with_curve(
            "SOFR",
            DiscountCurve::from_nodes(&nodes, DayCount::Actual365Fixed).unwrap(),
        )
        .with_curve("EURIBOR-6M", flat(as_of, num(&data["forecast"])));
    let until = dates(&data["steps"]).into_iter().chain([day("2099-01-01")]);
    let volatilities: Vec<_> = until.zip(list(&data["levels"]).iter().map(num)).collect();
    for case in list(&data["swaptions"]) {
        let (start, length) = (date(&case["start"]), tenor(case["tenor"].as_str().unwrap()));
        let side = side(case["receive"].as_bool().unwrap());
        let rate = num(&case["rate"]);
        let swap: RateSwap = if case["index"] == "SOFR" {
            let swap = OvernightSwap::starting(Sofr, start, length).unwrap();
            let swap = swap.with_side(side).with_fixed_rate(rate).unwrap();
            swap.with_notional(NOTIONAL).unwrap().into()
        } else {
            let swap = TermSwap::starting(Euribor6M, start, length).unwrap();
            let swap = swap.with_side(side).with_fixed_rate(rate).unwrap();
            let swap = swap.with_notional(NOTIONAL).unwrap();
            swap.with_discount_curve("SOFR").into()
        };
        let option = BermudanSwaption::new(swap, &dates(&case["exercise"])).unwrap();
        let model = HullWhite::by_date(num(&case["reversion"]), &volatilities).unwrap();
        let found = model.price(&option, &market).unwrap();
        // QuantLib's integration on 256 points has errors of up to one part in a million, and more
        // for EURIBOR, where payments on other days than those of the rate also matter a little.
        let tolerance = if case["index"] == "SOFR" {
            1.5e-6
        } else {
            4e-6
        };
        close(
            found.npv,
            num(&case["npv"]),
            tolerance * NOTIONAL,
            &format!("{case}"),
        );
    }
}

#[test]
fn quantlib_cached_values() {
    let data = read(include_str!("../../../fixtures/bermudan_swaptions.json"));
    let data = &data["stored"];
    // The clock of QuantLib's model starts with its curve, four days after the trade date.
    let market = Market::new(date(&data["settlement"])).with_curve(
        "EURIBOR-6M",
        flat(date(&data["settlement"]), num(&data["curve"])),
    );
    let model = HullWhite::new(num(&data["reversion"]), num(&data["volatility"])).unwrap();
    for case in list(&data["cases"]) {
        let swap = TermSwap::starting(Euribor6M, date(&data["start"]), tenor("5Y")).unwrap();
        assert_eq!(
            swap.fixed_schedule().dates().last(),
            Some(&date(&data["end"]))
        );
        let swap = swap.with_fixed_rate(num(&case["rate"])).unwrap();
        let swap = swap.with_notional(1000.0).unwrap();
        let option = BermudanSwaption::new(swap, &dates(&case["exercise"])).unwrap();
        let found = model.price(&option, &market).unwrap();
        // For a notional of 1,000. QuantLib's two engines for this agree with each other, but let
        // payments a day or two after the end of a rate change the value of the swap.
        close(found.npv, num(&case["grid"]), 2e-4, &format!("{case}"));
    }
}

fn callable(data: &Value, case: &Value) -> CallableBond {
    let schedule = Schedule::from_dates(dates(&data["dates"])).unwrap();
    let bond = Bond::fixed_rate(num(&data["rate"]), schedule)
        .unwrap()
        .with_day_count(DayCount::Thirty360)
        .with_calendar(Calendar::Target, Convention::ModifiedFollowing)
        .with_settlement_days(0)
        .unwrap()
        .with_discount_curve("curve");
    let rights = |v: &Value| -> Vec<(Date, f64)> {
        list(v).iter().map(|r| (date(&r[0]), num(&r[1]))).collect()
    };
    CallableBond::new(bond)
        .with_calls(&rights(&case["calls"]))
        .unwrap()
        .with_puts(&rights(&case["puts"]))
        .unwrap()
}

#[test]
fn callable_bonds_match_quantlib() {
    let data = read(include_str!("../../../fixtures/callable_bonds.json"));
    let curve = flat(date(&data["settlement"]), num(&data["curve"]));
    // As above, the clock of QuantLib's model starts on the settlement date.
    let market = Market::new(date(&data["settlement"])).with_curve("curve", curve);
    for case in list(&data["bonds"]) {
        let model = HullWhite::new(num(&case["reversion"]), num(&case["volatility"])).unwrap();
        let found = model.price(&callable(&data, case), &market).unwrap();
        let fine = num(&list(&case["clean_prices"])[1]);
        // Prices of the tree differ by this much between 1,000 and 2,000 steps.
        close(found.clean_price, fine, 3.5e-3, &format!("{case}"));
        close(found.accrued, num(&case["accrued"]), 1e-12, "accrued");
    }
}

/// A market of quoted curves.
fn quoted() -> Market {
    let estr = [
        ("1Y", 0.0201),
        ("3Y", 0.022),
        ("10Y", 0.0256),
        ("30Y", 0.0270),
    ];
    let euribor = [
        ("DEP-6M", 0.0213),
        ("2Y", 0.0225),
        ("10Y", 0.0271),
        ("30Y", 0.0280),
    ];
    Market::new(day("2026-03-16"))
        .with_ois_curve(Estr, &estr)
        .unwrap()
        .with_term_curve(Euribor6M, "ESTR", &euribor)
        .unwrap()
}

fn model() -> HullWhite {
    let volatilities = [
        (day("2025-01-02"), 0.02),
        (day("2028-09-18"), 0.0075),
        (day("2031-03-18"), 0.0105),
        (day("2035-03-16"), 0.0085),
    ];
    HullWhite::by_date(0.04, &volatilities).unwrap()
}

fn overnight(receive: bool, rate: f64) -> RateSwap {
    let swap = OvernightSwap::starting(Estr, day("2027-03-18"), tenor("9Y")).unwrap();
    let swap = swap.with_payment_lag(1).unwrap().with_side(side(receive));
    let swap = swap.with_fixed_rate(rate).unwrap();
    swap.with_notional(NOTIONAL).unwrap().into()
}

fn term(receive: bool, rate: f64) -> RateSwap {
    let swap = TermSwap::starting(Euribor6M, day("2027-03-18"), tenor("9Y")).unwrap();
    let swap = swap.with_side(side(receive)).with_fixed_rate(rate).unwrap();
    let swap = swap.with_spread(0.001).unwrap();
    let swap = swap.with_notional(NOTIONAL).unwrap();
    swap.with_discount_curve("ESTR").into()
}

fn bermudans() -> Vec<BermudanSwaption> {
    let swaps = [
        overnight(false, 0.027),
        overnight(true, 0.025),
        term(false, 0.029),
        term(true, 0.028),
    ];
    let one = |swap| BermudanSwaption::before_each_period(swap, 5).unwrap();
    swaps.into_iter().map(one).collect()
}

fn notes() -> Vec<CallableBond> {
    let (start, end) = (day("2025-09-15"), day("2034-09-15"));
    let schedule = Schedule::builder(start, end, tenor("6M")).build().unwrap();
    let bond = Bond::fixed_rate(0.03, schedule)
        .unwrap()
        .with_calendar(Calendar::Target, Convention::Following)
        .with_ex_coupon(4, Calendar::Target)
        .unwrap()
        .with_settlement_days(2)
        .unwrap()
        .with_face(NOTIONAL)
        .unwrap()
        .with_discount_curve("ESTR")
        .with_z_spread(0.004, Some(2))
        .unwrap();
    // Some dates are between two coupons, and one of them after the ex-dividend day.
    let calls = [
        (day("2028-09-15"), 101.0),
        (day("2029-12-03"), 100.5),
        (day("2031-03-12"), 100.0),
        (day("2032-09-15"), 100.0),
    ];
    let puts = [(day("2030-09-16"), 98.0), (day("2032-09-15"), 99.0)];
    let plain = CallableBond::new(bond);
    let callable = plain.clone().with_calls(&calls).unwrap();
    let both = callable.clone().with_puts(&puts).unwrap();
    vec![
        callable,
        plain.with_puts(&puts).unwrap(),
        both.with_notice(30).unwrap(),
    ]
}

#[test]
fn one_date_is_a_european_option() {
    let (market, model) = (quoted(), model());
    for bermudan in bermudans() {
        for european in bermudan.europeans() {
            let one = BermudanSwaption::new(bermudan.swap().clone(), &[european.expiry()]).unwrap();
            assert_eq!(one.europeans(), std::slice::from_ref(european));
            let found = model.price(&one, &market).unwrap();
            let expected = model.price(european, &market).unwrap();
            close(found.npv, expected.npv, 1e-12 * NOTIONAL, "npv");
            close(found.delta, expected.delta, 1e-10 * NOTIONAL, "delta");
            close(found.gamma, expected.gamma, 1e-8 * NOTIONAL, "gamma");
            close(found.vega, expected.vega, 1e-10 * NOTIONAL, "vega");
            let (a, b) = (found.by_reversion, expected.by_reversion);
            close(a, b, 1e-10 * NOTIONAL, "reversion");
        }
    }
}

#[test]
fn more_dates_are_never_worth_less() {
    let (market, model) = (quoted(), model());
    let npv = |swap: &RateSwap, dates: &[Date]| {
        let option = BermudanSwaption::new(swap.clone(), dates).unwrap();
        model.price(&option, &market).unwrap().npv
    };
    for bermudan in bermudans() {
        let dates = bermudan.exercise_dates();
        let (mut best, mut sum) = (0.0f64, 0.0);
        for european in bermudan.europeans() {
            let one = model.price(european, &market).unwrap().npv;
            best = best.max(one);
            sum += one;
        }
        let mut last = 0.0;
        for count in 1..=dates.len() {
            let found = npv(bermudan.swap(), &dates[..count]);
            assert!(found > last - 1e-12 * NOTIONAL, "{count} dates");
            last = found;
        }
        assert!(last > best && last < sum, "{best} {last} {sum}");
        // Every day on which nothing new can be entered adds nothing.
        let busy: Vec<Date> = (dates.iter())
            .flat_map(|d| [d.add_days(-1).unwrap(), *d])
            .collect();
        close(npv(bermudan.swap(), &busy), last, 1e-11 * NOTIONAL, "twice");
    }
}

#[test]
fn exercise_within_a_period_enters_the_next() {
    // EURIBOR is paid twice a year, and the fixed rate once.
    let swap = term(false, 0.025);
    let starts = BermudanSwaption::before_each_period(swap.clone(), 0).unwrap();
    let within = starts.exercise_dates()[1].add_days(100).unwrap();
    let option = BermudanSwaption::new(swap, &[within]).unwrap();
    assert_eq!(option.europeans()[0].swap(), starts.europeans()[2].swap());
}

/// What is common to the values of options and bonds: value, delta, gamma, vega and the derivative
/// by the reversion.
trait Numbers {
    fn numbers(&self) -> [f64; 5];
}

impl Numbers for HullWhiteValue {
    fn numbers(&self) -> [f64; 5] {
        [
            self.npv,
            self.delta,
            self.gamma,
            self.vega,
            self.by_reversion,
        ]
    }
}

impl Numbers for CallableBondValue {
    fn numbers(&self) -> [f64; 5] {
        [
            self.npv,
            self.delta,
            self.gamma,
            self.vega,
            self.by_reversion,
        ]
    }
}

/// Compares every derivative with differences of the value.
fn check<I: HullWhiteOption<Value: Numbers>>(option: &I, market: &Market, what: &str) {
    let model = model();
    let value = |model: &HullWhite, market: &Market| model.price(option, market).unwrap().numbers();
    let [_, delta, _, vega, by_reversion] = value(&model, market);
    let scale = delta.abs().max(0.01 * NOTIONAL);
    for curve in ["ESTR", "EURIBOR-6M"] {
        let slopes = model.quote_sensitivities(option, market, curve).unwrap();
        for ((label, quote), slope) in market.quotes(curve).unwrap().iter().zip(slopes) {
            let h = 3e-6;
            let at = |x: f64| {
                let moved = market.with_quote(curve, label, quote + x).unwrap();
                value(&model, &moved)[0]
            };
            let expected = (at(h) - at(-h)) / (2.0 * h);
            let what = format!("{what} {curve} {label}");
            close(slope, expected, 1e-6 * scale, &what);
        }
    }
    let changed = |reversion: f64, i: usize, by: f64| {
        let last = [day("2099-01-01")];
        let dates = model.changes().iter().chain(&last).copied();
        let mut all: Vec<_> = dates.zip(model.volatilities().iter().copied()).collect();
        if let Some(one) = all.get_mut(i) {
            one.1 += by;
        }
        value(&HullWhite::by_date(reversion, &all).unwrap(), market)[0]
    };
    let a = model.reversion();
    let slopes = model.volatility_sensitivities(option, market).unwrap();
    close(slopes.iter().sum(), vega, 1e-9 * scale, "vega");
    let (h, tolerance) = (1e-6, 1e-6 * scale.max(vega.abs()));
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
        by_reversion,
        expected,
        tolerance,
        &format!("{what} reversion"),
    );
}

#[test]
fn sensitivities_match_differences() {
    let market = quoted();
    for (i, option) in bermudans().iter().enumerate() {
        check(option, &market, &format!("swaption {i}"));
    }
    for (i, bond) in notes().iter().enumerate() {
        check(bond, &market, &format!("bond {i}"));
    }
}

#[test]
fn delta_and_gamma_match_moves_of_all_rates() {
    fn compare<I: HullWhiteOption<Value: Numbers>>(option: &I, what: &str) {
        let h = 1e-5;
        let [down, still, up] = [-h, 0.0, h].map(|shift| {
            let today = day("2026-03-16");
            let market = Market::new(today)
                .with_curve("ESTR", flat(today, 0.025 + shift))
                .with_curve("EURIBOR-6M", flat(today, 0.0265 + shift));
            model().price(option, &market).unwrap().numbers()
        });
        let delta = (up[0] - down[0]) / (2.0 * h);
        close(
            still[1],
            delta,
            1e-6 * NOTIONAL,
            &format!("delta of {what}"),
        );
        let gamma = (up[1] - down[1]) / (2.0 * h);
        close(
            still[2],
            gamma,
            1e-5 * NOTIONAL,
            &format!("gamma of {what}"),
        );
    }
    for (i, option) in bermudans().iter().enumerate() {
        compare(option, &format!("swaption {i}"));
    }
    for (i, bond) in notes().iter().enumerate() {
        // The spread of the bond is compounded continuously here, so that it moves like rates.
        let plain = bond.bond().clone().with_z_spread(0.004, None).unwrap();
        let bond = CallableBond::new(plain)
            .with_calls(bond.calls())
            .and_then(|b| b.with_puts(bond.puts()))
            .and_then(|b| b.with_notice(bond.notice()))
            .unwrap();
        compare(&bond, &format!("bond {i}"));
    }
}

/// Random numbers with a normal distribution (Box and Muller, on splitmix64).
struct Normals(u64);

impl Normals {
    fn uniform(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn pair(&mut self) -> (f64, f64) {
        let radius = (-2.0 * (1.0 - self.uniform()).ln()).sqrt();
        let (sin, cos) = (2.0 * std::f64::consts::PI * self.uniform()).sin_cos();
        (radius * cos, radius * sin)
    }
}

/// A Bermudan swaption on simulated short rates, in the usual measure where money grows at the
/// short rate. This shares no formula with the method under test but the model's discount factors.
#[test]
fn simulation_agrees() {
    let market = quoted();
    let today = market.as_of();
    let curve = market.curve("ESTR").unwrap();
    let (a, sigma) = (0.05f64, 0.011f64);
    let model = HullWhite::new(a, sigma).unwrap();
    let swap = OvernightSwap::starting(Estr, day("2027-03-18"), tenor("7Y")).unwrap();
    let rate = 0.026;
    let swap = swap.with_fixed_rate(rate).unwrap();
    for side in [Side::PayFixed, Side::ReceiveFixed] {
        let sign = if side == Side::PayFixed { 1.0 } else { -1.0 };
        let swap = swap.clone().with_side(side);
        let option = BermudanSwaption::before_each_period(swap.clone(), 20).unwrap();
        let expected = model.price(&option, &market).unwrap().npv;
        let dates = option.exercise_dates();
        let days = swap.schedule().dates();
        let time = |d: Date| DayCount::Actual365Fixed.year_fraction(today, d);
        let reach = |t: f64| (1.0 - (-a * t).exp()) / a;
        let twice = |t: f64| (1.0 - (-2.0 * a * t).exp()) / (2.0 * a);
        // Value of the swap on each date as a sum of `amount exp(-loading above)`.
        let swaps: Vec<Vec<(f64, f64)>> = (dates.iter().enumerate())
            .map(|(i, &date)| {
                let mut flows = vec![(days[i], 1.0), (days[days.len() - 1], -1.0)];
                flows.extend(
                    days[i..]
                        .windows(2)
                        .map(|w| (w[1], -rate * DayCount::Actual360.year_fraction(w[0], w[1]))),
                );
                let one = |(pay, amount): (Date, f64)| {
                    let at = |above: f64| {
                        let found = model.future_discount(&market, "ESTR", (date, pay), above);
                        found.unwrap()
                    };
                    (sign * amount * at(0.0), (at(0.0) / at(0.01)).ln() / 0.01)
                };
                flows.into_iter().map(one).collect()
            })
            .collect();
        // For each path and date, the state and what exercising is worth today.
        let count = 40_000;
        let simulate = |seed: u64| -> Vec<Vec<(f64, f64)>> {
            let mut normals = Normals(seed);
            let mut paths = Vec::with_capacity(2 * count);
            for _ in 0..count {
                let draws: Vec<_> = dates.iter().map(|_| normals.pair()).collect();
                for mirror in [1.0, -1.0] {
                    let (mut x, mut grown, mut from) = (0.0, 0.0, 0.0);
                    let step = |(i, &(z, w)): (usize, &(f64, f64))| {
                        let t = time(dates[i]);
                        let d = t - from;
                        from = t;
                        // How the rate and its integral move together.
                        let own = sigma * twice(d).sqrt();
                        let joint = sigma * sigma * 0.5 * reach(d) * reach(d) / own;
                        let all = sigma * sigma * (d - 2.0 * reach(d) + twice(d)) / (a * a);
                        let rest = (all - joint * joint).max(0.0).sqrt();
                        grown += x * reach(d) + mirror * (joint * z + rest * w);
                        x = x * (-a * d).exp() + mirror * own * z;
                        let spread = sigma * sigma * (t - 2.0 * reach(t) + twice(t)) / (a * a);
                        let factor =
                            curve.discount(dates[i]).unwrap() * (-0.5 * spread - grown).exp();
                        let above = x + 0.5 * (sigma * reach(t)).powi(2);
                        let flows = swaps[i].iter();
                        let value: f64 = flows.map(|f| f.0 * (-f.1 * above).exp()).sum();
                        (x, factor * value)
                    };
                    paths.push(draws.iter().enumerate().map(step).collect());
                }
            }
            paths
        };
        // The best level of the short rate at which to exercise, from the last date backwards.
        let first = simulate(1);
        let mut later = vec![0.0; first.len()];
        let mut levels = vec![0.0; dates.len()];
        for i in (0..dates.len()).rev() {
            let paid = |level: f64| -> f64 {
                let one = |(path, later): (&Vec<(f64, f64)>, &f64)| {
                    let (x, value) = path[i];
                    if sign * x > level { value } else { *later }
                };
                first.iter().zip(&later).map(one).sum()
            };
            let candidates = (-40..=40).map(|k| f64::from(k) * 0.05 * sigma);
            levels[i] = candidates
                .max_by(|a, b| paid(*a).total_cmp(&paid(*b)))
                .unwrap();
            for (path, later) in first.iter().zip(&mut later) {
                if sign * path[i].0 > levels[i] {
                    *later = path[i].1;
                }
            }
        }
        // New paths show what that rule is worth.
        let second = simulate(2);
        let stopped = |path: &Vec<(f64, f64)>| {
            let mut dates = path.iter().zip(&levels);
            dates
                .find(|(p, level)| sign * p.0 > **level)
                .map_or(0.0, |(p, _)| p.1)
        };
        let pairs = second
            .chunks(2)
            .map(|p| 0.5 * (stopped(&p[0]) + stopped(&p[1])));
        let pairs: Vec<f64> = pairs.collect();
        let mean = pairs.iter().sum::<f64>() / count as f64;
        let spread = pairs.iter().map(|p| (p - mean).powi(2)).sum::<f64>();
        let error = (spread / (count as f64 * (count as f64 - 1.0))).sqrt();
        assert!(error < 0.005 * expected, "{error}");
        // A rule from a few candidates misses up to about a thousandth.
        let gap = mean - expected;
        assert!(gap < 3.5 * error, "{side:?}: {mean} {expected} {error}");
        assert!(
            gap > -3.5 * error - 1e-3 * expected,
            "{side:?}: {mean} {expected} {error}"
        );
    }
}

/// The bonds of QuantLib's tests, priced on the day on which they settle, without coupons for a
/// rate of zero.
fn quantlib_bond(rate: f64) -> Bond {
    let (issue, end) = (day("2004-02-24"), day("2014-02-24"));
    let bond = if rate == 0.0 {
        Bond::zero_coupon(end)
    } else {
        let schedule = Schedule::builder(issue, end, tenor("6M"))
            .with_calendar(Calendar::Target, Convention::ModifiedFollowing)
            .build();
        Bond::fixed_rate(rate, schedule.unwrap()).unwrap()
    };
    bond.with_day_count(DayCount::Thirty360)
        .with_settlement_days(0)
        .unwrap()
        .with_discount_curve("curve")
}

fn quantlib_model() -> HullWhite {
    HullWhite::new(0.1, 0.01).unwrap()
}

fn on_curve(rate: f64) -> Market {
    let today = day("2004-06-08");
    Market::new(today).with_curve("curve", flat(today, rate))
}

/// Dates so many years after issue.
fn after(years: &[i32], price: f64) -> Vec<(Date, f64)> {
    let issue = day("2004-02-24");
    let one = |y: &i32| (issue.add_tenor(tenor(&format!("{y}Y"))).unwrap(), price);
    years.iter().map(one).collect()
}

#[test]
fn quantlib_interplay() {
    // Whoever decides first leaves nothing to the other.
    let market = on_curve(0.03);
    let price = |calls: &[(Date, f64)], puts: &[(Date, f64)]| {
        let bond = CallableBond::new(quantlib_bond(0.0)).with_calls(calls);
        let bond = bond.unwrap().with_puts(puts).unwrap();
        quantlib_model().price(&bond, &market).unwrap().clean_price
    };
    let curve = market.curve("curve").unwrap();
    let (call, put) = (after(&[4], 100.0), after(&[6], 1000.0));
    let expected = 100.0 * curve.discount(call[0].0).unwrap();
    close(price(&call, &put), expected, 1e-2, "call before put");
    let more = after(&[4, 8], 100.0);
    close(
        price(&more, &put),
        expected,
        1e-2,
        "call before put and call",
    );
    let cheap = after(&[6], 10.0);
    close(price(&cheap, &call), expected, 1e-2, "put before call");
    close(
        price(&cheap, &more),
        expected,
        1e-2,
        "put before call and put",
    );
}

#[test]
fn quantlib_consistency() {
    let market = on_curve(0.032);
    let bond = CallableBond::new(quantlib_bond(0.05));
    let callable = bond.clone().with_calls(&after(&[2, 4, 6, 8], 110.0));
    let puttable = bond.with_puts(&after(&[1, 3, 5, 7, 9], 90.0)).unwrap();
    let callable = quantlib_model().price(&callable.unwrap(), &market).unwrap();
    let puttable = quantlib_model().price(&puttable, &market).unwrap();
    assert!(callable.clean_price < callable.plain_clean_price);
    assert!(puttable.clean_price > puttable.plain_clean_price);
}

#[test]
fn quantlib_degenerate() {
    let market = on_curve(0.034);
    for rate in [0.0, 0.05] {
        let plain = quantlib_bond(rate);
        let expected = plain.price(&market).unwrap();
        let bond = CallableBond::new(plain);
        // Rights that nobody uses.
        let useless = bond.clone().with_calls(&after(&[2, 4, 6, 8], 10_000.0));
        let useless = useless.unwrap().with_puts(&after(&[1, 3, 5, 7, 9], 0.0));
        for bond in [bond, useless.unwrap()] {
            let found = quantlib_model().price(&bond, &market).unwrap();
            close(found.clean_price, expected.clean_price, 1e-10, "price");
            close(found.npv, expected.npv, 1e-10, "npv");
            assert!(found.vega.abs() < 1e-9);
        }
    }
}

#[test]
fn quantlib_unexercisable_rights() {
    // A price that nobody pays, a few days before a date that matters.
    let market = on_curve(0.032);
    let coupon = day("2008-02-25");
    let price = |call: bool, rights: &[(Date, f64)]| {
        let bond = CallableBond::new(quantlib_bond(0.05));
        let bond = if call {
            bond.with_calls(rights)
        } else {
            bond.with_puts(rights)
        };
        let found = quantlib_model().price(&bond.unwrap(), &market);
        found.unwrap().clean_price
    };
    for (call, strike, never) in [(true, 100.0, 200.0), (false, 110.0, 0.0)] {
        let expected = price(call, &[(coupon, strike)]);
        for days in 1..=7 {
            let before = coupon.add_days(-days).unwrap();
            let found = price(call, &[(before, never), (coupon, strike)]);
            close(found, expected, 1e-10, "price");
        }
    }
}

/// `testSnappingExerciseDate2ClosestCouponDate`: a bond that is certain to be called is worth as
/// much as one that ends on that day, and its spread falls with every day it is called later.
#[test]
fn quantlib_call_dates_around_a_coupon() {
    let today = day("2021-05-20");
    let market = Market::new(today).with_curve("curve", flat(today, 0.02));
    let model = HullWhite::new(1e-12, 0.003).unwrap();
    let schedule = Schedule::builder(day("2019-05-19"), day("2026-02-14"), tenor("6M"));
    let bond = Bond::fixed_rate(0.05, schedule.build().unwrap()).unwrap();
    let bond = bond
        .with_day_count(DayCount::Thirty360)
        .with_settlement_days(0)
        .unwrap()
        .with_discount_curve("curve");
    let curve = market.curve("curve").unwrap();
    let mut before = f64::INFINITY;
    for days in -10..=10 {
        let date = day("2022-02-14").add_days(days).unwrap();
        let callable = CallableBond::new(bond.clone()).with_calls(&[(date, 100.0)]);
        let callable = callable.unwrap();
        let found = model.price(&callable, &market).unwrap();
        // Coupons until then, and what is due on that day.
        let mut expected = (100.0 + bond.accrued(date).unwrap()) * curve.discount(date).unwrap();
        for paid in ["2021-08-14", "2022-02-14"].map(day) {
            if paid <= date {
                expected += 2.5 * curve.discount(paid).unwrap();
            }
        }
        close(found.npv, expected, 1e-10, "npv");
        let price = found.clean_price - 2.0;
        let spread = model
            .option_adjusted_spread(&callable, &market, price, None)
            .unwrap();
        assert!(before - spread > 0.00005, "{date}: {before} {spread}");
        before = spread;
    }
}

#[test]
fn quantlib_spreads_do_not_depend_on_the_face_value() {
    let market = on_curve(0.03);
    let spread = |face: f64| {
        let bond = quantlib_bond(0.055).with_face(face).unwrap();
        let bond = CallableBond::new(bond)
            .with_calls(&after(&[8, 9], 100.0))
            .unwrap();
        let model = quantlib_model();
        let found = model
            .option_adjusted_spread(&bond, &market, 96.0, Some(2))
            .unwrap();
        // The bond has that price with the spread.
        let moved = bond.bond().clone().with_z_spread(found, Some(2)).unwrap();
        let moved = CallableBond::new(moved).with_calls(bond.calls()).unwrap();
        let price = model.price(&moved, &market).unwrap().clean_price;
        close(price, 96.0, 1e-10, "price");
        found
    };
    close(spread(100.0), spread(25.0), 0.0, "spread");
}

#[test]
fn quantlib_spreads_near_the_ex_dividend_day() {
    let today = day("2024-01-31");
    let market = Market::new(today).with_curve("curve", flat(today, 0.04));
    let schedule = Schedule::builder(today, day("2029-01-31"), tenor("3M")).with_end_of_month(true);
    let bond = Bond::fixed_rate(0.06, schedule.build().unwrap()).unwrap();
    let bond = bond
        .with_day_count(DayCount::Thirty360)
        .with_settlement_days(0)
        .unwrap()
        .with_ex_coupon(14, Calendar::None)
        .unwrap()
        .with_discount_curve("curve");
    let (mut least, mut most) = (f64::INFINITY, f64::NEG_INFINITY);
    for days in -21..=7 {
        let date = day("2024-04-30").add_days(days).unwrap();
        let callable = CallableBond::new(bond.clone()).with_calls(&[(date, 100.0)]);
        let spread = quantlib_model()
            .option_adjusted_spread(&callable.unwrap(), &market, 100.0, Some(4))
            .unwrap();
        least = least.min(spread);
        most = most.max(spread);
    }
    // QuantLib allows 50 basis points.
    assert!(most - least < 0.0010, "{least} {most}");
}

/// `testEffectiveDurationAndConvexity`, against changes of the spread.
#[test]
fn quantlib_duration_and_convexity() {
    let today = day("2023-12-04");
    let market = Market::new(today).with_curve("curve", flat(today, 0.05));
    let schedule = Schedule::builder(day("2021-05-20"), day("2029-06-01"), tenor("6M"))
        .with_first_date(day("2021-12-01"));
    let bond = Bond::fixed_rate(0.04875, schedule.build().unwrap()).unwrap();
    let bond = bond
        .with_day_count(DayCount::Thirty360)
        .with_settlement_days(0)
        .unwrap()
        .with_discount_curve("curve");
    let calls = [
        (day("2024-06-01"), 102.438),
        (day("2025-06-01"), 101.219),
        (day("2026-06-01"), 100.0),
    ];
    let model = HullWhite::new(0.03, 0.012).unwrap();
    let at = |spread: f64| {
        let bond = bond.clone().with_z_spread(spread, None).unwrap();
        let bond = CallableBond::new(bond).with_calls(&calls).unwrap();
        (model.price(&bond, &market).unwrap(), bond)
    };
    let (_, bond) = at(0.0);
    for price in [70.926, 99.0] {
        let spread = model
            .option_adjusted_spread(&bond, &market, price, None)
            .unwrap();
        let shift = 1e-4;
        let [down, still, up] = [-shift, 0.0, shift].map(|s| at(spread + s).0);
        let duration = (down.npv - up.npv) / (2.0 * shift * still.npv);
        close(still.duration(), duration, 1e-5, "duration");
        let convexity = (down.npv + up.npv - 2.0 * still.npv) / (shift * shift * still.npv);
        close(still.convexity(), convexity, 2e-2, "convexity");
    }
}

#[test]
fn notice_takes_value_from_whoever_decides() {
    let market = on_curve(0.045);
    let price = |notice: i32| {
        let bond = CallableBond::new(quantlib_bond(0.05)).with_calls(&after(&[2, 4, 6], 100.0));
        let bond = bond.unwrap().with_notice(notice).unwrap();
        quantlib_model().price(&bond, &market).unwrap().clean_price
    };
    let prices = [0, 30, 180, 360].map(price);
    assert!(prices.is_sorted(), "{prices:?}");
}

#[test]
fn past_dates_and_mistakes() {
    let market = quoted();
    let model = model();
    let option = &bermudans()[0];
    // Dates that have passed do not count, and today still does.
    let later = Market::new(day("2030-03-11")).with_curve("ESTR", flat(day("2030-03-11"), 0.05));
    let value = model.price(option, &later).unwrap();
    let now = option
        .europeans()
        .iter()
        .find(|e| e.expiry() == day("2030-03-11"));
    let now = model.price(now.unwrap(), &later).unwrap();
    assert!(now.npv > 0.0 && value.npv >= now.npv, "{value:?} {now:?}");
    let over = Market::new(day("2036-01-02")).with_curve("ESTR", flat(day("2036-01-02"), 0.05));
    assert_eq!(model.price(option, &over).unwrap().npv, 0.0);
    assert_eq!(
        model.volatility_sensitivities(option, &over).unwrap(),
        [0.0; 4]
    );

    // Nothing random leaves the best of what is known now.
    let calm = HullWhite::new(0.03, 0.0).unwrap();
    let found = calm.price(option, &market).unwrap();
    let all = option.europeans().iter();
    let best = all
        .map(|e| calm.price(e, &market).unwrap().npv)
        .fold(0.0, f64::max);
    close(found.npv, best, 1e-9, "calm");

    // Exercise in the middle of a fixed period enters the swap when the next one starts.
    let swap = term(false, 0.03);
    let middle = BermudanSwaption::new(swap.clone(), &[day("2028-08-01")]).unwrap();
    let start = middle.europeans()[0].swap().fixed_schedule().dates()[0];
    assert_eq!(start, day("2029-03-19"));
    // A swap that began later keeps its end when its payments change.
    let RateSwap::Term(rest) = middle.europeans()[0].swap().clone() else {
        unreachable!()
    };
    let half = rest.with_fixed_step(tenor("6M")).unwrap();
    assert_eq!(
        half.fixed_schedule().dates(),
        half.floating_schedule().dates()
    );

    let invalid = |e: Error| assert!(matches!(e, Error::InvalidInput(_)), "{e}");
    invalid(BermudanSwaption::new(swap.clone(), &[]).unwrap_err());
    invalid(BermudanSwaption::new(swap, &[day("2036-03-17")]).unwrap_err());
    let bond = CallableBond::new(quantlib_bond(0.05));
    invalid(
        bond.clone()
            .with_calls(&[(day("2014-02-24"), 100.0)])
            .unwrap_err(),
    );
    invalid(
        bond.clone()
            .with_puts(&[(day("2010-02-24"), f64::NAN)])
            .unwrap_err(),
    );
    let twice = [(day("2010-02-24"), 100.0), (day("2010-02-24"), 101.0)];
    invalid(bond.clone().with_calls(&twice).unwrap_err());
    invalid(bond.clone().with_notice(-1).unwrap_err());
    invalid(
        model
            .price(
                &CallableBond::new(Bond::zero_coupon(day("2030-01-02"))),
                &market,
            )
            .unwrap_err(),
    );
    let wild = HullWhite::new(-3.0, 0.5).unwrap();
    let found = wild.price(&bermudans()[0], &market);
    assert!(matches!(found, Err(Error::OutOfRange(_))), "{found:?}");
}
