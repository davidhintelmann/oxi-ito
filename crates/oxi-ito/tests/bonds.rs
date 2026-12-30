// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/bonds.cpp
// Copyright (C) 2004, 2005, 2006, 2007 StatPro Italia srl
// Copyright (C) 2007, 2012 Ferdinando Ametrano
// Copyright (C) 2007, 2009 Piter Dias
// Other cases read their expected values from fixtures/bonds.json and
// fixtures/money_market.json.

//! Bonds, deposits, forward rate agreements and futures.
//!
//! Cases of QuantLib's suite left out, with the reason:
//!
//! - `testAtmRate`: no function for the coupon that gives a price
//! - `testCachedFloating`: needs USD LIBOR, which has ended
//! - `testBrazilianCached`: needs the Business/252 day count
//! - `testRiskyBondWithGivenDates`: needs a default curve
//! - `testFixingConvention`: fixings always precede the period
//! - `testYieldInFinalCouponPeriodWithLateRedemption`: principal is always repaid
//!   with the last coupon
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::{
    Bond, Calendar, Compounding, Convention, CurveInput, Date, DayCount, Deposit, DiscountCurve,
    Error, FloatingRateBond, Fra, Market, OisCurve, OvernightAccrual, OvernightIndex, RateFuture,
    RateIndex, Schedule, ScheduleBuilder, Side, Tenor, TermCurve, TermIndex,
};
use proptest::prelude::*;
use serde_json::Value;

fn data(file: &str) -> Value {
    let file: Value = serde_json::from_str(file).unwrap();
    assert_eq!(file["quantlib_version"], "1.44.1");
    file["data"].clone()
}

fn bonds() -> Value {
    data(include_str!("../../../fixtures/bonds.json"))
}

fn money_market() -> Value {
    data(include_str!("../../../fixtures/money_market.json"))
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

fn date(v: &Value) -> Date {
    d(text(v))
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn whole(v: &Value) -> i32 {
    v.as_i64().unwrap() as i32
}

fn list(v: &Value) -> &Vec<Value> {
    v.as_array().unwrap()
}

#[track_caller]
fn close(ours: f64, theirs: f64, tolerance: f64, what: &str) {
    let error = (ours - theirs).abs();
    assert!(error <= tolerance, "{what}: {ours} against {theirs}");
}

/// The market of a fixture, with curves given by their nodes.
fn market(data: &Value) -> Market {
    let mut market = Market::new(date(&data["as_of"]));
    for (name, nodes) in data["nodes"].as_object().unwrap() {
        let nodes: Vec<_> = list(nodes)
            .iter()
            .map(|n| (date(&n[0]), num(&n[1])))
            .collect();
        let curve = DiscountCurve::from_nodes(&nodes, DayCount::Actual365Fixed).unwrap();
        market = market.with_curve(name, curve);
    }
    for (index, rates) in data["fixings"].as_object().unwrap() {
        let index: RateIndex = index.parse().unwrap();
        let rates: Vec<_> = list(rates)
            .iter()
            .map(|r| (date(&r[0]), num(&r[1])))
            .collect();
        market = market.with_fixings(index, &rates).unwrap();
    }
    market
}

fn fixture_bond(b: &Value) -> Bond {
    let (maturity, terms) = (date(&b["maturity"]), &b["terms"]);
    let bond = match b["start"].as_str() {
        None => Bond::zero_coupon(maturity),
        Some(start) => {
            let mut schedule = Schedule::builder(d(start), maturity, tenor(&b["step"]))
                .with_end_of_month(terms["end_of_month"] == true);
            if let Some(date) = terms["next_to_last_date"].as_str() {
                schedule = schedule.with_next_to_last_date(d(date));
            }
            let rates = list(&b["coupons"]).iter().map(num).collect();
            Bond::step_up(rates, schedule.build().unwrap()).unwrap()
        }
    };
    let calendar: Calendar = text(&b["calendar"]).parse().unwrap();
    let mut bond = bond
        .with_day_count(text(&b["day_count"]).parse().unwrap())
        .with_calendar(calendar, Convention::ModifiedFollowing)
        .with_settlement_days(whole(&b["settlement_days"]))
        .and_then(|bond| bond.with_ex_coupon(whole(&b["ex_coupon_days"]), calendar))
        .and_then(|bond| bond.with_redemption(terms["redemption"].as_f64().unwrap_or(100.0)))
        .and_then(|bond| bond.with_face(1e6))
        .unwrap();
    if let Some(date) = terms["issue_date"].as_str() {
        bond = bond.with_issue_date(d(date));
    }
    bond
}

fn tenor(v: &Value) -> Tenor {
    text(v).parse().unwrap()
}

/// Compares a value on a curve, and prices with a spread over it.
macro_rules! check_on_curve {
    ($bond:expr, $market:expr, $expected:expr, $what:expr) => {
        let (bond, expected, what) = ($bond, &$expected, $what);
        let value = bond.price($market).unwrap();
        assert_eq!(value.settlement, date(&expected["settlement"]), "{what}");
        close(value.npv, num(&expected["npv"]), 1e-6, what);
        close(
            value.clean_price,
            num(&expected["clean_price"]),
            1e-10,
            what,
        );
        close(
            value.dirty_price,
            num(&expected["dirty_price"]),
            1e-10,
            what,
        );
        close(value.accrued, num(&expected["accrued"]), 1e-10, what);
        for case in list(&expected["z_spreads"]) {
            let frequency = case[0].as_u64().map(|f| f as u32);
            let (spread, price) = (num(&case[1]), num(&case[2]));
            let moved = bond.clone().with_z_spread(spread, frequency).unwrap();
            let ours = moved.price($market).unwrap().clean_price;
            close(ours, price, 1e-10, what);
            let ours = bond.z_spread($market, price, frequency).unwrap();
            close(ours, spread, 1e-11, what);
        }
    };
}

#[test]
fn fixed_bonds_match_quantlib_on_curves() {
    let data = bonds();
    let market = market(&data);
    for b in list(&data["bonds"]) {
        let bond = fixture_bond(b).with_discount_curve("ESTR");
        check_on_curve!(&bond, &market, b["curve"], text(&b["name"]));
    }
}

#[test]
fn yields_match_quantlib() {
    for b in list(&bonds()["bonds"]) {
        let frequency = b["frequency"].as_u64().unwrap() as u32;
        for y in list(&b["yields"]) {
            let compounding = match text(&y["compounding"]) {
                "simple" => Compounding::Simple,
                "compounded" => Compounding::Periodic(frequency),
                "continuous" => Compounding::Continuous,
                "simple_then_compounded" => Compounding::SimpleThenPeriodic(frequency),
                _ => Compounding::PeriodicThenSimple(frequency),
            };
            let mut bond = fixture_bond(b).with_compounding(compounding).unwrap();
            if y["to_payment_dates"] == true {
                bond = bond.with_yield_to_payment_dates();
            }
            let what = format!("{} {y}", b["name"]);
            let settlement = date(&y["settlement"]);
            // QuantLib pays simple interest until the next payment however far away
            // it is, unlike the US Treasury; see `treasury_examples`.
            let far = match text(&b["name"]) {
                "long last coupon" => settlement > d("2029-11-20"),
                "zero" => true,
                _ => false,
            };
            if far && y["compounding"] == "simple_then_compounded" {
                continue;
            }
            let (rate, price) = (num(&y["yield"]), num(&y["clean_price"]));
            let accrued = bond.accrued(settlement).unwrap();
            close(accrued, num(&y["accrued"]), 1e-11, &what);
            let ours = bond.clean_price_at(rate, settlement).unwrap();
            close(ours, price, 1e-10, &what);
            let risk = bond.risk_at(rate, settlement).unwrap();
            close(
                risk.modified_duration,
                num(&y["modified_duration"]),
                1e-11,
                &what,
            );
            if let Some(macaulay) = y["macaulay_duration"].as_f64() {
                close(risk.macaulay_duration, macaulay, 1e-11, &what);
            }
            close(risk.convexity, num(&y["convexity"]), 1e-9, &what);
            close(
                risk.basis_point_value,
                num(&y["basis_point_value"]),
                1e-8,
                &what,
            );
            // A price a few days before maturity says little about the yield.
            let ours = bond.yield_at(price, settlement).unwrap();
            let slope = risk.modified_duration * (price + accrued);
            close(ours, rate, 1e-11 / slope.min(1.0), &what);
        }
    }
}

#[test]
fn floating_bonds_match_quantlib() {
    let data = bonds();
    let market = market(&data);
    for b in list(&data["floaters"]) {
        let index: RateIndex = text(&b["index"]).parse().unwrap();
        let calendar = index.calendar();
        let schedule =
            Schedule::builder(date(&b["start"]), date(&b["maturity"]), tenor(&b["step"]))
                .with_calendar(calendar, Convention::ModifiedFollowing)
                .build()
                .unwrap();
        let mut bond = FloatingRateBond::new(index, schedule)
            .and_then(|bond| bond.with_spread(num(&b["spread"])))
            .and_then(|bond| bond.with_face(1e6))
            .and_then(|bond| bond.with_settlement_days(2))
            .and_then(|bond| bond.with_ex_coupon(whole(&b["ex_coupon_days"]), calendar))
            .unwrap()
            .with_calendar(calendar, Convention::ModifiedFollowing)
            .with_discount_curve(text(&b["discount_curve"]));
        if let Some(averaging) = b["averaging"].as_str() {
            let mut rules = match averaging {
                "simple" => OvernightAccrual::simple(),
                _ => OvernightAccrual::compounded(),
            }
            .with_lookback(whole(&b["lookback"]))
            .and_then(|rules| rules.with_lockout(whole(&b["lockout"])))
            .unwrap();
            if b["observation_shift"] == true {
                rules = rules.with_observation_shift();
            }
            bond = bond.with_accrual(rules).unwrap();
        }
        check_on_curve!(&bond, &market, b["curve"], &b.to_string()[..150]);
    }
}

#[test]
fn money_market_matches_quantlib() {
    let data = money_market();
    let market = market(&data);
    for case in list(&data["deposits"]) {
        let index: RateIndex = text(&case["index"]).parse().unwrap();
        let deposit = Deposit::starting(index, date(&case["start"]), tenor(&case["tenor"]))
            .and_then(|deposit| deposit.with_fixed_rate(num(&case["rate"])))
            .and_then(|deposit| deposit.with_notional(1e6))
            .unwrap();
        assert_eq!(deposit.end(), date(&case["end"]));
        let value = deposit.price(&market).unwrap();
        close(value.npv, num(&case["npv"]), 1e-7, "deposit");
        assert_eq!(value.fair_rate.is_some(), case["fair_rate"].is_f64());
        if let Some(rate) = value.fair_rate {
            close(rate, num(&case["fair_rate"]), 1e-13, "deposit rate");
        }
        let borrowed = deposit.with_side(Side::PayFixed).price(&market).unwrap();
        assert_eq!(borrowed.npv, -value.npv);
    }
    for case in list(&data["fras"]) {
        let index: TermIndex = text(&case["index"]).parse().unwrap();
        let fra = Fra::starting(index, date(&case["start"]))
            .and_then(|fra| fra.with_fixed_rate(num(&case["rate"])))
            .and_then(|fra| fra.with_notional(1e6))
            .unwrap()
            .with_discount_curve(text(&case["discount_curve"]));
        let value = fra.price(&market).unwrap();
        close(value.npv, num(&case["npv"]), 1e-7, "FRA");
        close(
            value.settlement_amount,
            num(&case["amount"]),
            1e-7,
            "FRA amount",
        );
        close(
            value.fair_rate.unwrap(),
            num(&case["fair_rate"]),
            1e-13,
            "FRA rate",
        );
    }
    for case in list(&data["futures"]) {
        let index: RateIndex = text(&case["index"]).parse().unwrap();
        let future = RateFuture::new(index, whole(&case["year"]), whole(&case["month"]) as u32)
            .and_then(|future| future.with_convexity(num(&case["convexity"])))
            .unwrap();
        let value = future.price(&market).unwrap();
        close(value.price, num(&case["price"]), 1e-10, &case.to_string());
    }
}

fn every(start: &str, end: &str, step: &str) -> ScheduleBuilder {
    Schedule::builder(d(start), d(end), step.parse().unwrap())
}

fn flat(today: &str, rate: f64) -> Market {
    let today = d(today);
    let curve = DiscountCurve::flat(today, rate, DayCount::Actual360).unwrap();
    Market::new(today).with_curve("flat", curve)
}

/// Payments on US government bond days, one day to settle, as in QuantLib's
/// tests with cached values.
fn us(bond: Bond, issue: &str) -> Bond {
    bond.with_calendar(Calendar::UsGovernmentBond, Convention::ModifiedFollowing)
        .with_issue_date(d(issue))
        .with_discount_curve("flat")
}

/// QuantLib's `testYield` and `testZspread`, on a fixed date.
#[test]
fn yields_and_spreads_give_back_prices() {
    let market = flat("2026-03-16", 0.03);
    for issue in [
        "2024-03-18",
        "2025-09-16",
        "2026-03-16",
        "2026-09-16",
        "2028-03-16",
    ] {
        for years in [3, 5, 10, 15, 20] {
            for (coupon, step, frequency) in [(0.02, "6M", 2), (0.05, "1Y", 1), (0.08, "6M", 2)] {
                let end = d(issue).add_tenor(Tenor::new(years, oxi_ito::TimeUnit::Years));
                let schedule = every(issue, &end.unwrap().to_string(), step);
                let bond = Bond::fixed_rate(coupon, schedule.build().unwrap()).unwrap();
                let bond = us(bond.with_day_count(DayCount::Thirty360), issue);
                let settlement = bond.settlement_date(market.as_of()).unwrap();
                for compounding in [Compounding::Periodic(frequency), Compounding::Continuous] {
                    let bond = bond.clone().with_compounding(compounding).unwrap();
                    for y in [-0.02, 0.0, 0.03, 0.05, 0.07, 0.6] {
                        let price = bond.clean_price_at(y, settlement).unwrap();
                        close(bond.yield_at(price, settlement).unwrap(), y, 1e-12, "yield");
                    }
                }
                for frequency in [None, Some(frequency)] {
                    for spread in [-0.01, -0.005, 0.0, 0.005, 0.01] {
                        let moved = bond.clone().with_z_spread(spread, frequency).unwrap();
                        let price = moved.price(&market).unwrap().clean_price;
                        let found = bond.z_spread(&market, price, frequency).unwrap();
                        close(found, spread, 1e-12, "z-spread");
                    }
                }
            }
        }
    }
}

/// QuantLib's `testTheoretical`: a flat curve is a continuous yield.
#[test]
fn flat_curves_and_yields_agree() {
    for (years, coupon, step) in [(3, 0.02, "6M"), (10, 0.05, "1Y"), (20, 0.08, "6M")] {
        let schedule = every("2026-03-16", &format!("{}-03-16", 2026 + years), step);
        let bond = Bond::fixed_rate(coupon, schedule.build().unwrap()).unwrap();
        let bond = us(bond.with_day_count(DayCount::Actual360), "2026-03-16")
            .with_compounding(Compounding::Continuous)
            .unwrap()
            .with_yield_to_payment_dates();
        for y in [0.03, 0.04, 0.05, 0.06, 0.07] {
            let value = bond.price(&flat("2026-03-16", y)).unwrap();
            let price = bond.clean_price_at(y, value.settlement).unwrap();
            close(price, value.clean_price, 1e-7, "price");
            let found = bond.yield_at(value.clean_price, value.settlement).unwrap();
            close(found, y, 1e-7, "yield");
        }
    }
}

/// QuantLib's `testCached`.
#[test]
fn cached_yields_and_prices() {
    let market = flat("2004-11-22", 0.03);
    let first = every("2004-10-31", "2006-10-31", "6M").with_end_of_month(true);
    let second = every("2004-11-15", "2009-11-15", "6M");
    let cases = [
        // schedule, coupon, issue; market price, market yield; cached price at that
        // yield, price on the curve, and three yields
        (
            first,
            0.025,
            "2004-11-01",
            [99.203125, 0.02925],
            [99.204505, 98.943393, 0.029257, 0.029045, 0.030423],
        ),
        (
            second,
            0.035,
            "2004-11-15",
            [99.6875, 0.03569],
            [99.687192, 101.986794, 0.035689, 0.035375, 0.030432],
        ),
    ];
    for (schedule, coupon, issue, [price, y], cached) in cases {
        let bond = Bond::fixed_rate(coupon, schedule.build().unwrap())
            .unwrap()
            .with_issue_date(d(issue))
            .with_discount_curve("flat");
        let continuous = bond
            .clone()
            .with_compounding(Compounding::Continuous)
            .unwrap();
        let settlement = bond.settlement_date(d("2004-11-22")).unwrap();
        let on_curve = bond.price(&market).unwrap().clean_price;
        let ours = [
            bond.clean_price_at(y, settlement).unwrap(),
            on_curve,
            bond.yield_at(price, settlement).unwrap(),
            continuous.yield_at(price, settlement).unwrap(),
            continuous.yield_at(on_curve, settlement).unwrap(),
        ];
        for (ours, cached) in ours.into_iter().zip(cached) {
            close(ours, cached, 1e-6, "cached value");
        }
    }
    let third = every("2004-11-30", "2006-11-30", "6M").build().unwrap();
    let third = us(Bond::fixed_rate(0.02875, third).unwrap(), "2004-11-30");
    let settlement = third.settlement_date(d("2004-11-22")).unwrap();
    assert_eq!(settlement, d("2004-11-30")); // not before the issue date
    let third = third.with_yield_to_payment_dates();
    let price = third.clean_price_at(0.02997, settlement).unwrap();
    close(price, 99.764759, 1e-6, "cached price");
}

/// QuantLib's `testCachedZero`, `testCachedFixed` and
/// `testFixedBondWithGivenDates`.
#[test]
fn cached_curve_prices() {
    let market = flat("2004-11-22", 0.03);
    let price = |bond: Bond| us(bond, "2004-11-30").price(&market).unwrap().clean_price;
    for (maturity, cached) in [
        ("2008-11-30", 88.551726),
        ("2007-11-30", 91.278949),
        ("2006-11-30", 94.098006),
    ] {
        close(
            price(Bond::zero_coupon(d(maturity))),
            cached,
            1e-6,
            maturity,
        );
    }
    let plain = every("2004-11-30", "2008-11-30", "6M").build().unwrap();
    let stub = every("2004-11-30", "2009-03-30", "6M").with_next_to_last_date(d("2008-11-30"));
    let stub = stub.build().unwrap();
    let rising = vec![0.02875, 0.03, 0.03125, 0.0325];
    for (rates, schedule, cached) in [
        (vec![0.02875], &plain, 99.298100),
        (rising.clone(), &plain, 100.334149),
        (rising, &stub, 100.382794),
    ] {
        let bond = Bond::step_up(rates.clone(), schedule.clone()).unwrap();
        close(price(bond), cached, 1e-6, "cached price");
        // The same dates, given one by one
        let given = Schedule::from_dates(schedule.dates().to_vec()).unwrap();
        let step = "6M".parse().unwrap();
        let given = given.with_step(step, schedule.regular().to_vec()).unwrap();
        close(
            price(Bond::step_up(rates, given).unwrap()),
            cached,
            1e-6,
            "given dates",
        );
    }
}

/// QuantLib's `testExCouponGilt` and `testExCouponAustralianBond`, whose values
/// come from Bloomberg.
#[test]
fn ex_coupon_bonds_match_the_market() {
    let gilt = every("1996-02-29", "2021-06-07", "6M")
        .forward()
        .with_first_date(d("1996-06-07"));
    let gilt = Bond::fixed_rate(0.08, gilt.build().unwrap())
        .and_then(|bond| bond.with_ex_coupon(6, Calendar::Uk))
        .unwrap();
    let australian = every("2004-02-15", "2017-02-15", "6M");
    let australian = Bond::fixed_rate(0.06, australian.build().unwrap())
        .and_then(|bond| bond.with_ex_coupon(7, Calendar::None))
        .unwrap();
    // settlement, accrued interest, yield, duration, convexity
    let gilts = [
        ("2013-05-29", 3.8021978, 0.0749518, 5.6760445, 42.1531486),
        ("2013-05-30", -0.1758242, 0.0749618, 5.8928163, 43.7562186),
        ("2013-05-31", -0.1538462, 0.0749599, 5.8901860, 43.7239438),
    ];
    let australians = [
        ("2014-08-07", 2.8670, 0.04723, 2.26276, 6.54870),
        ("2014-08-08", -0.1160, 0.047235, 2.32536, 6.72531),
        ("2014-08-11", -0.0660, 0.04719, 2.31732, 6.68407),
    ];
    for (bond, cases, tolerances) in [
        (gilt, gilts, [1e-6, 1e-6, 1e-6, 1e-6]),
        (australian, australians, [1e-3, 1e-5, 1e-5, 1e-4]),
    ] {
        for (settlement, accrued, y, duration, convexity) in cases {
            let settlement = d(settlement);
            let ours = bond.accrued(settlement).unwrap();
            close(ours, accrued, tolerances[0], "accrued");
            let found = bond.yield_at(103.0, settlement).unwrap();
            close(found, y, tolerances[1], "yield");
            let risk = bond.risk_at(found, settlement).unwrap();
            close(risk.modified_duration, duration, tolerances[2], "duration");
            close(risk.convexity, convexity, tolerances[3], "convexity");
        }
    }
}

/// QuantLib's `testBondFromScheduleWithDateVector`: a South African bond that pays
/// on 28 February even in leap years.
#[test]
fn bonds_accept_given_dates() {
    let schedule = every("2012-06-29", "2048-02-29", "6M").with_end_of_month(true);
    let schedule = schedule.build().unwrap();
    let dates = schedule.dates().iter().map(|&date| match date.ymd() {
        (_, 2, 29) => date.add_days(-1).unwrap(),
        _ => date,
    });
    let given = Schedule::from_dates(dates.collect())
        .and_then(|s| s.with_step("6M".parse()?, schedule.regular().to_vec()))
        .unwrap();
    let bond = Bond::fixed_rate(0.0875, given)
        .and_then(|bond| bond.with_ex_coupon(10, Calendar::None))
        .unwrap();
    let settlement = d("2015-09-10");
    let clean = bond.clean_price_at(0.09185, settlement).unwrap();
    let dirty = clean + bond.accrued(settlement).unwrap();
    close(dirty, 95.75706, 1e-5, "R2048");
}

/// QuantLib's `testFixedRateBondWithArbitrarySchedule`.
#[test]
fn irregular_dates_need_a_compounding() {
    let dates = ["2019-02-01", "2019-02-07", "2019-04-01", "2019-05-27"].map(d);
    let schedule = Schedule::from_dates(dates.to_vec()).unwrap();
    let bond = Bond::fixed_rate(0.01, schedule)
        .unwrap()
        .with_day_count(DayCount::Actual365Fixed)
        .with_discount_curve("flat");
    assert!(bond.price(&flat("2019-01-01", 0.03)).is_ok());
    assert_eq!(bond.frequency(), None);
    let settlement = d("2019-01-04");
    let refused = bond.yield_at(99.0, settlement);
    assert!(matches!(refused, Err(Error::InvalidInput(_))));
    let bond = bond.with_compounding(Compounding::Simple).unwrap();
    assert!(bond.yield_at(99.0, settlement).is_ok());
}

/// QuantLib's `testThirty360BondWithSettlementOn31st` and `testBasisPointValue`.
#[test]
fn us_agency_and_treasury_bonds() {
    let schedule = every("2014-02-13", "2018-08-13", "6M").forward();
    let bond = Bond::fixed_rate(0.015, schedule.build().unwrap()).unwrap();
    let bond = bond.with_day_count(DayCount::Thirty360Us);
    let settlement = d("2017-07-31");
    let y = bond.yield_at(100.0, settlement).unwrap();
    let risk = bond.risk_at(y, settlement).unwrap();
    close(y, 0.015, 1e-4, "yield");
    close(risk.macaulay_duration, 1.022, 1e-3, "duration");
    close(risk.convexity / 100.0, 0.015, 1e-3, "convexity");
    close(bond.accrued(settlement).unwrap(), 0.7, 1e-6, "accrued");

    let schedule = every("2023-11-15", "2033-08-15", "6M").forward();
    let bond = Bond::fixed_rate(0.045, schedule.build().unwrap())
        .and_then(|bond| bond.with_face(1e6))
        .unwrap()
        .with_day_count(DayCount::Thirty360Us);
    let y = bond.yield_at(102.890625, d("2024-01-30")).unwrap();
    close(y, 0.041301, 1e-6, "yield");
    for (settlement, expected) in [("2024-01-30", -795.098043), ("2024-02-12", -792.789400)] {
        let risk = bond.risk_at(y, d(settlement)).unwrap();
        close(risk.basis_point_value, expected, 1e-6, "basis point value");
    }
}

/// QuantLib's `testYieldInFinalCouponPeriod`, `testYieldWithLongFirstCoupon` and
/// `testYieldWithLongFirstCouponAndQuasiPeriods`.
#[test]
fn simple_interest_in_the_first_or_last_period() {
    let mixed = [
        Compounding::SimpleThenPeriodic(2),
        Compounding::PeriodicThenSimple(2),
    ];
    let schedule = every("2016-06-01", "2026-06-01", "6M").build().unwrap();
    let bond = Bond::fixed_rate(0.02125, schedule).unwrap();
    for compounding in mixed {
        let bond = bond.clone().with_compounding(compounding).unwrap();
        let y = bond.yield_at(100.185, d("2026-03-05")).unwrap();
        close(y, 0.013498678862, 1e-9, "last period");
    }

    let dates = [
        "2026-01-01",
        "2027-01-01",
        "2027-07-01",
        "2028-01-01",
        "2028-07-01",
        "2029-01-01",
    ];
    let bare = Schedule::from_dates(dates.map(d).to_vec()).unwrap();
    let regular = vec![false, true, true, true, true];
    let marked = bare
        .clone()
        .with_step("6M".parse().unwrap(), regular)
        .unwrap();
    for (schedule, settlement, accrued, prices) in [
        // For simple interest at the start, QuantLib has 100, 99.9552420996 and
        // 99.9549891444. The Treasury's rule gives the prices below: with w periods
        // to the first coupon, 105 / (1 + (w - 1) y/2) / (1 + y/2).
        (&bare, "2026-01-01", 0.0, [99.9405116002, 99.9405116002]),
        (
            &bare,
            "2026-04-01",
            1.2328767123,
            [99.9243607647, 99.9320683103],
        ),
        (
            &marked,
            "2026-04-01",
            1.2430939227,
            [99.9243507077, 99.9320607612],
        ),
    ] {
        let bond = Bond::fixed_rate(0.05, schedule.clone()).unwrap();
        let settlement = d(settlement);
        close(bond.accrued(settlement).unwrap(), accrued, 1e-8, "accrued");
        for (compounding, price) in mixed.into_iter().zip(prices) {
            let bond = bond.clone().with_compounding(compounding).unwrap();
            close(
                bond.clean_price_at(0.05, settlement).unwrap(),
                price,
                1e-8,
                "price",
            );
            close(
                bond.yield_at(price, settlement).unwrap(),
                0.05,
                1e-9,
                "yield",
            );
            check_risk(&bond, 0.05, settlement);
        }
    }
}

/// The seven worked examples in the US Treasury's auction rules, 31 CFR part 356,
/// appendix B, section II.
#[test]
fn treasury_examples() {
    let mixed = Compounding::SimpleThenPeriodic(2);
    // coupon, start, end of a long first period, maturity, settlement, yield,
    // price, accrued interest
    let cases = [
        (
            0.0875,
            "1990-05-15",
            "",
            "2020-05-15",
            "1990-05-15",
            0.0884,
            99.057893,
            0.0,
        ),
        (
            0.085,
            "1990-04-02",
            "",
            "1992-03-31",
            "1990-04-02",
            0.0859,
            99.838183,
            0.0,
        ),
        (
            0.085,
            "1990-03-01",
            "1990-11-15",
            "1995-05-15",
            "1990-03-01",
            0.0853,
            99.805118,
            0.0,
        ),
        (
            0.095,
            "1985-11-15",
            "",
            "1995-11-15",
            "1985-11-29",
            0.0954,
            99.730918,
            0.367403,
        ),
        (
            0.1075,
            "1985-07-02",
            "1986-02-15",
            "2005-08-15",
            "1985-11-04",
            0.1047,
            102.214586,
            3.672798,
        ),
        (
            0.105,
            "1983-05-16",
            "",
            "1991-05-15",
            "1983-08-15",
            0.1053,
            99.777074,
            2.596467,
        ),
        (
            0.0975,
            "1988-10-15",
            "1989-06-15",
            "1994-12-15",
            "1988-11-15",
            0.0979,
            99.738045,
            0.825820,
        ),
    ];
    for (coupon, start, first, end, settlement, y, price, accrued) in cases {
        let mut schedule = every(start, end, "6M").with_end_of_month(true);
        if !first.is_empty() {
            schedule = schedule.with_first_date(d(first));
        }
        let bond = Bond::fixed_rate(coupon, schedule.build().unwrap())
            .and_then(|bond| bond.with_compounding(mixed))
            .unwrap();
        let settlement = d(settlement);
        // The rules round to six places as they go.
        let ours = bond.clean_price_at(y, settlement).unwrap();
        close(ours, price, 1.1e-6, start);
        close(bond.accrued(settlement).unwrap(), accrued, 1.1e-6, start);
        check_risk(&bond, y, settlement);
    }
}

/// A strip compounds over half-years counted back from its maturity.
#[test]
fn strips_follow_the_coupon_cycle() {
    let strip = Bond::zero_coupon(d("2035-12-07"));
    let strip = strip.with_compounding(Compounding::Periodic(2)).unwrap();
    // 82 of 182 days left to 7 June 2026, then 19 half-years
    let price = strip.clean_price_at(0.045, d("2026-03-17")).unwrap();
    close(
        price,
        100.0 * 1.0225f64.powf(-19.0 - 82.0 / 182.0),
        1e-11,
        "strip",
    );
}

/// Compares durations and convexity with differences between prices.
fn check_risk(bond: &Bond, y: f64, settlement: Date) {
    let accrued = bond.accrued(settlement).unwrap();
    let price = |y| bond.clean_price_at(y, settlement).unwrap() + accrued;
    let (shift, middle) = (1e-4, price(y));
    let (up, down) = (price(y + shift), price(y - shift));
    let risk = bond.risk_at(y, settlement).unwrap();
    let duration = -(up - down) / (2.0 * shift * middle);
    close(risk.modified_duration, duration, 1e-5, "duration");
    let convexity = (up - 2.0 * middle + down) / (shift * shift * middle);
    close(risk.convexity, convexity, 1e-2, "convexity");
    let change = (up - middle) * bond.face() / 100.0;
    close(risk.basis_point_value, change, 1e-6, "basis point value");
}

/// Market quotes ignore holidays: a coupon due on a Saturday is discounted to the
/// Saturday, though it is paid on Monday.
#[test]
fn yields_count_to_scheduled_dates() {
    // 15 November 2025 and 15 May 2027 are Saturdays.
    let schedule = every("2024-11-15", "2027-05-15", "6M").build().unwrap();
    let bond = us(Bond::fixed_rate(0.04, schedule).unwrap(), "2024-11-15");
    // On a coupon date a bond yielding its coupon is worth par.
    let coupon_date = d("2026-05-15");
    close(
        bond.clean_price_at(0.04, coupon_date).unwrap(),
        100.0,
        1e-12,
        "par",
    );
    let actual = bond.with_yield_to_payment_dates();
    let price = actual.clean_price_at(0.04, coupon_date).unwrap();
    assert!(price < 99.99, "{price}");
}

#[test]
fn a_coupon_goes_to_one_party() {
    let data = bonds();
    let market = market(&data);
    let gilt = &list(&data["bonds"])[1];
    let bond = fixture_bond(gilt).with_discount_curve("SONIA");
    // The dirty price falls by the coupon on the first ex-coupon day.
    let price = |day: &str| {
        let settlement = d(day);
        bond.clean_price_at(0.045, settlement).unwrap() + bond.accrued(settlement).unwrap()
    };
    let (before, after) = (price("2026-05-28"), price("2026-05-29"));
    let paid = bond.with_face(1e6).unwrap();
    assert!((before - after - 2.375).abs() < 0.02, "{before} {after}");
    // Today's holder is still paid the coupon, whatever the settlement date.
    let value = paid.price(&market).unwrap();
    assert!(value.accrued > 0.0);
}

/// Curves built from quotes: €STR, and EURIBOR discounted on it.
fn quoted(today: Date) -> Market {
    let split = |quotes: &[(&str, f64)]| -> (Vec<CurveInput>, Vec<f64>) {
        quotes
            .iter()
            .map(|q| (q.0.parse::<CurveInput>().unwrap(), q.1))
            .unzip()
    };
    let (inputs, quotes) = split(&[
        ("1M", 0.0193),
        ("1Y", 0.0201),
        ("5Y", 0.0229),
        ("15Y", 0.0268),
    ]);
    let estr = OisCurve::new(OvernightIndex::Estr, inputs).unwrap();
    let market = Market::new(today)
        .with_quoted_curve("ESTR", estr, quotes)
        .unwrap();
    let (inputs, quotes) = split(&[
        ("DEP-3M", 0.0209),
        ("FUT-2026-06", 97.85),
        ("2Y", 0.0221),
        ("5Y", 0.0241),
        ("15Y", 0.0279),
    ]);
    let euribor = TermCurve::new(TermIndex::Euribor3M, inputs).unwrap();
    let euribor = euribor.with_discount_curve("ESTR");
    market
        .with_quoted_curve("EURIBOR-3M", euribor, quotes)
        .unwrap()
}

/// Compares exact sensitivities with central differences.
macro_rules! check_sensitivities {
    ($market:expr, $instrument:expr) => {
        let (market, instrument) = (&$market, &$instrument);
        for curve in ["ESTR", "EURIBOR-3M"] {
            let exact = instrument.quote_sensitivities(market, curve).unwrap();
            let bumped: Vec<f64> = market
                .quotes(curve)
                .unwrap()
                .iter()
                .map(|(label, quote)| {
                    let step = if *quote > 1.0 { 1e-3 } else { 1e-5 };
                    let npv = |quote| {
                        let moved = market.with_quote(curve, label, quote).unwrap();
                        instrument.price(&moved).unwrap().npv
                    };
                    (npv(quote + step) - npv(quote - step)) / (2.0 * step)
                })
                .collect();
            let largest = exact.iter().fold(1e-3f64, |a, x| a.max(x.abs()));
            for (exact, bumped) in exact.iter().zip(&bumped) {
                close(
                    *exact,
                    *bumped,
                    1e-6 * largest,
                    &format!("{instrument:?} {curve}"),
                );
            }
        }
    };
}

#[test]
fn sensitivities_match_differences() {
    let market = quoted(d("2026-03-16"));
    let schedule = every("2026-03-18", "2033-03-18", "3M").build().unwrap();
    let bond = Bond::fixed_rate(0.03, schedule.clone())
        .and_then(|bond| bond.with_face(1e6))
        .unwrap()
        .with_discount_curve("EURIBOR-3M");
    let floater = FloatingRateBond::new(TermIndex::Euribor3M, schedule.clone())
        .and_then(|bond| bond.with_face(1e6))
        .and_then(|bond| bond.with_spread(0.004))
        .unwrap()
        .with_discount_curve("ESTR");
    for frequency in [None, Some(2)] {
        let bond = bond.clone().with_z_spread(0.01, frequency).unwrap();
        check_sensitivities!(market, bond);
        let floater = floater.clone().with_z_spread(-0.002, frequency).unwrap();
        check_sensitivities!(market, floater);
    }
    let overnight = FloatingRateBond::new(OvernightIndex::Estr, schedule).unwrap();
    check_sensitivities!(market, overnight.with_face(1e6).unwrap());
    let today = market.as_of();
    let deposit = Deposit::new(TermIndex::Euribor3M, today, "9M".parse().unwrap()).unwrap();
    check_sensitivities!(market, deposit.with_notional(1e6).unwrap());
    let fra = Fra::new(TermIndex::Euribor3M, today, 7).unwrap();
    let fra = fra.with_notional(1e6).unwrap().with_discount_curve("ESTR");
    check_sensitivities!(market, fra);
    for index in [
        RateIndex::from(TermIndex::Euribor3M),
        OvernightIndex::Estr.into(),
    ] {
        let future = RateFuture::new(index, 2027, 3).unwrap();
        check_sensitivities!(market, future.with_notional(1e6).unwrap());
    }
}

#[test]
fn curve_inputs_are_worth_their_quotes() {
    let today = d("2026-03-16");
    let market = quoted(today);
    let deposit = Deposit::new(TermIndex::Euribor3M, today, "3M".parse().unwrap()).unwrap();
    close(
        deposit.price(&market).unwrap().fair_rate.unwrap(),
        0.0209,
        1e-12,
        "deposit",
    );
    let future = RateFuture::new(TermIndex::Euribor3M, 2026, 6).unwrap();
    close(future.price(&market).unwrap().price, 97.85, 1e-10, "future");
}

#[test]
fn settled_instruments_are_worth_nothing() {
    let data = bonds();
    let market = market(&data);
    let old = every("2020-03-16", "2026-03-16", "1Y").build().unwrap();
    let old = Bond::fixed_rate(0.05, old)
        .unwrap()
        .with_discount_curve("ESTR");
    let value = old.price(&market).unwrap();
    assert_eq!([value.npv, value.clean_price, value.accrued], [0.0; 3]);
    let today = market.as_of();
    assert!(matches!(
        old.yield_at(100.0, today),
        Err(Error::OutOfRange(_))
    ));
    let past = old.z_spread(&market, 100.0, None);
    assert!(matches!(past, Err(Error::OutOfRange(_))));

    let fra = Fra::starting(TermIndex::Euribor3M, today).unwrap();
    let value = fra.price(&market).unwrap();
    assert_eq!((value.npv, value.fair_rate), (0.0, None));
    assert_eq!(
        fra.quote_sensitivities(&quoted(today), "ESTR").unwrap(),
        [0.0; 4]
    );
    let deposit = Deposit::starting(OvernightIndex::Estr, d("2025-09-15"), "6M".parse().unwrap());
    assert_eq!(deposit.unwrap().price(&market).unwrap().npv, 0.0);
    // An overnight loan made today has not been paid out yet.
    let tonight = Deposit::starting(OvernightIndex::Estr, today, "1D".parse().unwrap()).unwrap();
    let rate = tonight.price(&market).unwrap().fair_rate.unwrap();
    let npv = tonight
        .with_fixed_rate(rate)
        .unwrap()
        .price(&market)
        .unwrap()
        .npv;
    close(npv, 0.0, 1e-15, "overnight deposit");
}

#[test]
fn bad_input_gives_errors() {
    let schedule = every("2026-03-18", "2028-03-18", "6M").build().unwrap();
    let bond = Bond::fixed_rate(0.03, schedule.clone()).unwrap();
    let settlement = d("2026-03-18");
    let invalid = |result: oxi_ito::Result<f64>| {
        assert!(matches!(result, Err(Error::InvalidInput(_))), "{result:?}");
    };
    invalid(bond.price(&Market::new(settlement)).map(|v| v.npv)); // no curve named
    invalid(bond.yield_at(-1.0, settlement));
    invalid(bond.yield_at(f64::NAN, settlement));
    invalid(bond.clean_price_at(-2.0, settlement));
    invalid(
        bond.clone()
            .with_compounding(Compounding::Periodic(0))
            .map(|b| b.face()),
    );
    invalid(Bond::step_up(vec![], schedule.clone()).map(|b| b.face()));
    invalid(Bond::step_up(vec![0.01; 5], schedule.clone()).map(|b| b.face()));
    let floater = FloatingRateBond::new(TermIndex::Euribor6M, schedule).unwrap();
    let rules = OvernightAccrual::simple();
    invalid(floater.clone().with_accrual(rules).map(|b| b.face()));
    let missing = floater.price(&flat("2026-03-16", 0.02));
    assert!(matches!(missing, Err(Error::MissingCurve(_))));
    invalid(Fra::starting(TermIndex::Euribor3M, d("2026-03-21")).map(|f| f.notional()));
    invalid(RateFuture::new(OvernightIndex::Sofr, 2026, 13).map(|f| f.notional()));
    let monthly = RateFuture::new(TermIndex::Euribor1M, 2026, 6);
    assert!(matches!(monthly, Err(Error::Unsupported(_))));
}

proptest! {
    #[test]
    fn yields_and_prices_are_inverse(
        coupon in 0.0..0.15f64,
        y in -0.05..0.5f64,
        months in 3i32..480,
        day in 0i32..700,
        kind in 0usize..5,
    ) {
        let start = d("2026-01-31");
        let end = start.add_tenor(Tenor::new(24 + months, oxi_ito::TimeUnit::Months)).unwrap();
        let schedule = every("2026-01-31", &end.to_string(), "6M").with_end_of_month(true);
        let compounding = [
            Compounding::Simple,
            Compounding::Continuous,
            Compounding::Periodic(2),
            Compounding::SimpleThenPeriodic(2),
            Compounding::PeriodicThenSimple(2),
        ][kind];
        let bond = Bond::fixed_rate(coupon, schedule.build().unwrap())
            .and_then(|bond| bond.with_compounding(compounding))
            .and_then(|bond| bond.with_ex_coupon(7, Calendar::None))
            .unwrap();
        let settlement = start.add_days(day).unwrap();
        let price = bond.clean_price_at(y, settlement).unwrap();
        let found = bond.yield_at(price, settlement).unwrap();
        let again = bond.clean_price_at(found, settlement).unwrap();
        prop_assert!((again - price).abs() < 1e-9 * price.abs().max(1.0));
        prop_assert!((found - y).abs() < 1e-8);
    }
}
