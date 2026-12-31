// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Simulated options on paths and on several underlyings, and their Greeks, against closed
//! forms and finite differences.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use std::sync::Arc;

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    AsianOption, Barrier, BarrierOption, BasketOption, Currency, Date, DayCount, DigitalOption,
    DiscountCurve, Error, EuropeanOption, FiniteDifferenceEngine, Knock, LookbackOption, Market,
    MonteCarloEngine, OptionKind, OptionValue, PathOption, PathPayoff, Paths, Payout,
    PricingEngine, RainbowOption, Result, SimulatedValue, SpreadOption, TouchOption, Underlying,
    Volatility,
};

const MC: fn() -> MonteCarloEngine = MonteCarloEngine::default;

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

const NAMES: [&str; 4] = ["S", "T", "U", "EURUSD"];

/// Shares S, T and U, of which S can pay cash dividends and have a smile.
fn market(cash: bool, smile: bool) -> Market {
    let flat = |rate| DiscountCurve::flat(d("2026-03-16"), rate, DayCount::Actual365Fixed).unwrap();
    let share = |spot| Underlying::new(spot, "r").unwrap().with_dividend_curve("q");
    let dividends = [(d("2026-06-15"), 3.0), (d("2026-12-15"), 3.0)];
    let first = if cash {
        share(100.0).with_cash_dividends(&dividends).unwrap()
    } else {
        share(100.0)
    };
    let row = |atm: f64| -> Vec<(f64, f64)> {
        let skew = [
            (60.0, 0.09),
            (80.0, 0.04),
            (100.0, 0.0),
            (120.0, -0.02),
            (150.0, -0.03),
        ];
        skew.map(|(k, more)| (k, atm + more)).to_vec()
    };
    let volatility = if smile {
        Volatility::by_strike(&[(d("2026-09-18"), row(0.25)), (d("2027-03-19"), row(0.25))])
            .unwrap()
            .with_cubic_strikes()
            .unwrap()
    } else {
        Volatility::flat(0.25).unwrap()
    };
    let pair = Underlying::fx("EURUSD".parse().unwrap(), 1.17, "q", "r").unwrap();
    let mut market = Market::new(d("2026-03-16"))
        .with_curve("r", flat(0.04))
        .with_curve("q", flat(0.015))
        .with_underlying("S", first)
        .with_volatility("S", volatility)
        .unwrap()
        .with_underlying("EURUSD", pair)
        .with_volatility("EURUSD", Volatility::flat(0.08).unwrap())
        .unwrap();
    for (name, spot, volatility) in [("T", 95.0, 0.35), ("U", 105.0, 0.2)] {
        market = market
            .with_underlying(name, share(spot))
            .with_volatility(name, Volatility::flat(volatility).unwrap())
            .unwrap();
    }
    let mut pairs = Vec::new();
    for (i, first) in NAMES.iter().enumerate() {
        for second in &NAMES[i + 1..] {
            pairs.push((*first, *second, 0.4 - 0.1 * i as f64));
        }
    }
    market.with_correlations(&pairs).unwrap()
}

const EXPIRY: &str = "2027-03-19";

fn monthly() -> Vec<Date> {
    [
        "2026-04-16",
        "2026-07-16",
        "2026-10-16",
        "2027-01-15",
        "2027-03-19",
    ]
    .map(d)
    .to_vec()
}

fn simulate<T>(engine: MonteCarloEngine, option: &T, market: &Market) -> SimulatedValue
where
    MonteCarloEngine: PricingEngine<T, Output = SimulatedValue>,
{
    engine.price(option, market).unwrap()
}

/// Within some standard errors and an error of the method compared with.
fn close(what: &str, value: &SimulatedValue, exact: f64, method: f64) {
    let limit = 4.0 * value.standard_error + method;
    let error = value.npv - exact;
    assert!(
        error.abs() <= limit,
        "{what}: {} against {exact}: {error} {limit}",
        value.npv
    );
}

#[test]
fn averages_match_closed_forms() {
    for (cash, smile) in [(false, false), (true, false)] {
        let market = market(cash, smile);
        for kind in [Call, Put] {
            for geometric in [false, true] {
                let option = AsianOption::new("S", kind, 100.0, d(EXPIRY), &monthly()).unwrap();
                let option = if geometric {
                    option.with_geometric_average()
                } else {
                    option
                };
                let fine = option
                    .clone()
                    .with_finite_differences(FiniteDifferenceEngine::default());
                let exact = if cash {
                    fine.price(&market)
                } else {
                    option.price(&market)
                };
                let exact = exact.unwrap().npv;
                let value = simulate(MC(), &option, &market);
                close("average", &value, exact, if cash { 3e-3 } else { 5e-4 });
            }
        }
    }
}

/// The geometric average takes away most of the chance. A payoff of one's own does without.
#[test]
fn averages_have_a_control() {
    let market = market(false, false);
    let average = AsianOption::new("S", Call, 100.0, d(EXPIRY), &monthly()).unwrap();
    let own = PathOption::new(&["S"], Arc::new(Twin::Average), &monthly(), d(EXPIRY)).unwrap();
    for (engine, share) in [(MC(), 0.5), (MC().with_random_numbers(), 0.1)] {
        let (with, without) = (
            simulate(engine, &average, &market),
            simulate(engine, &own, &market),
        );
        let (with, without) = (with.standard_error, without.standard_error);
        assert!(with < share * without, "{with} {without}");
    }
}

#[test]
fn averages_that_have_begun() {
    let market = market(false, false);
    let mut dates = monthly();
    dates.extend(["2026-02-16", "2026-03-16"].map(d));
    let market = market
        .with_past_prices("S", &[(d("2026-02-16"), 90.0)])
        .unwrap();
    for strike in [10.0, 95.0] {
        let option = AsianOption::new("S", Call, strike, d(EXPIRY), &dates).unwrap();
        let value = simulate(MC(), &option, &market);
        close("begun", &value, option.price(&market).unwrap().npv, 5e-4);
    }
    // Once all prices are known, nothing is left to chance.
    let known = AsianOption::new("S", Call, 85.0, d(EXPIRY), &dates[5..]).unwrap();
    let value = simulate(MC(), &known, &market);
    close("known", &value, known.price(&market).unwrap().npv, 1e-9);
}

/// A smile, with local volatility on both sides.
#[test]
fn averages_on_a_smile() {
    let market = market(true, true);
    let grid = FiniteDifferenceEngine::default().with_local_volatility();
    let option = AsianOption::new("S", Call, 100.0, d(EXPIRY), &monthly()).unwrap();
    let exact = grid.price(&option, &market).unwrap().npv;
    let value = simulate(MC().with_local_volatility(), &option, &market);
    close("smile", &value, exact, 0.01);
}

/// If the price does not drift, a call and a put on the average less the price at expiry
/// differ by nothing, and both match a spread option if the average has one date.
#[test]
fn average_strikes() {
    let market = market(false, false);
    let dates = monthly();
    let option = |kind, geometric: bool, dates: &[Date]| {
        let option = AsianOption::floating("S", kind, d(EXPIRY), dates).unwrap();
        if geometric {
            option.with_geometric_average()
        } else {
            option
        }
    };
    for geometric in [false, true] {
        let [call, put] =
            [Call, Put].map(|kind| simulate(MC(), &option(kind, geometric, &dates), &market));
        assert!(call.npv > put.npv && put.npv > 0.0);
        // A call less a put pays the price less the average.
        if !geometric {
            let forward = |date| market.forward("S", date).unwrap();
            let mean = dates.iter().map(|&date| forward(date)).sum::<f64>() / dates.len() as f64;
            let discount = market.curve("r").unwrap().discount(d(EXPIRY)).unwrap();
            let gap = (forward(d(EXPIRY)) - mean) * discount;
            assert!((call.npv - put.npv - gap).abs() < 1e-3);
        }
    }
    // An option that starts later: Black's formula with two forwards.
    let start = d("2026-10-16");
    let late = simulate(MC(), &option(Call, false, &[start]), &market);
    let years = f64::from(d(EXPIRY).unix_days() - start.unix_days()) / 365.0;
    let forward = |date| market.forward("S", date).unwrap();
    let discount = market.curve("r").unwrap().discount(d(EXPIRY)).unwrap();
    let exact = oxi_ito::black_price(
        Call,
        forward(d(EXPIRY)),
        forward(start),
        0.25,
        years,
        discount,
    );
    close("forward start", &late, exact.unwrap(), 1e-9);
    let floating = option(Call, false, &dates);
    assert!(matches!(
        floating.price(&market),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn extremes_match_finite_differences() {
    let fine = FiniteDifferenceEngine::default()
        .with_size(250, 250)
        .unwrap();
    for (cash, smile) in [(false, false), (true, false), (true, true)] {
        let market = market(cash, smile);
        let grid = if smile {
            fine.with_local_volatility()
        } else {
            fine
        };
        // The length of steps with local volatility adds an error.
        let method = if smile { 0.03 } else { 0.01 };
        for kind in [Call, Put] {
            let fixed = LookbackOption::fixed("S", kind, 100.0, d(EXPIRY)).unwrap();
            let floating = LookbackOption::floating("S", kind, d(EXPIRY));
            let daily = floating.clone().watched_daily();
            let mut dates = monthly();
            let dated = fixed.clone().watched_on(&dates).unwrap();
            dates.push(d("2026-03-16"));
            let started = floating.watched_on(&dates).unwrap();
            for option in [
                daily,
                dated,
                started,
                fixed.with_extreme(99.0).unwrap().watched_daily(),
            ] {
                let exact = grid.price(&option, &market).unwrap().npv;
                let engine = MC().with_paths(1 << 14).unwrap();
                close(
                    &format!("{option:?}"),
                    &simulate(engine, &option, &market),
                    exact,
                    method,
                );
            }
        }
    }
}

#[test]
fn extremes_that_only_a_simulation_can_value() {
    let market = market(false, false);
    let option = LookbackOption::floating("S", Call, d(EXPIRY));
    let ahead = option.clone().watched_on(&monthly()[1..4]).unwrap();
    assert!(matches!(ahead.price(&market), Err(Error::Unsupported(_))));
    let value = simulate(MC(), &ahead, &market);
    let single = option.clone().watched_on(&monthly()[2..3]).unwrap();
    // More dates give a better price, and one date is a forward start.
    assert!(value.npv > simulate(MC(), &single, &market).npv);
    assert!(matches!(
        MC().price(&option, &market),
        Err(Error::Unsupported(_))
    ));
}

fn barriers() -> Vec<BarrierOption> {
    let dates = &monthly()[..4];
    let mut all = Vec::new();
    for (kind, barrier) in [
        (Call, Barrier::below(88.0).unwrap()),
        (Put, Barrier::above(112.0).unwrap()),
        (Call, Barrier::outside(80.0, 130.0).unwrap()),
    ] {
        for knock in [Knock::In, Knock::Out] {
            let option = |barrier| {
                let option = BarrierOption::new("S", kind, 100.0, d(EXPIRY), knock, barrier);
                option.unwrap().with_rebate(4.0).unwrap()
            };
            all.push(option(barrier.watched_daily()));
            all.push(option(barrier).watched_on(dates).unwrap());
            all.push(
                option(barrier)
                    .watched_on(&monthly())
                    .unwrap()
                    .with_rebate_at_expiry(),
            );
        }
    }
    all
}

#[test]
fn barriers_match_finite_differences() {
    let fine = FiniteDifferenceEngine::default()
        .with_size(800, 400)
        .unwrap();
    for (cash, smile) in [(false, false), (true, false), (true, true)] {
        let market = market(cash, smile);
        for option in barriers() {
            let exact = fine.price(&option, &market).unwrap().npv;
            let value = simulate(MC().with_paths(1 << 15).unwrap(), &option, &market);
            close(&format!("{cash} {smile} {option:?}"), &value, exact, 5e-3);
        }
    }
}

#[test]
fn barriers_with_local_volatility() {
    let market = market(true, true);
    let fine = FiniteDifferenceEngine::default()
        .with_size(400, 400)
        .unwrap();
    for option in barriers().into_iter().skip(1).step_by(3) {
        let exact = fine
            .with_local_volatility()
            .price(&option, &market)
            .unwrap()
            .npv;
        let engine = MC().with_paths(1 << 15).unwrap().with_local_volatility();
        close(
            &format!("{option:?}"),
            &simulate(engine, &option, &market),
            exact,
            0.02,
        );
    }
}

#[test]
fn touches_match_finite_differences() {
    let market = market(true, false);
    let fine = FiniteDifferenceEngine::default()
        .with_size(800, 400)
        .unwrap();
    for barrier in [
        Barrier::below(85.0).unwrap(),
        Barrier::outside(80.0, 125.0).unwrap(),
    ] {
        for payout in [Payout::Cash(100.0), Payout::Asset] {
            let one = TouchOption::one_touch("S", barrier, d(EXPIRY), payout).unwrap();
            let none = TouchOption::no_touch("S", barrier, d(EXPIRY), payout).unwrap();
            for option in [one.clone(), one.paid_at_expiry(), none] {
                let option = option.watched_on(&monthly()).unwrap();
                let exact = fine.price(&option, &market).unwrap().npv;
                close(
                    &format!("{option:?}"),
                    &simulate(MC(), &option, &market),
                    exact,
                    0.03,
                );
            }
        }
    }
}

/// Only the dates given count, also today and at expiry.
#[test]
fn dates_that_count() {
    let market = market(false, false);
    let (today, expiry) = (d("2026-03-16"), d(EXPIRY));
    let barrier = Barrier::above(99.0).unwrap(); // the price is above it now
    let option = |dates: &[Date], expiry| {
        TouchOption::one_touch("S", barrier, expiry, Payout::Cash(1.0))
            .unwrap()
            .watched_on(dates)
            .unwrap()
    };
    let grid = |o: &TouchOption| o.price(&market).unwrap().npv;
    let now = option(&[today, expiry], expiry);
    assert!((grid(&now) - 1.0).abs() < 1e-12);
    assert!((simulate(MC(), &now, &market).npv - 1.0).abs() < 1e-12);
    // At expiry only, it is a digital option.
    let last = option(&[expiry], expiry);
    let digital = DigitalOption::new("S", Call, 99.0, expiry, Payout::Cash(1.0)).unwrap();
    let exact = digital.price(&market).unwrap().npv;
    assert!((grid(&last) - exact).abs() < 1e-3);
    close("digital", &simulate(MC(), &last, &market), exact, 0.0);
    // Dates in the past do not count, and neither does today if it is not given.
    let past = option(&[d("2026-03-13")], expiry);
    assert_eq!(
        (grid(&past), simulate(MC(), &past, &market).npv),
        (0.0, 0.0)
    );
    let ends_now = option(&[d("2026-03-13")], today);
    assert_eq!(
        (grid(&ends_now), simulate(MC(), &ends_now, &market).npv),
        (0.0, 0.0)
    );
    let ends_now = option(&[today], today);
    assert_eq!(
        (grid(&ends_now), simulate(MC(), &ends_now, &market).npv),
        (1.0, 1.0)
    );
    let one = TouchOption::one_touch("S", barrier, expiry, Payout::Cash(1.0)).unwrap();
    for bad in [&[][..], &[today, today], &[d("2027-03-20")]] {
        assert!(one.clone().watched_on(bad).is_err());
    }
}

#[test]
fn quantos_on_paths() {
    let market = market(false, true);
    let barrier = Barrier::below(88.0).unwrap();
    let option = BarrierOption::new("S", Call, 100.0, d(EXPIRY), Knock::Out, barrier).unwrap();
    let option = option.paid_in(Currency::Eur, "EURUSD", 0.9).unwrap();
    let option = option.watched_on(&monthly()).unwrap();
    let fine = FiniteDifferenceEngine::default()
        .with_size(800, 400)
        .unwrap();
    let exact = fine.price(&option, &market).unwrap().npv;
    close("quanto", &simulate(MC(), &option, &market), exact, 3e-3);
}

fn three(kind: OptionKind) -> BasketOption {
    let weights = [("S", 0.5), ("T", 0.8), ("U", -0.3)];
    BasketOption::new(&weights, kind, 100.0, d(EXPIRY)).unwrap()
}

#[test]
fn several_underlyings_match_closed_forms() {
    for (cash, smile) in [(false, false), (true, true)] {
        let market = market(cash, smile);
        for kind in [Call, Put] {
            for best in [true, false] {
                let make = if best {
                    RainbowOption::best_of
                } else {
                    RainbowOption::worst_of
                };
                let option = make("S", "T", kind, 100.0, d(EXPIRY)).unwrap();
                let exact = option.price(&market).unwrap().npv;
                close("rainbow", &simulate(MC(), &option, &market), exact, 0.0);
            }
            let spread = SpreadOption::new("S", "T", kind, 5.0, d(EXPIRY)).unwrap();
            let exact = spread.price(&market).unwrap().npv;
            close("spread", &simulate(MC(), &spread, &market), exact, 5e-4);
            let exact = three(kind).price(&market).unwrap().npv;
            close(
                "basket",
                &simulate(MC(), &three(kind), &market),
                exact,
                5e-4,
            );
        }
    }
    // Shares and exchange rates settle on different days.
    let weights = [("S", 0.5), ("EURUSD", 50.0)];
    let mixed = BasketOption::new(&weights, Call, 105.0, d(EXPIRY)).unwrap();
    let market = market(false, false);
    let exact = mixed.price(&market).unwrap().npv;
    close("mixed", &simulate(MC(), &mixed, &market), exact, 1e-3);
}

/// One underlying in a basket must give back what it is worth alone, with local volatility and
/// dividends too, next to others that have none.
#[test]
fn baskets_with_local_volatility_keep_each_smile() {
    let market = market(true, true);
    for strike in [80.0, 100.0, 125.0] {
        let alone = EuropeanOption::new("S", Call, strike, d(EXPIRY)).unwrap();
        let exact = alone.price(&market).unwrap().npv;
        let weights = [("S", 1.0), ("T", 0.0), ("U", 0.0)];
        let basket = BasketOption::new(&weights, Call, strike, d(EXPIRY)).unwrap();
        let value = simulate(MC().with_local_volatility(), &basket, &market);
        close("alone", &value, exact, 0.01);
        let weights = [("S", 0.0), ("T", 1.0)];
        let other = BasketOption::new(&weights, Call, strike, d(EXPIRY)).unwrap();
        let exact = EuropeanOption::new("T", Call, strike, d(EXPIRY)).unwrap();
        let value = simulate(MC().with_local_volatility(), &other, &market);
        close("other", &value, exact.price(&market).unwrap().npv, 1e-9);
    }
}

#[test]
fn best_of_many() {
    let market = market(false, false);
    let value = |names: &[&str], best| {
        let option = RainbowOption::of_many(names, Call, best, 100.0, d(EXPIRY)).unwrap();
        simulate(MC(), &option, &market)
    };
    let two = RainbowOption::best_of("S", "T", Call, 100.0, d(EXPIRY)).unwrap();
    close(
        "two",
        &value(&["S", "T"], true),
        two.price(&market).unwrap().npv,
        0.0,
    );
    assert!(value(&["S", "T", "U"], true).npv > value(&["S", "T"], true).npv);
    assert!(value(&["S", "T", "U"], false).npv < value(&["S", "T"], false).npv);
    let three = RainbowOption::of_many(&["S", "T", "U"], Call, true, 100.0, d(EXPIRY)).unwrap();
    assert!(matches!(three.price(&market), Err(Error::Unsupported(_))));
    assert!(RainbowOption::of_many(&["S"], Call, true, 100.0, d(EXPIRY)).is_err());
}

/// The same payoffs as built-in options.
#[derive(Debug)]
enum Twin {
    Average,
    KnockedOut,
    Spread,
}

impl PathPayoff for Twin {
    fn values(&self, paths: &Paths<'_>) -> Result<Vec<f64>> {
        let last = paths.dates() - 1;
        let one = |i: usize| match self {
            Self::Average => {
                let path = paths.path(i);
                (path.iter().sum::<f64>() / path.len() as f64 - 100.0).max(0.0)
            }
            Self::KnockedOut if paths.path(i).iter().any(|&p| p <= 88.0) => 0.0,
            Self::KnockedOut => (paths.price(i, last, 0) - 100.0).max(0.0),
            Self::Spread => (paths.price(i, last, 0) - paths.price(i, last, 1) - 5.0).max(0.0),
        };
        Ok((0..paths.count()).map(one).collect())
    }
}

#[test]
fn payoffs_of_your_own() {
    let market = market(true, false);
    let expiry = d(EXPIRY);
    let own = |names: &[&str], twin, dates: &[Date]| {
        let option = PathOption::new(names, Arc::new(twin), dates, expiry).unwrap();
        simulate(MC(), &option, &market).npv
    };
    let dates = monthly();
    let average = AsianOption::new("S", Call, 100.0, expiry, &dates).unwrap();
    // Dividends rule out the control, so both average the same.
    let gap = own(&["S"], Twin::Average, &dates) - simulate(MC(), &average, &market).npv;
    assert!(gap.abs() < 1e-10, "{gap}");
    let barrier = Barrier::below(88.0).unwrap();
    let out = BarrierOption::new("S", Call, 100.0, expiry, Knock::Out, barrier).unwrap();
    let out = out.watched_on(&dates).unwrap();
    let gap = own(&["S"], Twin::KnockedOut, &dates) - simulate(MC(), &out, &market).npv;
    assert!(gap.abs() < 1e-10, "{gap}");
    let spread = SpreadOption::new("S", "T", Call, 5.0, expiry).unwrap();
    let gap = own(&["S", "T"], Twin::Spread, &[expiry]) - simulate(MC(), &spread, &market).npv;
    assert!(gap.abs() < 1e-10, "{gap}");
    // Prices that are known already.
    let past = d("2026-02-16");
    let mut dates = dates;
    dates.push(past);
    let known = market.with_past_prices("S", &[(past, 91.0)]).unwrap();
    let average = AsianOption::new("S", Call, 100.0, expiry, &dates).unwrap();
    let option = PathOption::new(&["S"], Arc::new(Twin::Average), &dates, expiry).unwrap();
    let gap = simulate(MC(), &option, &known).npv - simulate(MC(), &average, &known).npv;
    assert!(gap.abs() < 1e-10, "{gap}");
    assert!(matches!(
        MC().price(&option, &market),
        Err(Error::MissingFixing { .. })
    ));
}

/// Compares all Greeks of one underlying, with errors as shares of each.
fn greeks_match(what: &str, value: &SimulatedValue, exact: &OptionValue, share: f64, noise: f64) {
    let (found, errors) = (
        value.greeks.as_ref().unwrap(),
        value.greek_errors.as_ref().unwrap(),
    );
    let (own, own_errors) = (&found.underlyings[0], &errors.underlyings[0]);
    for (name, x, error, exact) in [
        ("delta", own.delta, own_errors.delta, exact.delta),
        ("gamma", own.gamma, own_errors.gamma, exact.gamma),
        ("vega", own.vega, own_errors.vega, exact.vega),
        (
            "dividend rho",
            own.dividend_rho,
            own_errors.dividend_rho,
            exact.dividend_rho,
        ),
        ("rho", found.rho, errors.rho, exact.rho),
    ] {
        let limit = 4.0 * error + share * exact.abs();
        assert!(
            (x - exact).abs() <= limit,
            "{what} {name}: {x} {exact}, error {error}"
        );
        assert!(
            error < noise * exact.abs(),
            "{what} {name}: {x} has an error of {error}"
        );
    }
}

#[test]
fn greeks_match_other_methods() {
    let engine = MC().with_greeks();
    let expiry = d(EXPIRY);
    for (cash, smile) in [(false, false), (true, false), (false, true), (true, true)] {
        let market = market(cash, smile);
        let call = EuropeanOption::new("S", Call, 105.0, expiry).unwrap();
        let call = call.with_quantity(-3.0).unwrap();
        let value = simulate(engine, &call, &market);
        greeks_match(
            "european",
            &value,
            &call.price(&market).unwrap(),
            5e-3,
            0.05,
        );
        let digital = DigitalOption::new("S", Call, 95.0, expiry, Payout::Cash(100.0)).unwrap();
        if !smile {
            // Vega goes through zero nearby.
            let strike = digital.price(&market).unwrap();
            greeks_match(
                "digital",
                &simulate(engine, &digital, &market),
                &strike,
                0.03,
                0.15,
            );
        }
        let average = AsianOption::new("S", Call, 100.0, expiry, &monthly()).unwrap();
        if !smile {
            let exact = average.price(&market).unwrap();
            greeks_match(
                "average",
                &simulate(engine, &average, &market),
                &exact,
                5e-3,
                0.05,
            );
        }
        let barrier = Barrier::below(85.0).unwrap();
        let out = BarrierOption::new("S", Call, 100.0, expiry, Knock::Out, barrier).unwrap();
        let out = out.watched_on(&monthly()).unwrap();
        let grid = FiniteDifferenceEngine::default()
            .with_size(800, 400)
            .unwrap();
        let exact = grid.price(&out, &market).unwrap();
        greeks_match(
            "barrier",
            &simulate(engine, &out, &market),
            &exact,
            0.03,
            0.15,
        );
    }
    let market = market(false, false);
    let rate = EuropeanOption::new("EURUSD", Put, 1.2, expiry).unwrap();
    let exact = rate.price(&market).unwrap();
    greeks_match(
        "currency",
        &simulate(engine, &rate, &market),
        &exact,
        5e-3,
        0.05,
    );
}

/// With local volatility, Greeks keep the volatility at each price and moment.
#[test]
fn greeks_with_local_volatility() {
    let market = market(true, true);
    let call = EuropeanOption::new("S", Call, 105.0, d(EXPIRY)).unwrap();
    let grid = FiniteDifferenceEngine::default().with_local_volatility();
    let exact = grid.price(&call, &market).unwrap();
    let engine = MC().with_greeks().with_local_volatility();
    greeks_match(
        "local",
        &simulate(engine, &call, &market),
        &exact,
        0.01,
        0.05,
    );
}

#[test]
fn greeks_of_baskets() {
    let market = market(false, false);
    let exact = three(Call).price(&market).unwrap();
    let value = simulate(MC().with_greeks(), &three(Call), &market);
    let (found, errors) = (value.greeks.unwrap(), value.greek_errors.unwrap());
    let near = |x: f64, error: f64, exact: f64| {
        assert!(
            (x - exact).abs() < 4.0 * error + 5e-3 * exact.abs(),
            "{x} {exact} {error}"
        );
    };
    near(found.rho, errors.rho, exact.rho);
    for ((x, error), exact) in found
        .underlyings
        .iter()
        .zip(&errors.underlyings)
        .zip(&exact.underlyings)
    {
        assert_eq!(x.name, exact.name);
        near(x.delta, error.delta, exact.delta);
        near(x.gamma, error.gamma, exact.gamma);
        near(x.vega, error.vega, exact.vega);
        near(x.dividend_rho, error.dividend_rho, exact.dividend_rho);
    }
}

/// Greeks do not change the value itself.
#[test]
fn greeks_come_on_top() {
    let market = market(true, true);
    let option = &barriers()[1];
    let (plain, more) = (MC(), MC().with_greeks());
    let (plain, more) = (
        simulate(plain, option, &market),
        simulate(more, option, &market),
    );
    assert_eq!(plain.npv.to_bits(), more.npv.to_bits());
    assert_eq!((plain.greeks, more.greeks.is_some()), (None, true));
}

/// The same bits on every platform and for any number of threads.
#[test]
fn values_never_change() {
    let market = market(true, true);
    let engine = MC().with_paths(8192).unwrap();
    let bits = |value: SimulatedValue| {
        let rho = value.greeks.map_or(0.0, |g| g.rho);
        (
            value.npv.to_bits(),
            value.standard_error.to_bits(),
            rho.to_bits(),
        )
    };
    let average = AsianOption::floating("S", Put, d(EXPIRY), &monthly()).unwrap();
    let found = [
        bits(simulate(engine.with_greeks(), &average, &market)),
        bits(simulate(
            engine.with_local_volatility(),
            &barriers()[2],
            &market,
        )),
        bits(simulate(engine.with_greeks(), &three(Call), &market)),
        bits(simulate(engine.with_random_numbers(), &three(Put), &market)),
    ];
    let expected = [
        (
            0x4015_7e68_cd07_a7db,
            0x3f73_2954_d928_8c38,
            0xc03a_2140_3b7c_3e16,
        ),
        (0x4003_b5f2_0bcd_ca82, 0x3f92_1b63_0cab_4efc, 0),
        (
            0x4023_f532_675c_65de,
            0x3f83_40a1_72e6_f2db,
            0x4042_2828_618b_fee0,
        ),
        (0x402f_7c89_48ec_0c04, 0x3fc8_8e73_a27a_1eb2, 0),
    ];
    assert_eq!(found, expected, "{found:#x?}");
}

/// The error of a value is right for averages, for which a control is used, and for Greeks.
#[test]
fn standard_errors_are_right() {
    let market = market(false, false);
    let average = AsianOption::new("S", Call, 100.0, d(EXPIRY), &monthly()).unwrap();
    let engine = MC()
        .with_random_numbers()
        .with_paths(2048)
        .unwrap()
        .with_greeks();
    let runs: Vec<_> = (0..400)
        .map(|seed| simulate(engine.with_seed(seed), &average, &market))
        .collect();
    type Pick = fn(&SimulatedValue) -> (f64, f64);
    let picks: [Pick; 3] = [
        |v| (v.npv, v.standard_error),
        |v| {
            let (g, e) = (v.greeks.as_ref().unwrap(), v.greek_errors.as_ref().unwrap());
            (g.underlyings[0].vega, e.underlyings[0].vega)
        },
        |v| {
            (
                v.greeks.as_ref().unwrap().rho,
                v.greek_errors.as_ref().unwrap().rho,
            )
        },
    ];
    for pick in picks {
        let count = runs.len() as f64;
        let mean = runs.iter().map(|v| pick(v).0).sum::<f64>() / count;
        let spread = runs.iter().map(|v| (pick(v).0 - mean).powi(2)).sum::<f64>() / (count - 1.0);
        let claimed = runs.iter().map(|v| pick(v).1.powi(2)).sum::<f64>() / count;
        // The spread of 400 runs is itself known within 7% for two standard errors.
        let ratio = (spread / claimed).sqrt();
        assert!((0.87..1.13).contains(&ratio), "{ratio}");
    }
}
