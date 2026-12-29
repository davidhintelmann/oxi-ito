// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. Lookback values with their sources are those of QuantLib v1.44.1
// test-suite/lookbackoptions.cpp.

//! Options on averages and extremes, and variance swaps.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use oxi_ito::{
    AsianEngine, AsianOption, Barrier, Calendar, CustomVolatility, Date, DayCount, DeltaConvention,
    DeltaSmile, DiscountCurve, Error, EuropeanOption, FiniteDifferenceEngine, LookbackOption,
    Market,
    OptionKind::{self, Call, Put},
    OptionValue, OvernightIndex, Payout, Result, TouchOption, Underlying, VarianceSwap, Volatility,
    price_many,
};
use serde_json::Value;

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

fn num(x: &Value) -> f64 {
    x.as_f64().unwrap()
}

fn text(x: &Value) -> &str {
    x.as_str().unwrap()
}

fn fixture() -> Value {
    let text = include_str!("../../../fixtures/averages_and_extremes.json");
    let file: Value = serde_json::from_str(text).unwrap();
    file["data"].clone()
}

fn market(rate: f64, dividend: f64, volatility: Volatility) -> Market {
    let today = d("2026-03-16");
    let curve = DiscountCurve::flat(today, rate, DayCount::Actual365Fixed).unwrap();
    let share = Underlying::new(100.0, "r").unwrap();
    Market::new(today)
        .with_curve("r", curve)
        .with_underlying("S", share.with_dividend_yield(dividend).unwrap())
        .with_volatility("S", volatility)
        .unwrap()
}

fn flat(rate: f64, dividend: f64, volatility: f64) -> Market {
    market(rate, dividend, Volatility::flat(volatility).unwrap())
}

fn assert_near(a: f64, b: f64, limit: f64, what: &str) {
    assert!((a - b).abs() <= limit, "{what}: {a} is not {b}");
}

#[test]
fn asian_options_match_quantlib() {
    for case in fixture()["asian"].as_array().unwrap() {
        let mut dates: Vec<Date> = (case["dates"].as_array().unwrap().iter())
            .map(|x| d(text(x)))
            .collect();
        let past = case["past"].as_array().unwrap().iter().map(num);
        let past: Vec<(Date, f64)> = (0..)
            .map(|i| d("2026-02-02").add_days(7 * i).unwrap())
            .zip(past)
            .collect();
        dates.extend(past.iter().map(|p| p.0));
        let market = flat(
            num(&case["rate"]),
            num(&case["dividend_yield"]),
            num(&case["volatility"]),
        );
        let market = market.with_past_prices("S", &past).unwrap();
        let (strike, expiry) = (num(&case["strike"]), d(text(&case["expiry"])));
        let mut sides = Vec::new();
        for kind in [Call, Put] {
            let expected = &case[kind.to_string()];
            let option = AsianOption::new("S", kind, strike, expiry, &dates).unwrap();
            let rough = option.clone().with_engine(AsianEngine::TurnbullWakeman);
            let check = |name: &str, found: OptionValue| {
                for (suffix, x) in [
                    ("", found.npv),
                    ("_delta", found.delta),
                    ("_gamma", found.gamma),
                ] {
                    let name = format!("{name}{suffix}");
                    assert_near(x, num(&expected[&name]), 1e-10, &name);
                }
            };
            check("turnbull_wakeman", rough.price(&market).unwrap());
            let mean = option.clone().with_geometric_average();
            check("geometric", mean.price(&market).unwrap());
            let npv = option.price(&market).unwrap().npv;
            // QuantLib's method is off by more than this if averaging starts late, where
            // its calls and puts also contradict each other.
            let limit = if dates.len() == 13 { 2e-2 } else { 4e-5 };
            assert_near(npv, num(&expected["choi"]), limit, "choi");
            sides.push(npv);
        }
        let discount = market.curve("r").unwrap().discount(expiry).unwrap();
        let rest = dates.iter().filter(|&&x| x > market.as_of());
        let ahead: f64 = rest.map(|&x| market.forward("S", x).unwrap()).sum();
        let sum = ahead + past.iter().map(|p| p.1).sum::<f64>();
        let parity = discount * (sum / dates.len() as f64 - strike);
        assert_near(sides[0] - sides[1], parity, 1e-5, "parity");
    }
}

#[test]
fn lookback_options_match_quantlib() {
    for case in fixture()["lookback"].as_array().unwrap() {
        let market = flat(
            num(&case["rate"]),
            num(&case["dividend_yield"]),
            num(&case["volatility"]),
        );
        let kind: OptionKind = text(&case["kind"]).parse().unwrap();
        let expiry = d(text(&case["expiry"]));
        let option = match case["strike"].as_f64() {
            Some(strike) => LookbackOption::fixed("S", kind, strike, expiry).unwrap(),
            None => LookbackOption::floating("S", kind, expiry),
        };
        let option = option.with_extreme(num(&case["extreme"])).unwrap();
        let npv = option.price(&market).unwrap().npv;
        let expected = num(&case["npv"]);
        assert_near(
            npv,
            expected,
            1e-10 * expected.max(1.0),
            &format!("{option:?}"),
        );
    }
}

#[test]
fn published_lookback_values_are_reproduced() {
    let today = d("2026-03-16");
    let price = |option: LookbackOption, spot: f64, rates: (f64, f64), volatility: f64| {
        let curve = |rate| DiscountCurve::flat(today, rate, DayCount::Actual360).unwrap();
        let surface = Volatility::flat(volatility).unwrap();
        let surface = surface.with_day_count(DayCount::Actual360).unwrap();
        let share = Underlying::new(spot, "r").unwrap();
        let market = Market::new(today)
            .with_curve("r", curve(rates.0))
            .with_curve("q", curve(rates.1))
            .with_underlying("S", share.with_dividend_curve("q"))
            .with_volatility("S", surface)
            .unwrap();
        option.price(&market).unwrap().npv
    };
    let after = |years: f64| today.add_days((360.0 * years).round() as i32).unwrap();
    // Haug, "Option pricing formulas" (1998), and Broadie, Glasserman and Kou (1999).
    for (kind, extreme, spot, q, r, years, volatility, expected) in [
        (Call, 100.0, 120.0, 0.06, 0.10, 0.5, 0.3, 25.3533),
        (Call, 100.0, 100.0, 0.0, 0.05, 1.0, 0.3, 23.7884),
        (Call, 100.0, 110.0, 0.0, 0.05, 0.2, 0.3, 14.4597),
        (Put, 100.0, 100.0, 0.0, 0.10, 0.5, 0.3, 15.3526),
        (Put, 120.0, 100.0, 0.0, 0.10, 0.5, 0.3, 21.0645),
    ] {
        let option = LookbackOption::floating("S", kind, after(years));
        let option = option.with_extreme(extreme).unwrap();
        assert_near(
            price(option, spot, (r, q), volatility),
            expected,
            1e-4,
            "floating",
        );
    }
    for (kind, strike, years, volatility, expected) in [
        (Call, 95.0, 0.5, 0.1, 13.2687),
        (Call, 105.0, 0.5, 0.3, 15.8512),
        (Call, 100.0, 1.0, 0.2, 21.5489),
        (Put, 95.0, 0.5, 0.2, 4.4448),
        (Put, 100.0, 1.0, 0.3, 16.3889),
        (Put, 105.0, 1.0, 0.1, 8.3321),
    ] {
        let option = LookbackOption::fixed("S", kind, strike, after(years)).unwrap();
        assert_near(
            price(option, 100.0, (0.1, 0.0), volatility),
            expected,
            1e-4,
            "fixed",
        );
    }
}

/// The highest price passes a level exactly if a touch option at the level pays, so fixed
/// lookbacks are worth touch options at all levels beyond the strike.
#[test]
fn lookbacks_are_worth_touch_options() {
    let expiry = d("2026-09-16");
    let grid = FiniteDifferenceEngine::default()
        .with_size(400, 400)
        .unwrap();
    for (rate, dividend) in [(0.04, 0.01), (0.03, 0.03)] {
        let market = flat(rate, dividend, 0.25);
        for (kind, strike) in [(Call, 108.0), (Put, 94.0)] {
            let sum = |daily: bool| {
                // Simpson's rule over the logarithm of the level.
                let (n, end) = (40, if kind == Call { 0.9 } else { -0.9 });
                let start = f64::ln(strike / 100.0);
                let step = (end - start) / f64::from(n);
                let mut total = 0.0;
                for i in 0..=n {
                    let level = 100.0 * (start + step * f64::from(i)).exp();
                    let barrier = if kind == Call {
                        Barrier::above(level)
                    } else {
                        Barrier::below(level)
                    };
                    let barrier = barrier.unwrap();
                    let barrier = if daily {
                        barrier.watched_daily()
                    } else {
                        barrier
                    };
                    let touch = TouchOption::one_touch("S", barrier, expiry, Payout::Cash(1.0));
                    let mut touch = touch.unwrap().paid_at_expiry();
                    if daily {
                        touch = touch.with_finite_differences(grid);
                    }
                    let weight = if i == 0 || i == n {
                        1.0
                    } else {
                        2.0 + 2.0 * f64::from(i % 2)
                    };
                    total += weight * step.abs() / 3.0 * level * touch.price(&market).unwrap().npv;
                }
                total
            };
            let option = LookbackOption::fixed("S", kind, strike, expiry).unwrap();
            let npv = option.price(&market).unwrap().npv;
            assert_near(npv, sum(false), 2e-4, "watched at all times");
            let daily = option.watched_daily().price(&market).unwrap().npv;
            assert_near(daily, sum(true), 0.03, "watched daily");
            assert!((npv - daily).abs() > 0.4);
        }
    }
}

#[test]
fn lookbacks_agree_where_formulas_meet() {
    // Across the change of method, and where the usual formula divides by zero.
    let expiry = d("2027-03-16");
    for kind in [Call, Put] {
        for extreme in [100.0, if kind == Call { 90.0 } else { 115.0 }] {
            let option = LookbackOption::floating("S", kind, expiry)
                .with_extreme(extreme)
                .unwrap();
            let at = |rate: f64| option.price(&flat(rate, 0.0, 0.2)).unwrap();
            for center in [0.0, 0.1, -0.1] {
                let values = [-1e-5, 0.0, 1e-5].map(|h| at(center + h).npv);
                assert_near(values[0] + values[2], 2.0 * values[1], 1e-6, "npv");
                let slope = (values[2] - values[0]) / 2e-5;
                let value = at(center);
                assert_near(slope, value.rho, 1e-4, "rho");
            }
        }
    }
    // Without volatility the price moves straight to its end.
    let option = LookbackOption::fixed("S", Call, 90.0, d("2026-03-16")).unwrap();
    assert_eq!(option.price(&flat(0.03, 0.0, 0.2)).unwrap().npv, 10.0);
    let option = option.with_extreme(112.0).unwrap();
    assert_eq!(option.price(&flat(0.03, 0.0, 0.2)).unwrap().npv, 22.0);
}

/// Variance on straight lines between strikes, and the same beyond them.
#[derive(Debug)]
struct Level(Vec<(f64, f64)>);

impl CustomVolatility for Level {
    fn volatility(&self, _: f64, strike: f64) -> Result<f64> {
        let points = &self.0;
        let after = points.partition_point(|p| p.0 < strike);
        if after == 0 || after == points.len() {
            return Ok(points[after.min(points.len() - 1)].1);
        }
        let ((k0, v0), (k1, v1)) = (points[after - 1], points[after]);
        let share = (strike - k0) / (k1 - k0);
        Ok(((1.0 - share) * v0 * v0 + share * v1 * v1).sqrt())
    }
}

#[test]
fn variance_swaps_match_quantlib() {
    let today = d("2026-03-16");
    for case in fixture()["variance_swaps"].as_array().unwrap() {
        let expiry = d(text(&case["expiry"]));
        let smile: Vec<(f64, f64)> = (case["smile"].as_array().unwrap().iter())
            .map(|p| (num(&p[0]), num(&p[1])))
            .collect();
        let market = market(
            num(&case["rate"]),
            0.0,
            Volatility::custom(Arc::new(Level(smile))),
        );
        // Variance per year of 365 days, as QuantLib has it.
        let days = f64::from(expiry.unix_days() - today.unix_days());
        let swap = VarianceSwap::new("S", 0.2, &[today, expiry]).unwrap();
        let swap = swap.with_annual_days(365.0 / days).unwrap();
        let variance = swap.fair_strike(&market).unwrap().powi(2);
        // Its sum over strikes is this far from the integral.
        assert_near(variance, num(&case["variance"]), 1e-5, "variance");
    }
}

#[test]
fn variance_follows_its_definition() {
    let (start, expiry) = (d("2026-03-02"), d("2026-06-18"));
    let dates: Vec<Date> = Calendar::Nyse.business_days(start, expiry).collect();
    let (past, n) = (
        dates.partition_point(|&x| x < d("2026-03-16")),
        dates.len() - 1,
    );
    let closes: Vec<f64> = (0..past).map(|i| 98.0 + (i as f64 * 1.7).sin()).collect();
    let prices: Vec<_> = dates.iter().copied().zip(closes.iter().copied()).collect();
    let market = flat(0.03, 0.01, 0.2);
    let swap = VarianceSwap::new("S", 0.22, &dates).unwrap();
    assert!(matches!(
        swap.price(&market),
        Err(Error::MissingFixing { .. })
    ));
    let market = market.with_past_prices("S", &prices).unwrap();

    let squares: f64 = closes.windows(2).map(|p| (p[1] / p[0]).ln().powi(2)).sum();
    let begun = (100.0f64 / closes[past - 1]).ln();
    let ahead = 0.04 * f64::from(expiry.unix_days() - market.as_of().unix_days()) / 365.0;
    let scale = 252.0 / n as f64;
    let variance = scale * (squares + begun * begun + ahead);
    let discount = market.curve("r").unwrap().discount(expiry).unwrap();
    let value = swap.price(&market).unwrap();
    assert_near(value.npv, discount * (variance - 0.22 * 0.22), 1e-13, "npv");
    assert_near(
        value.delta,
        discount * scale * 2.0 * begun / 100.0,
        1e-13,
        "delta",
    );
    assert_near(
        value.vega,
        discount * scale * 2.0 * ahead / 0.2,
        1e-10,
        "vega",
    );
    assert_near(
        swap.fair_strike(&market).unwrap(),
        variance.sqrt(),
        1e-13,
        "fair strike",
    );
    let realised = (squares * 252.0 / (past - 1) as f64).sqrt();
    assert_eq!(swap.realised_volatility(&market), Ok(Some(realised)));

    // A price for today ends the return that has begun, and starts one from there.
    let closed = market
        .with_past_prices("S", &[(market.as_of(), 100.0)])
        .unwrap();
    let after = swap.price(&closed).unwrap();
    assert_near(after.npv, value.npv, 1e-15, "npv");
    assert_near(after.delta, 0.0, 1e-15, "delta");

    // One percentage point above the strike gains about the vega notional.
    let large = swap.clone().with_vega_notional(1000.0).unwrap();
    assert_near(
        large.quantity() * (0.23f64.powi(2) - 0.22f64.powi(2)),
        1000.0,
        25.0,
        "vega",
    );

    // Variance between two later dates.
    let later = [d("2026-06-19"), d("2026-12-18")];
    let surface = Volatility::by_expiry(&[(later[0], 0.2), (later[1], 0.3)]).unwrap();
    let days = |x: Date| f64::from(x.unix_days() - market.as_of().unix_days());
    let between = 0.09 * days(later[1]) - 0.04 * days(later[0]);
    let swap = VarianceSwap::new("S", 0.3, &later)
        .unwrap()
        .with_annual_days(1.0)
        .unwrap();
    let market = market.with_volatility("S", surface).unwrap();
    let fair = swap.fair_strike(&market).unwrap();
    assert_near(fair * fair, between / 365.0, 1e-13, "forward variance");
    assert_eq!(swap.realised_volatility(&market), Ok(None));
}

#[test]
fn averages_so_far_count() {
    let (expiry, dates) = (
        d("2026-04-17"),
        ["2026-03-06", "2026-03-16", "2026-04-17"].map(d),
    );
    let market = flat(0.03, 0.0, 0.2);
    let option = AsianOption::new("S", Call, 100.0, expiry, &dates).unwrap();
    let error = option.price(&market).unwrap_err().to_string();
    assert_eq!(error, "missing S fixing for 2026-03-06");
    let market = market.with_past_prices("S", &[(dates[0], 104.0)]).unwrap();

    // Two prices are known, so the rest is an ordinary option on a third of the price.
    let ordinary = EuropeanOption::new("S", Call, 96.0, expiry).unwrap();
    let third = ordinary
        .with_quantity(1.0 / 3.0)
        .unwrap()
        .price(&market)
        .unwrap();
    for option in [
        option.clone(),
        option.clone().with_engine(AsianEngine::TurnbullWakeman),
    ] {
        let value = option.price(&market).unwrap();
        assert_near(value.npv, third.npv, 1e-12, "npv");
        assert_near(
            value.gamma,
            third.gamma * (1.0f64 + 100.0 / 96.0).powi(2),
            1e-12,
            "gamma: today's price also lowers the strike of the rest",
        );
        assert_near(value.vega, third.vega, 1e-10, "vega");
        // With today's price settled, nothing but the last one moves.
        let closed = market.with_past_prices("S", &[(dates[1], 100.0)]).unwrap();
        let value = option.price(&closed).unwrap();
        for (a, b) in [
            (value.npv, third.npv),
            (value.delta, third.delta),
            (value.gamma, third.gamma),
            (value.theta, third.theta),
            (value.rho, third.rho),
            (value.dividend_rho, third.dividend_rho),
        ] {
            assert_near(a, b, 1e-10, "Greeks of the rest");
        }
    }

    // Exercise can be certain long before expiry.
    let high = market.with_past_prices("S", &[(dates[0], 350.0)]).unwrap();
    let value = option.price(&high).unwrap();
    let curve = high.curve("r").unwrap();
    let forward = high.forward("S", expiry).unwrap();
    let expected = curve.discount(expiry).unwrap() * ((350.0 + 100.0 + forward) / 3.0 - 100.0);
    assert_near(value.npv, expected, 1e-12, "certain");
    assert_eq!((value.vega, value.gamma), (0.0, 0.0));
    let put = AsianOption::new("S", Put, 100.0, expiry, &dates).unwrap();
    assert_eq!(put.price(&high).unwrap().npv, 0.0);

    // On the last day and after it.
    let done = Market::new(expiry)
        .with_curve(
            "r",
            DiscountCurve::flat(expiry, 0.03, DayCount::Actual365Fixed).unwrap(),
        )
        .with_underlying("S", Underlying::new(107.0, "r").unwrap())
        .with_past_prices("S", &[(dates[0], 104.0), (dates[1], 101.0)])
        .unwrap();
    assert_near(option.price(&done).unwrap().npv, 4.0, 1e-13, "payoff");
    let mean = option.with_geometric_average().price(&done).unwrap().npv;
    assert_near(
        mean,
        (104.0f64 * 101.0 * 107.0).cbrt() - 100.0,
        1e-12,
        "payoff",
    );
}

#[test]
fn smiles_are_read_where_it_matters() {
    let (seen, expiry) = (d("2026-03-06"), d("2026-12-18"));
    let smile = vec![(70.0, 0.35), (100.0, 0.25), (130.0, 0.21)];
    let market = market(
        0.03,
        0.0,
        Volatility::by_strike(&[(expiry, smile)]).unwrap(),
    );
    let market = market.with_past_prices("S", &[(seen, 90.0)]).unwrap();
    // The last price must be 120 for an average of 105, so this is half an ordinary option.
    let ordinary = EuropeanOption::new("S", Call, 120.0, expiry).unwrap();
    let half = ordinary.with_quantity(0.5).unwrap().price(&market).unwrap();
    let asian = AsianOption::new("S", Call, 105.0, expiry, &[seen, expiry]).unwrap();
    for option in [
        asian.clone(),
        asian.with_engine(AsianEngine::TurnbullWakeman),
    ] {
        assert_near(
            option.price(&market).unwrap().npv,
            half.npv,
            1e-12,
            "average",
        );
    }
    // Once the price has been at 115, a lower strike only adds a certain amount.
    let lookback = |strike| {
        let option = LookbackOption::fixed("S", Call, strike, expiry).unwrap();
        let option = option.with_extreme(115.0).unwrap();
        option.price(&market).unwrap().npv
    };
    let discount = market.curve("r").unwrap().discount(expiry).unwrap();
    assert_near(
        lookback(80.0) - lookback(110.0),
        30.0 * discount,
        1e-12,
        "lookback",
    );
}

#[test]
fn bad_terms_are_refused() {
    let dates = ["2026-04-17", "2026-05-15"].map(d);
    let bad = |result: Result<AsianOption>| assert!(matches!(result, Err(Error::InvalidInput(_))));
    bad(AsianOption::new("S", Call, 100.0, dates[0], &dates));
    bad(AsianOption::new("S", Call, 100.0, dates[1], &[]));
    bad(AsianOption::new("S", Call, 0.0, dates[1], &dates));
    bad(AsianOption::new(
        "S",
        Call,
        100.0,
        dates[1],
        &[dates[0], dates[0]],
    ));
    assert!(VarianceSwap::new("S", 0.2, &dates[..1]).is_err());
    assert!(VarianceSwap::new("S", 0.2, &[dates[1], dates[0]]).is_err());
    assert!(VarianceSwap::new("S", -0.2, &dates).is_err());
    let free = VarianceSwap::new("S", 0.0, &dates).unwrap();
    assert!(free.clone().with_vega_notional(1.0).is_err());
    assert!(free.with_annual_days(0.0).is_err());
    assert!(LookbackOption::fixed("S", Call, f64::NAN, dates[0]).is_err());
    assert!(
        LookbackOption::floating("S", Call, dates[0])
            .with_extreme(0.0)
            .is_err()
    );

    let market = flat(0.03, 0.0, 0.2);
    assert!(market.with_past_prices("S", &[(dates[0], 100.0)]).is_err());
    assert!(
        market
            .with_past_prices("S", &[(d("2026-03-13"), -1.0)])
            .is_err()
    );

    // Cash dividends need a method that these do not have.
    let share = Underlying::new(100.0, "r").unwrap();
    let share = share.with_cash_dividends(&[(dates[0], 1.0)]).unwrap();
    let paying = market.with_underlying("S", share);
    let asian = AsianOption::new("S", Call, 100.0, dates[1], &dates).unwrap();
    let lookback = LookbackOption::floating("S", Call, dates[1]);
    let swap = VarianceSwap::new("S", 0.2, &dates).unwrap();
    for result in [
        asian.price(&paying),
        lookback.price(&paying),
        swap.price(&paying),
    ] {
        assert!(matches!(result, Err(Error::Unsupported(_))), "{result:?}");
    }
    assert!(matches!(
        swap.fair_strike(&paying),
        Err(Error::Unsupported(_))
    ));

    // Variance that falls cannot come from prices of one underlying.
    let falling = [
        (dates[0], vec![(100.0, 0.5)]),
        (dates[1], vec![(100.0, 0.2)]),
    ];
    let market = market
        .with_volatility("S", Volatility::by_strike(&falling).unwrap())
        .unwrap();
    let error = asian.price(&market).unwrap_err().to_string();
    assert!(
        error.contains("falls between 2026-04-17 and 2026-05-15"),
        "{error}"
    );

    let mixed: [&dyn oxi_ito::Instrument; 2] = [&lookback, &swap];
    assert_eq!(price_many(&mixed, &paying).ok(), None);
}

fn quoted_market() -> Market {
    let rates = [("1M", 0.036), ("6M", 0.037), ("1Y", 0.038), ("5Y", 0.036)];
    let share = Underlying::new(100.0, "SOFR").unwrap();
    let share = share.with_dividend_yield(0.01).unwrap();
    let pair = Underlying::fx("EURUSD".parse().unwrap(), 1.17, "ESTR", "SOFR").unwrap();
    let smile = |atm: f64| vec![(80.0, atm + 0.06), (100.0, atm), (120.0, atm - 0.03)];
    let smiles = [
        (d("2026-06-19"), smile(0.25)),
        (d("2027-06-18"), smile(0.24)),
    ];
    let convention = DeltaConvention::Spot;
    let deltas = ["2026-06-16", "2027-06-16"]
        .map(|x| DeltaSmile::new(d(x), convention, 0.075, &[(0.25, -0.006, 0.002)]));
    Market::new(d("2026-03-16"))
        .with_ois_curve(OvernightIndex::Sofr, &rates)
        .unwrap()
        .with_ois_curve(OvernightIndex::Estr, &[("6M", 0.020), ("5Y", 0.0229)])
        .unwrap()
        .with_underlying("S", share.clone())
        .with_volatility(
            "S",
            Volatility::by_strike(&smiles)
                .unwrap()
                .with_cubic_strikes()
                .unwrap(),
        )
        .unwrap()
        .with_underlying(
            "D",
            share
                .clone()
                .with_cash_dividends(&[(d("2026-08-13"), 3.0)])
                .unwrap(),
        )
        .with_volatility(
            "D",
            Volatility::by_expiry(&[(d("2026-06-19"), 0.3), (d("2027-06-18"), 0.25)]).unwrap(),
        )
        .unwrap()
        .with_underlying(
            "G",
            share
                .with_cash_dividends(&[(d("2026-08-13"), 3.0), (d("2027-02-11"), 2.0)])
                .unwrap(),
        )
        .with_volatility(
            "G",
            Volatility::by_strike(&smiles)
                .unwrap()
                .with_cubic_strikes()
                .unwrap(),
        )
        .unwrap()
        .with_underlying("EURUSD", pair)
        .with_volatility("EURUSD", Volatility::by_delta(&deltas).unwrap())
        .unwrap()
}

#[test]
fn sensitivities_match_differences() {
    let market = quoted_market();
    let expiry = d("2026-12-18");
    let dates = [
        "2026-04-17",
        "2026-08-21",
        "2026-10-16",
        "2026-11-20",
        "2026-12-18",
    ]
    .map(d);
    macro_rules! check {
        ($name:literal, $option:expr, $limit:expr) => {
            check!($name, $option, $limit, 1e-4)
        };
        ($name:literal, $option:expr, $limit:expr, $step:expr) => {{
            let option = $option;
            let value = option.price(&market).unwrap();
            let npv = |market: &Market| price_many(&[&option], market).unwrap()[0];
            assert_eq!(value.npv, npv(&market));
            let scale = value.vega.abs().max(value.rho.abs());
            let near = |ours: f64, other: f64, what: &str| {
                let gap = (ours - other).abs() / scale;
                assert!(gap < $limit, "{option:?} {what}: {ours} is not {other}");
            };
            for curve in ["SOFR", "ESTR"] {
                let slopes = option.quote_sensitivities(&market, curve).unwrap();
                for ((label, quote), slope) in market.quotes(curve).unwrap().iter().zip(slopes) {
                    let at = |by: f64| npv(&market.with_quote(curve, label, quote + by).unwrap());
                    near(slope, (at($step) - at(-$step)) / (2.0 * $step), label);
                }
            }
            let quotes = market.volatility_surface($name).unwrap().quotes();
            let slopes = option.volatility_sensitivities(&market).unwrap();
            assert_eq!(slopes.len(), quotes.len());
            for ((label, quote), slope) in quotes.iter().zip(slopes) {
                let at = |by: f64| {
                    let moved = market.with_volatility_quote($name, label, quote + by);
                    npv(&moved.unwrap())
                };
                near(slope, (at($step) - at(-$step)) / (2.0 * $step), label);
            }
        }};
    }
    macro_rules! check_all {
        ($name:literal, $strike:expr, $extreme:expr) => {
            let asian = |kind| AsianOption::new($name, kind, $strike, expiry, &dates).unwrap();
            // Its number of points can change with the market, which moves the price by 1e-5.
            check!($name, asian(Call), 1e-3, 2e-3);
            check!(
                $name,
                asian(Put).with_engine(AsianEngine::TurnbullWakeman),
                1e-6
            );
            check!($name, asian(Put).with_geometric_average(), 1e-6);
            let fixed = LookbackOption::fixed($name, Call, $strike, expiry).unwrap();
            check!($name, fixed.watched_daily(), 1e-6);
            let floating = LookbackOption::floating($name, Call, expiry);
            check!($name, floating.with_extreme($extreme).unwrap(), 1e-6);
            check!($name, VarianceSwap::new($name, 0.2, &dates).unwrap(), 1e-5);
        };
    }
    check_all!("S", 102.0, 91.0);
    check_all!("EURUSD", 1.18, 1.12);
}

#[test]
fn greeks_match_differences() {
    let (expiry, rate, dividend, volatility) = (d("2026-12-18"), 0.03, 0.01, 0.25);
    let dates = [
        "2026-04-17",
        "2026-08-21",
        "2026-10-16",
        "2026-11-20",
        "2026-12-18",
    ]
    .map(d);
    let base = flat(rate, dividend, volatility);
    let started = [d("2026-02-20"), d("2026-08-21"), expiry];
    let past = [(started[0], 97.0)];
    let base = base.with_past_prices("S", &past).unwrap();
    macro_rules! check {
        ($option:expr, $limit:expr) => {{
            let option = $option;
            let value = option.price(&base).unwrap();
            let npv = |m: Market| {
                option
                    .price(&m.with_past_prices("S", &past).unwrap())
                    .unwrap()
                    .npv
            };
            let near = |ours: f64, other: f64, what: &str| {
                let gap = (ours - other).abs() / other.abs().max(1e-2 * value.vega.abs());
                assert!(gap < $limit, "{option:?} {what}: {ours} is not {other}");
            };
            let slope = |at: &dyn Fn(f64) -> f64, h: f64| (at(h) - at(-h)) / (2.0 * h);
            near(
                value.vega,
                slope(&|h| npv(flat(rate, dividend, volatility + h)), 1e-4),
                "vega",
            );
            near(
                value.rho,
                slope(&|h| npv(flat(rate + h, dividend, volatility)), 1e-4),
                "rho",
            );
            let moved = slope(&|h| npv(flat(rate, dividend + h, volatility)), 1e-4);
            near(value.dividend_rho, moved, "dividend rho");
            let spot = |h: f64| npv(base.with_spot("S", 100.0 + h).unwrap());
            near(value.delta, slope(&spot, 1e-3), "delta");
            let bend = (spot(0.05) + spot(-0.05) - 2.0 * value.npv) / 0.0025;
            assert!(
                (bend - value.gamma).abs() < 1e-3 * value.gamma.abs().max(0.1),
                "{option:?}"
            );
        }};
    }
    for kind in [Call, Put] {
        let asian = AsianOption::new("S", kind, 104.0, expiry, &dates).unwrap();
        check!(asian.clone(), 3e-5);
        check!(
            asian.clone().with_engine(AsianEngine::TurnbullWakeman),
            1e-5
        );
        check!(asian.with_geometric_average(), 1e-5);
        let seen = AsianOption::new("S", kind, 98.0, expiry, &started).unwrap();
        check!(seen, 3e-5);
        check!(LookbackOption::floating("S", kind, expiry), 1e-5);
        let extreme = if kind == Call { 108.0 } else { 91.0 };
        let fixed = LookbackOption::fixed("S", kind, 100.0, expiry).unwrap();
        check!(fixed.with_extreme(extreme).unwrap(), 1e-5);
    }
    check!(VarianceSwap::new("S", 0.2, &started).unwrap(), 1e-5);

    // Theta is the change from one day to the next, here with all terms a day nearer.
    let day =
        |x: &[Date], by: i32| -> Vec<Date> { x.iter().map(|x| x.add_days(by).unwrap()).collect() };
    let theta = |value: &dyn Fn(i32) -> OptionValue| {
        let slope = (value(-1).npv - value(1).npv) * 182.5;
        assert_near(value(0).theta, slope, 2e-3 * slope.abs(), "theta");
    };
    let on = |by: i32| expiry.add_days(by).unwrap();
    theta(&|by| {
        let option = AsianOption::new("S", Call, 104.0, on(by), &day(&dates, by)).unwrap();
        option.price(&base).unwrap()
    });
    theta(&|by| {
        let ahead = VarianceSwap::new("S", 0.2, &day(&dates, by)).unwrap();
        ahead.with_annual_days(4.0).unwrap().price(&base).unwrap()
    });
    theta(&|by| {
        LookbackOption::floating("S", Put, on(by))
            .price(&base)
            .unwrap()
    });
}
