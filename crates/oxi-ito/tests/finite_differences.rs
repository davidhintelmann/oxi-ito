// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. The displaced model is that of M. Rubinstein, "Displaced
// diffusion option pricing" (1983).

//! Options on a grid, against QuantLib, closed forms and models with a known smile.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use std::sync::Arc;

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    AmericanEngine, AmericanOption, ArbitrageKind, Barrier, BarrierOption, BermudanOption,
    BlackScholesEngine, CustomPayoff, CustomVolatility, Date, DayCount, DeltaConvention,
    DeltaSmile, DigitalOption, DiscountCurve, Error, EuropeanOption, FiniteDifferenceEngine,
    Instrument, Knock, Market, OptionKind, OptionValue, OvernightIndex, PayoffOption, Payout,
    PricingEngine, Result, TouchOption, Underlying, Volatility, black_price, black_volatility,
};
use serde_json::Value;

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

fn num(value: &Value) -> f64 {
    value.as_f64().unwrap()
}

fn nodes(value: &Value) -> Vec<(Date, f64)> {
    let one = |x: &Value| (d(x[0].as_str().unwrap()), num(&x[1]));
    value.as_array().unwrap().iter().map(one).collect()
}

fn flat(rate: f64) -> DiscountCurve {
    DiscountCurve::flat(d("2026-03-16"), rate, DayCount::Actual365Fixed).unwrap()
}

fn market(spot: f64, r: f64, q: f64, v: f64) -> Market {
    Market::new(d("2026-03-16"))
        .with_curve("r", flat(r))
        .with_curve("q", flat(q))
        .with_underlying(
            "S",
            Underlying::new(spot, "r").unwrap().with_dividend_curve("q"),
        )
        .with_volatility("S", Volatility::flat(v).unwrap())
        .unwrap()
}

const GRID: fn() -> FiniteDifferenceEngine = FiniteDifferenceEngine::default;

#[test]
fn values_match_quantlib() {
    let text = include_str!("../../../fixtures/finite_differences.json");
    let file: Value = serde_json::from_str(text).unwrap();
    let data = &file["data"];
    let today = d(data["as_of"].as_str().unwrap());
    let a365 = DayCount::Actual365Fixed;
    let dates: Vec<Date> = (data["exercise_dates"].as_array().unwrap().iter())
        .map(|x| d(x.as_str().unwrap()))
        .collect();
    let markets: Vec<Market> = (data["markets"].as_array().unwrap().iter())
        .map(|m| {
            let curve = match m["rate"].as_f64() {
                Some(rate) => flat(rate),
                None => DiscountCurve::from_nodes(&nodes(&data["rate_nodes"])[1..], a365)
                    .unwrap_or_else(|_| {
                        DiscountCurve::from_nodes(&nodes(&data["rate_nodes"]), a365).unwrap()
                    }),
            };
            let volatility = match m["volatility"].as_f64() {
                Some(v) => Volatility::flat(v),
                None => Volatility::by_expiry(&nodes(&data["volatility_nodes"])),
            };
            let share = Underlying::new(100.0, "r")
                .and_then(|u| u.with_dividend_yield(num(&m["dividend_yield"])))
                .and_then(|u| u.with_cash_dividends(&nodes(&m["dividends"])))
                .unwrap();
            Market::new(today)
                .with_curve("r", curve)
                .with_underlying("S", share)
                .with_volatility("S", volatility.unwrap())
                .unwrap()
        })
        .collect();
    let mut worst = [[0.0f64; 2]; 5];
    for case in data["cases"].as_array().unwrap() {
        let market = &markets[num(&case["market"]) as usize];
        let kind: OptionKind = case["kind"].as_str().unwrap().parse().unwrap();
        let (strike, expiry) = (num(&case["strike"]), d(case["expiry"].as_str().unwrap()));
        for (j, engine) in [GRID(), FiniteDifferenceEngine::precise()]
            .into_iter()
            .enumerate()
        {
            let european = EuropeanOption::new("S", kind, strike, expiry).unwrap();
            let american = AmericanOption::new("S", kind, strike, expiry).unwrap();
            let bermudan = BermudanOption::new("S", kind, strike, &dates).unwrap();
            let out = |barrier| {
                BarrierOption::new("S", kind, strike, expiry, Knock::Out, barrier).unwrap()
            };
            let above = out(Barrier::below(75.0).unwrap());
            let below = out(Barrier::above(130.0).unwrap());
            let found = [
                (
                    "european",
                    european.with_finite_differences(engine).npv(market),
                ),
                (
                    "american",
                    american.with_finite_differences(engine).npv(market),
                ),
                (
                    "bermudan",
                    bermudan.with_finite_differences(engine).npv(market),
                ),
                (
                    "above_75",
                    above.with_finite_differences(engine).npv(market),
                ),
                (
                    "below_130",
                    below.with_finite_differences(engine).npv(market),
                ),
            ];
            for (i, (name, npv)) in found.into_iter().enumerate() {
                let gap = (npv.unwrap() - num(&case[name])).abs();
                worst[i][j] = worst[i][j].max(gap);
            }
        }
    }
    for [standard, precise] in &worst[..3] {
        assert!(*standard < 3e-3 && *precise < 5e-4, "{worst:?}");
    }
    // QuantLib's grid for barriers is this far from its own closed form.
    for errors in &worst[3..] {
        assert!(errors.iter().all(|&x| x < 6e-3), "{worst:?}");
    }
}

#[test]
fn quoted_volatilities_match_quantlibs_escrowed_dividends() {
    let text = include_str!("../../../fixtures/finite_differences.json");
    let file: Value = serde_json::from_str(text).unwrap();
    let data = &file["data"];
    let mut worst = [[0.0f64; 2]; 2];
    for case in data["cases"].as_array().unwrap() {
        let terms = &data["markets"][num(&case["market"]) as usize];
        let (Some(rate), true) = (
            terms["rate"].as_f64(),
            case.get("american_escrowed").is_some(),
        ) else {
            continue;
        };
        let kind: OptionKind = case["kind"].as_str().unwrap().parse().unwrap();
        let (strike, expiry) = (num(&case["strike"]), d(case["expiry"].as_str().unwrap()));
        let share = Underlying::new(100.0, "r").unwrap();
        let share = share
            .with_dividend_yield(num(&terms["dividend_yield"]))
            .unwrap();
        let share = share
            .with_cash_dividends(&nodes(&terms["dividends"]))
            .unwrap();
        let quotes = vec![(strike, num(&terms["volatility"]))];
        let market = Market::new(d(data["as_of"].as_str().unwrap()))
            .with_curve("r", flat(rate))
            .with_underlying("S", share)
            .with_volatility("S", Volatility::by_strike(&[(expiry, quotes)]).unwrap())
            .unwrap();
        let european = EuropeanOption::new("S", kind, strike, expiry).unwrap();
        let american = AmericanOption::new("S", kind, strike, expiry).unwrap();
        for (j, engine) in [GRID(), FiniteDifferenceEngine::precise()]
            .into_iter()
            .enumerate()
        {
            let npv = engine.price(&european, &market).unwrap().npv;
            let gap = (npv - num(&case["european_escrowed"])).abs();
            worst[0][j] = worst[0][j].max(gap);
            let npv = engine.price(&american, &market).unwrap().npv;
            let gap = (npv - num(&case["american_escrowed"])).abs();
            worst[1][j] = worst[1][j].max(gap);
        }
    }
    println!("{worst:?}");
    for [standard, precise] in worst {
        assert!(
            standard > 0.0 && standard < 3e-3 && precise < 5e-4,
            "{worst:?}"
        );
    }
}

#[test]
fn values_match_closed_forms() {
    let mut worst = [0.0f64; 6];
    for (r, q, v) in [(0.05, 0.0, 0.2), (0.02, 0.06, 0.1), (0.03, 0.03, 0.5)] {
        let market = market(100.0, r, q, v);
        for days in [30, 400] {
            let expiry = market.as_of().add_days(days).unwrap();
            for strike in [80.0, 97.0, 100.0, 112.0] {
                for kind in [Call, Put] {
                    let mut check = |i: usize, grid: Result<OptionValue>, exact: OptionValue| {
                        let gap = (grid.unwrap().npv - exact.npv).abs();
                        worst[i] = worst[i].max(gap);
                    };
                    let x = EuropeanOption::new("S", kind, strike, expiry).unwrap();
                    check(0, GRID().price(&x, &market), x.price(&market).unwrap());
                    let x = AmericanOption::new("S", kind, strike, expiry).unwrap();
                    let exact = AmericanEngine::precise().price(&x, &market).unwrap();
                    check(1, GRID().price(&x, &market), exact);
                    let x = DigitalOption::new("S", kind, strike, expiry, Payout::Cash(100.0));
                    let x = x.unwrap();
                    check(2, GRID().price(&x, &market), x.price(&market).unwrap());
                    let x = DigitalOption::new("S", kind, strike, expiry, Payout::Asset).unwrap();
                    check(2, GRID().price(&x, &market), x.price(&market).unwrap());
                    let barriers = [
                        Barrier::below(93.0),
                        Barrier::above(110.0),
                        Barrier::outside(85.0, 125.0),
                    ];
                    for barrier in barriers.map(Result::unwrap) {
                        for knock in [Knock::In, Knock::Out] {
                            let x = BarrierOption::new("S", kind, strike, expiry, knock, barrier);
                            let x = x.unwrap().with_rebate(3.0).unwrap();
                            check(3, GRID().price(&x, &market), x.price(&market).unwrap());
                            let x = x.with_rebate_at_expiry();
                            check(3, GRID().price(&x, &market), x.price(&market).unwrap());
                        }
                        for payout in [Payout::Cash(100.0), Payout::Asset] {
                            let x = TouchOption::one_touch("S", barrier, expiry, payout).unwrap();
                            check(4, GRID().price(&x, &market), x.price(&market).unwrap());
                            let x = x.paid_at_expiry();
                            check(4, GRID().price(&x, &market), x.price(&market).unwrap());
                            let x = TouchOption::no_touch("S", barrier, expiry, payout).unwrap();
                            check(4, GRID().price(&x, &market), x.price(&market).unwrap());
                        }
                        let x = BarrierOption::new(
                            "S",
                            kind,
                            strike,
                            expiry,
                            Knock::Out,
                            barrier.watched_daily(),
                        );
                        let x = x.unwrap();
                        check(5, GRID().price(&x, &market), x.price(&market).unwrap());
                    }
                }
            }
        }
    }
    for (error, limit) in worst.into_iter().zip([3e-4, 1e-3, 3e-3, 2e-3, 5e-3, 0.2]) {
        assert!(error < limit, "{worst:?}");
    }
}

/// The price and a constant together are lognormal.
#[derive(Debug, Clone, Copy)]
struct Displaced {
    forward: f64,
    shift: f64,
    volatility: f64,
}

impl CustomVolatility for Displaced {
    fn volatility(&self, years: f64, strike: f64) -> Result<f64> {
        let (f, k) = (self.forward, strike.clamp(15.0, 600.0));
        let kind = if k < f { Put } else { Call };
        let price = oxi_ito::black_price(
            kind,
            f + self.shift,
            k + self.shift,
            self.volatility,
            years,
            1.0,
        )?;
        if price > 1e-200 {
            return black_volatility(kind, price, f, k, years, 1.0);
        }
        // Up to an expiry close by, or far from the forward.
        Ok(self.volatility * ((f + self.shift) / (k + self.shift)).ln() / (f / k).ln())
    }
}

/// A market in which the price does not drift, and one in which the displaced price is
/// the price.
fn displaced(rate: f64) -> (Market, Market, f64) {
    let model = Displaced {
        forward: 100.0,
        shift: 60.0,
        volatility: 0.15,
    };
    let smile = market(100.0, rate, rate, 0.2)
        .with_volatility("S", Volatility::custom(Arc::new(model)))
        .unwrap();
    (smile, market(160.0, rate, rate, 0.15), 60.0)
}

#[test]
fn local_volatility_reproduces_a_known_model() {
    let (smile, plain, shift) = displaced(0.04);
    let local = GRID().with_local_volatility();
    let expiry = d("2027-03-16");
    let mut worst = [0.0f64; 7];
    for strike in [75.0, 90.0, 100.0, 115.0, 140.0] {
        for kind in [Call, Put] {
            let mut check = |i: usize, ours: Result<OptionValue>, exact: Result<OptionValue>| {
                let (ours, exact) = (ours.unwrap(), exact.unwrap());
                worst[i] = worst[i].max((ours.npv - exact.npv).abs());
                let gap = (ours.delta - exact.delta).abs();
                worst[5] = worst[5].max(gap);
                worst[6] = worst[6].max((ours.gamma - exact.gamma).abs() / exact.gamma.abs());
            };
            let european = |k| EuropeanOption::new("S", kind, k, expiry).unwrap();
            check(
                0,
                local.price(&european(strike), &smile),
                european(strike + shift).price(&plain),
            );
            let american = |k| AmericanOption::new("S", kind, k, expiry).unwrap();
            check(
                1,
                local.price(&american(strike), &smile),
                american(strike + shift).price(&plain),
            );
            let digital =
                |k| DigitalOption::new("S", kind, k, expiry, Payout::Cash(100.0)).unwrap();
            check(
                2,
                local.price(&digital(strike), &smile),
                digital(strike + shift).price(&plain),
            );
            let barrier = |s: f64| {
                let levels = Barrier::outside(80.0 + s, 130.0 + s).unwrap();
                BarrierOption::new("S", kind, strike + s, expiry, Knock::Out, levels).unwrap()
            };
            check(
                3,
                local.price(&barrier(0.0), &smile),
                barrier(shift).price(&plain),
            );
            let touch = |s: f64| {
                let level = Barrier::below(82.0 + s).unwrap();
                TouchOption::one_touch("S", level, expiry, Payout::Cash(100.0)).unwrap()
            };
            check(
                4,
                local.price(&touch(0.0), &smile),
                touch(shift).price(&plain),
            );
        }
    }
    for (error, limit) in worst
        .into_iter()
        .zip([1e-4, 2e-3, 1e-3, 1e-3, 1e-3, 1e-3, 0.03])
    {
        assert!(error < limit, "{worst:?}");
    }
    // One volatility for each option is much further away.
    let levels = Barrier::below(82.0).unwrap();
    let touch = TouchOption::one_touch("S", levels, expiry, Payout::Cash(100.0)).unwrap();
    let gap = touch.price(&smile).unwrap().npv - local.price(&touch, &smile).unwrap().npv;
    assert!(gap > 1.5, "{gap}");
}

#[test]
fn local_volatility_returns_the_quotes() {
    let today = d("2026-03-16");
    let rows = [
        (
            "2026-06-19",
            [
                (80.0, 0.33),
                (90.0, 0.28),
                (100.0, 0.24),
                (110.0, 0.215),
                (125.0, 0.21),
            ],
        ),
        (
            "2026-12-18",
            [
                (75.0, 0.31),
                (90.0, 0.265),
                (100.0, 0.24),
                (115.0, 0.215),
                (135.0, 0.20),
            ],
        ),
        (
            "2027-06-18",
            [
                (70.0, 0.30),
                (85.0, 0.27),
                (100.0, 0.24),
                (120.0, 0.215),
                (145.0, 0.20),
            ],
        ),
    ];
    let smiles: Vec<_> = rows
        .iter()
        .map(|(date, smile)| (d(date), smile.to_vec()))
        .collect();
    let straight = Volatility::by_strike(&smiles).unwrap();
    for (name, surface) in [
        ("cubic", straight.clone().with_cubic_strikes().unwrap()),
        ("straight", straight),
    ] {
        let market = Market::new(today)
            .with_curve("r", flat(0.04))
            .with_underlying(
                "S",
                Underlying::new(100.0, "r")
                    .unwrap()
                    .with_dividend_yield(0.015)
                    .unwrap(),
            )
            .with_volatility("S", surface)
            .unwrap();
        let local = GRID().with_local_volatility();
        for (expiry, smile) in &smiles {
            for &(strike, _) in smile {
                let kind = if strike < 100.0 { Put } else { Call };
                let option = EuropeanOption::new("S", kind, strike, *expiry).unwrap();
                let exact = option.price(&market).unwrap();
                let ours = local.price(&option, &market).unwrap();
                let gap = (ours.npv - exact.npv) / exact.vega;
                let limit = 1e-4;
                assert!(gap.abs() < limit, "{name} {expiry} {strike}: {gap}");
            }
        }
    }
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

/// Exact derivatives agree with moving each quote.
#[test]
fn sensitivities_match_differences() {
    let market = quoted_market();
    let expiry = d("2026-12-18");
    let local = GRID().with_local_volatility();
    let below = |level| Barrier::below(level).unwrap();
    macro_rules! check {
        ($name:literal, $option:expr) => {{
            let option = $option;
            let value = option.price(&market).unwrap();
            let npv = |market: &Market| option.npv(market).unwrap();
            assert!((value.npv - npv(&market)).abs() < 1e-12 * value.npv.abs());
            let scale = value.vega.abs().max(value.rho.abs());
            let near = |ours: f64, other: f64, what: &str| {
                let gap = (ours - other).abs() / scale;
                assert!(gap < 4e-3, "{} {what}: {ours} is not {other}", $name);
            };
            for curve in ["SOFR", "ESTR"] {
                let slopes = option.quote_sensitivities(&market, curve).unwrap();
                for ((label, quote), slope) in market.quotes(curve).unwrap().iter().zip(slopes) {
                    let at = |by: f64| npv(&market.with_quote(curve, label, quote + by).unwrap());
                    near(slope, (at(1e-4) - at(-1e-4)) / 2e-4, label);
                }
            }
            let quotes = market.volatility_surface($name).unwrap().quotes();
            let slopes = option.volatility_sensitivities(&market).unwrap();
            assert_eq!(slopes.len(), quotes.len());
            for ((label, quote), slope) in quotes.iter().zip(slopes) {
                let at = |by: f64| {
                    npv(&market
                        .with_volatility_quote($name, label, quote + by)
                        .unwrap())
                };
                near(slope, (at(1e-4) - at(-1e-4)) / 2e-4, label);
            }
            let spot = market.underlying($name).unwrap().spot();
            let step = 5e-3 * spot;
            let one = |by: f64| {
                option
                    .price(&market.with_spot($name, spot + by).unwrap())
                    .unwrap()
            };
            (value, one(step), one(-step), step)
        }};
    }
    let american = |name, kind, strike| AmericanOption::new(name, kind, strike, expiry).unwrap();
    let knock_out = |name, strike, level| {
        BarrierOption::new(name, Call, strike, expiry, Knock::Out, below(level)).unwrap()
    };
    let mut results = vec![
        check!(
            "S",
            american("S", Put, 105.0).with_finite_differences(GRID())
        ),
        check!("D", american("D", Call, 90.0)),
        check!("D", EuropeanOption::new("D", Put, 100.0, expiry).unwrap()),
        check!("D", knock_out("D", 100.0, 80.0)),
    ];
    // Delta holds the volatility at the strike, which a smile by delta moves.
    check!(
        "EURUSD",
        american("EURUSD", Put, 1.2).with_finite_differences(GRID())
    );
    check!(
        "S",
        american("S", Put, 105.0).with_finite_differences(local)
    );
    check!(
        "S",
        knock_out("S", 95.0, 85.0).with_finite_differences(local)
    );
    check!(
        "EURUSD",
        knock_out("EURUSD", 1.16, 1.12).with_finite_differences(local)
    );
    results.push(check!("G", american("G", Call, 95.0)));
    check!(
        "G",
        american("G", Put, 105.0).with_finite_differences(local)
    );
    check!(
        "G",
        knock_out("G", 95.0, 85.0).with_finite_differences(local)
    );
    let digital = DigitalOption::new("D", Call, 100.0, expiry, Payout::Cash(20.0)).unwrap();
    results.push(check!("D", digital));
    for (i, (value, up, down, step)) in results.into_iter().enumerate() {
        let delta = (up.npv - down.npv) / (2.0 * step);
        let gamma = (up.delta - down.delta) / (2.0 * step);
        assert!(
            (value.delta - delta).abs() < 2e-3 * delta.abs().max(0.1),
            "{i} {value:?} {delta}"
        );
        assert!(
            (value.gamma - gamma).abs() < 0.04 * gamma.abs(),
            "{i} {value:?} {gamma}"
        );
    }
}

/// Theta and the other Greeks of European options, which have a closed form.
#[test]
fn greeks_match_closed_forms() {
    let market = quoted_market();
    for (name, strike) in [("S", 90.0), ("S", 105.0), ("EURUSD", 1.18)] {
        for kind in [Call, Put] {
            let option = EuropeanOption::new(name, kind, strike, d("2027-03-16")).unwrap();
            let (ours, exact) = (
                GRID().price(&option, &market).unwrap(),
                option.price(&market).unwrap(),
            );
            for (a, b, limit) in [
                (ours.npv, exact.npv, 1e-4),
                (ours.delta, exact.delta, 1e-4),
                (ours.gamma, exact.gamma, 3e-3),
                (ours.vega, exact.vega, 1e-3),
                (ours.theta, exact.theta, 3e-3),
                (ours.rho, exact.rho, 1e-3),
                (ours.dividend_rho, exact.dividend_rho, 1e-3),
            ] {
                assert!((a - b).abs() < limit * b.abs(), "{ours:?} {exact:?}");
            }
        }
    }
}

/// Pays as a call does, or a digital option.
#[derive(Debug)]
struct Pays(fn(f64) -> f64);

impl CustomPayoff for Pays {
    fn values(&self, prices: &[f64]) -> Result<Vec<f64>> {
        assert!(prices.windows(2).all(|p| p[0] < p[1]) || prices.len() == 3);
        Ok(prices.iter().map(|&s| self.0(s)).collect())
    }
}

#[test]
fn payoffs_of_your_own() {
    let market = quoted_market();
    let expiry = d("2026-12-18");
    let put = |s: f64| (100.0 - s).max(0.0);
    let jump = |s: f64| f64::from(u8::from(s > 97.0));
    let own = |f, bends: &[f64]| {
        PayoffOption::new("D", Arc::new(Pays(f)), expiry)
            .with_bends(bends)
            .unwrap()
    };
    let near = |a: Result<OptionValue>, b: Result<OptionValue>, limit: f64| {
        let (a, b) = (a.unwrap(), b.unwrap());
        assert!((a.npv - b.npv).abs() < limit, "{a:?} {b:?}");
        assert!(
            (a.vega - b.vega).abs() < 0.01 * b.vega.abs().max(1.0),
            "{a:?} {b:?}"
        );
    };
    let european = EuropeanOption::new("D", Put, 100.0, expiry)
        .unwrap()
        .price(&market);
    near(own(put, &[100.0]).price(&market), european.clone(), 2e-3);
    near(own(put, &[]).price(&market), european, 5e-3);
    let american = AmericanOption::new("D", Put, 100.0, expiry)
        .unwrap()
        .price(&market);
    near(
        own(put, &[100.0]).exercisable_at_any_time().price(&market),
        american,
        3e-3,
    );
    let digital = DigitalOption::new("D", Call, 97.0, expiry, Payout::Cash(1.0)).unwrap();
    near(
        own(jump, &[97.0]).price(&market),
        digital.price(&market),
        1e-3,
    );
    let dates = [d("2026-06-19"), d("2026-08-12"), expiry];
    let bermudan = BermudanOption::new("D", Put, 100.0, &dates)
        .unwrap()
        .price(&market);
    near(
        own(put, &[100.0])
            .exercisable_on(&dates)
            .unwrap()
            .price(&market),
        bermudan,
        2e-3,
    );

    // Without a strike, a smile means local volatility.
    let on_smile = PayoffOption::new("S", Arc::new(Pays(put)), expiry)
        .with_bends(&[100.0])
        .unwrap();
    let exact = EuropeanOption::new("S", Put, 100.0, expiry)
        .unwrap()
        .price(&market)
        .unwrap();
    assert!((on_smile.price(&market).unwrap().npv - exact.npv).abs() < 3e-3);
    let on_the_day = market_on(expiry);
    let option = own(put, &[100.0]);
    assert_eq!(option.price(&on_the_day).unwrap().npv, 10.0);
    assert!((option.price(&on_the_day).unwrap().delta + 1.0).abs() < 1e-9);

    let bad = own(|s| if s > 100.0 { f64::NAN } else { 0.0 }, &[]);
    assert!(
        bad.price(&market)
            .unwrap_err()
            .to_string()
            .contains("finite")
    );
    assert!(own(put, &[]).exercisable_on(&[d("2027-01-04")]).is_err());
    assert!(option.volatility_sensitivities(&market).is_ok());
}

/// A flat market on another day, at a price of 90.
fn market_on(today: Date) -> Market {
    let curve = DiscountCurve::flat(today, 0.03, DayCount::Actual365Fixed).unwrap();
    Market::new(today)
        .with_curve("r", curve)
        .with_underlying("D", Underlying::new(90.0, "r").unwrap())
        .with_volatility("D", Volatility::flat(0.2).unwrap())
        .unwrap()
}

#[test]
fn exercise_dates_lie_between_european_and_american() {
    let market = market(100.0, 0.05, 0.02, 0.25);
    let expiry = d("2026-12-18");
    let european = EuropeanOption::new("S", Put, 105.0, expiry)
        .unwrap()
        .npv(&market)
        .unwrap();
    let american = AmericanOption::new("S", Put, 105.0, expiry)
        .unwrap()
        .npv(&market)
        .unwrap();
    let value = |dates: &[Date]| {
        BermudanOption::new("S", Put, 105.0, dates)
            .unwrap()
            .price(&market)
            .unwrap()
            .npv
    };
    assert!((value(&[expiry]) - european).abs() < 1e-3);
    let every: Vec<Date> = (1..=277)
        .map(|i| market.as_of().add_days(i).unwrap())
        .collect();
    assert_eq!(*every.last().unwrap(), expiry);
    let daily = value(&every);
    assert!(
        daily < american && american - daily < 0.01,
        "{daily} {american}"
    );
    // Past dates do not count, and today does.
    let past = d("2026-01-16");
    assert_eq!(value(&[past, expiry]), value(&[expiry]));
    let deep = BermudanOption::new("S", Put, 200.0, &[market.as_of(), expiry]).unwrap();
    assert_eq!(deep.price(&market).unwrap().npv, 100.0);
    assert_eq!(deep.price(&market).unwrap().delta, -1.0);
    assert!(BermudanOption::new("S", Put, 100.0, &[]).is_err());
}

#[test]
fn cash_dividends_lower_the_price() {
    let today = d("2026-03-16");
    let ex = d("2026-06-15");
    let share = |amount: f64| {
        Underlying::new(100.0, "r")
            .unwrap()
            .with_cash_dividends(&[(today, 50.0), (ex, amount)])
            .unwrap()
    };
    let plain = market(100.0, 0.04, 0.0, 0.2);
    let paying = plain.with_underlying("S", share(5.0));
    let discount = |date| plain.curve("r").unwrap().discount(date).unwrap();
    let expiry = d("2026-12-18");
    let forward = (100.0 - 5.0 * discount(ex)) / discount(expiry);
    assert!((paying.forward("S", expiry).unwrap() - forward).abs() < 1e-12);
    assert_eq!(
        paying.forward("S", d("2026-06-12")),
        plain.forward("S", d("2026-06-12"))
    );

    // Put-call parity, and no dividend before expiry.
    let european = |kind, strike, expiry| EuropeanOption::new("S", kind, strike, expiry).unwrap();
    let parity = european(Call, 100.0, expiry).npv(&paying).unwrap()
        - european(Put, 100.0, expiry).npv(&paying).unwrap();
    assert!(
        (parity - (forward - 100.0) * discount(expiry)).abs() < 1e-4,
        "{parity}"
    );
    let early = european(Call, 100.0, d("2026-06-12"));
    assert_eq!(early.price(&paying), early.price(&plain));

    // A dividend makes early exercise of a call worthwhile.
    let american = AmericanOption::new("S", Call, 90.0, expiry).unwrap();
    let gain = american.npv(&paying).unwrap() - european(Call, 90.0, expiry).npv(&paying).unwrap();
    assert!(gain > 0.5, "{gain}");
    for option in [
        &american.clone(),
        &AmericanOption::new("S", Put, 110.0, expiry).unwrap(),
    ] {
        let npv = option.npv(&paying).unwrap();
        assert!((option.implied_volatility(&paying, npv).unwrap() - 0.2).abs() < 1e-8);
    }
    let put = european(Put, 95.0, expiry);
    let npv = put.npv(&paying).unwrap();
    assert!((put.implied_volatility(&paying, npv).unwrap() - 0.2).abs() < 1e-8);
    let bermudan = BermudanOption::new("S", Call, 90.0, &[d("2026-06-12"), expiry]).unwrap();
    let npv = bermudan.npv(&paying).unwrap();
    assert!((bermudan.implied_volatility(&paying, npv).unwrap() - 0.2).abs() < 1e-8);

    let refused = |error: Error| assert!(matches!(error, Error::Unsupported(_)), "{error}");
    refused(
        AmericanEngine::default()
            .price(&american, &paying)
            .unwrap_err(),
    );
    refused(BlackScholesEngine.price(&put, &paying).unwrap_err());
    refused(
        put.quoted_delta(&paying, DeltaConvention::Spot)
            .unwrap_err(),
    );
    let smile = vec![(90.0, 0.25), (110.0, 0.2)];
    let smile = Volatility::by_strike(&[(expiry, smile)]).unwrap();
    let on_smile = paying.with_volatility("S", smile).unwrap();
    assert!(put.price(&on_smile).is_ok());
    assert!(
        GRID()
            .with_local_volatility()
            .price(&put, &on_smile)
            .is_ok()
    );
    let whole = plain.with_underlying("S", share(200.0));
    assert!(whole.forward("S", expiry).is_err());
    assert!(
        Underlying::new(1.0, "r")
            .unwrap()
            .with_cash_dividends(&[(ex, -1.0)])
            .is_err()
    );
    assert!(GRID().with_size(5, 100).is_err());
}

/// Early exercise pays only between two prices, which closed forms cannot do here.
#[test]
fn two_exercise_boundaries() {
    let market = market(100.0, -0.01, -0.04, 0.15);
    let expiry = d("2027-03-16");
    let option = AmericanOption::new("S", Put, 100.0, expiry).unwrap();
    assert!(AmericanEngine::default().price(&option, &market).is_err());
    let european = EuropeanOption::new("S", Put, 100.0, expiry)
        .unwrap()
        .npv(&market)
        .unwrap();
    let value = option.price(&market).unwrap();
    assert!(value.npv > european + 0.1);
    // A call is a put on the strike, paid in the underlying.
    let swapped = market_with(-0.04, -0.01);
    let call = AmericanOption::new("S", Call, 100.0, expiry)
        .unwrap()
        .price(&swapped)
        .unwrap();
    assert!((call.npv - value.npv).abs() < 2e-3, "{call:?} {value:?}");
}

fn market_with(r: f64, q: f64) -> Market {
    market(100.0, r, q, 0.15)
}

/// A market with cash dividends before, on and after the expiries of its volatilities.
fn paying_market(volatility: Volatility) -> Market {
    let dividends = [
        (d("2026-05-14"), 2.5),
        (d("2026-12-18"), 2.5),
        (d("2027-05-13"), 3.0),
    ];
    let share = Underlying::new(100.0, "r").unwrap();
    let share = share.with_dividend_yield(0.01).unwrap();
    market(100.0, 0.04, 0.01, 0.2)
        .with_underlying("S", share.with_cash_dividends(&dividends).unwrap())
        .with_volatility("S", volatility)
        .unwrap()
}

/// Price of a European option from the volatility quoted for it.
fn as_quoted(market: &Market, kind: OptionKind, strike: f64, expiry: Date) -> f64 {
    let years = f64::from(expiry.unix_days() - market.as_of().unix_days()) / 365.0;
    let volatility = market.volatility("S", expiry, Some(strike)).unwrap();
    let discount = market.curve("r").unwrap().discount(expiry).unwrap();
    let forward = market.forward("S", expiry).unwrap();
    black_price(kind, forward, strike, volatility, years, discount).unwrap()
}

#[test]
fn quoted_volatilities_are_those_of_the_forward() {
    let smile = |a: f64| vec![(75.0, a + 0.07), (100.0, a), (130.0, a - 0.02)];
    let dates = ["2026-04-17", "2026-12-18", "2027-06-18"].map(d);
    let smiles = [0.27, 0.26, 0.25].map(smile);
    let smiles: Vec<_> = dates.into_iter().zip(smiles).collect();
    let cubic = Volatility::by_strike(&smiles).unwrap();
    let market = paying_market(cubic.with_cubic_strikes().unwrap());
    let local = GRID().with_local_volatility();
    let between = d("2026-10-16");
    for expiry in dates {
        for (kind, strike) in [(Put, 75.0), (Put, 90.0), (Call, 100.0), (Call, 130.0)] {
            let option = EuropeanOption::new("S", kind, strike, expiry).unwrap();
            let exact = as_quoted(&market, kind, strike, expiry);
            // One volatility for the option, and all of them together.
            for value in [option.price(&market), local.price(&option, &market)] {
                let value = value.unwrap();
                assert!(
                    (value.npv - exact).abs() < 1.5e-3,
                    "{option:?} {value:?} {exact}"
                );
            }
            let implied = option.implied_volatility(&market, exact).unwrap();
            let quote = market.volatility("S", expiry, Some(strike)).unwrap();
            assert!((implied - quote).abs() < 1e-3, "{implied} {quote}");
        }
    }
    // Between expiries, the smile moves with the dividends. Prices at a strike then fall by
    // the drop, and no profit is left in calls that expire just before and after.
    let ex = d("2026-05-14");
    let call = |strike, expiry| {
        let option = EuropeanOption::new("S", Call, strike, expiry).unwrap();
        local.price(&option, &market).unwrap().npv
    };
    let gap = call(100.0, ex.add_days(-1).unwrap()) - call(97.5, ex);
    assert!(gap.abs() < 0.05, "{gap}");
    let put = EuropeanOption::new("S", Put, 95.0, between).unwrap();
    assert!(local.price(&put, &market).is_ok());
}

/// If the price without its dividends has one constant volatility, that is the local
/// volatility too. Each option with the surface of this model must be worth the same as
/// with the one volatility.
#[test]
fn local_volatility_with_dividends_reproduces_a_known_model() {
    let expiry = d("2027-06-18");
    let flat = |v: f64| Volatility::by_strike(&[(expiry, vec![(100.0, v)])]).unwrap();
    let model = paying_market(flat(0.25));
    let mut smiles = Vec::new();
    for date in ["2026-04-17", "2026-07-17", "2026-12-18", "2027-03-19"].map(d) {
        let years = f64::from(date.unix_days() - model.as_of().unix_days()) / 365.0;
        let curve = model.curve("r").unwrap();
        let grown = |from: Date, to: Date| {
            let days = f64::from(to.unix_days() - from.unix_days());
            curve.discount(from).unwrap() / curve.discount(to).unwrap()
                * (-0.01 * days / 365.0).exp()
        };
        let later = model.underlying("S").unwrap().cash_dividends().iter();
        let later = later.filter(|x| x.0 > date && x.0 <= expiry);
        let floor: f64 = later.map(|x| x.1 / grown(date, x.0)).sum();
        let forward = model.forward("S", date).unwrap();
        let mut smile = Vec::new();
        for i in -12i32..=12 {
            let strike = 100.0 * (0.25 * years.sqrt() * 0.4 * f64::from(i)).exp();
            let kind = if strike > forward { Call } else { Put };
            let price =
                black_price(kind, forward - floor, strike - floor, 0.25, years, 1.0).unwrap();
            smile.push((
                strike,
                black_volatility(kind, price, forward, strike, years, 1.0).unwrap(),
            ));
        }
        smiles.push((date, smile));
    }
    smiles.push((
        expiry,
        [60.0, 80.0, 100.0, 125.0, 160.0]
            .map(|k| (k, 0.25))
            .to_vec(),
    ));
    let surface = Volatility::by_strike(&smiles).unwrap();
    let market = paying_market(surface.with_cubic_strikes().unwrap());
    assert_eq!(market.volatility_arbitrage("S"), Ok(vec![]));
    let engine = FiniteDifferenceEngine::default()
        .with_size(400, 400)
        .unwrap();
    let local = engine.with_local_volatility();
    macro_rules! same {
        ($option:expr) => {{
            let option = $option;
            let (a, b) = (
                local.price(&option, &market).unwrap(),
                engine.price(&option, &model).unwrap(),
            );
            assert!((a.npv - b.npv).abs() < 4e-3, "{option:?} {a:?} {b:?}");
            assert!((a.delta - b.delta).abs() < 2e-3, "{option:?} {a:?} {b:?}");
            assert!(
                (a.gamma - b.gamma).abs() < 0.03 * b.gamma.abs().max(0.01),
                "{a:?} {b:?}"
            );
        }};
    }
    for (kind, strike) in [(Put, 90.0), (Put, 110.0), (Call, 85.0), (Call, 105.0)] {
        same!(AmericanOption::new("S", kind, strike, expiry).unwrap());
        let below = Barrier::below(82.0).unwrap();
        same!(BarrierOption::new("S", kind, strike, expiry, Knock::Out, below).unwrap());
        let dates = [d("2026-06-19"), d("2026-12-17"), expiry];
        same!(BermudanOption::new("S", kind, strike, &dates).unwrap());
    }
}

#[test]
fn contradictions_are_refused_and_can_be_repaired() {
    let dates = ["2026-12-18", "2027-06-18", "2027-12-17"].map(d);
    let row = |v: [f64; 4]| {
        [80.0, 95.0, 105.0, 125.0]
            .into_iter()
            .zip(v)
            .collect::<Vec<_>>()
    };
    let good = [
        (dates[0], row([0.31, 0.27, 0.25, 0.23])),
        (dates[1], row([0.30, 0.265, 0.25, 0.235])),
        (dates[2], row([0.29, 0.262, 0.25, 0.24])),
    ];
    let mut calendar = good.clone();
    calendar[1].1.iter_mut().for_each(|x| x.1 -= 0.09);
    let mut butterfly = good.clone();
    butterfly[2].1[1].1 = 0.36;
    let local = GRID().with_local_volatility();
    let make = |smiles: &[(Date, Vec<(f64, f64)>)], paid: bool| {
        let surface = Volatility::by_strike(smiles)
            .unwrap()
            .with_cubic_strikes()
            .unwrap();
        if paid {
            return paying_market(surface);
        }
        market(100.0, 0.04, 0.01, 0.2)
            .with_volatility("S", surface)
            .unwrap()
    };
    let put = |expiry| EuropeanOption::new("S", Put, 95.0, expiry).unwrap();
    for paid in [false, true] {
        let market = make(&good, paid);
        let same = market.with_arbitrage_removed("S").unwrap();
        let quotes = |m: &Market| m.volatility_surface("S").unwrap().quotes();
        assert_eq!(quotes(&same), quotes(&market));
        for (bad, kind, place, moved) in [
            (&calendar, ArbitrageKind::Calendar, 1, 4..8),
            (&butterfly, ArbitrageKind::Butterfly, 2, 9..10),
        ] {
            let market = make(bad, paid);
            let found = market.volatility_arbitrage("S").unwrap();
            assert!(
                found
                    .iter()
                    .any(|a| a.kind == kind && a.expiry == dates[place])
            );
            let error = local
                .price(&put(dates[2]), &market)
                .unwrap_err()
                .to_string();
            assert!(error.contains(&kind.to_string()), "{error}");
            assert!(error.contains(&dates[place].to_string()), "{error}");
            // Quotes after the option's expiry do not matter, nor do they for one volatility.
            assert!(local.price(&put(dates[0]), &market).is_ok());
            assert!(put(dates[2]).price(&market).is_ok());

            let fixed = market.with_arbitrage_removed("S").unwrap();
            assert_eq!(fixed.volatility_arbitrage("S"), Ok(vec![]));
            let changes: Vec<f64> = quotes(&fixed)
                .iter()
                .zip(quotes(&market))
                .map(|(a, b)| (a.1 - b.1).abs())
                .collect();
            let largest = changes.iter().copied().fold(0.0, f64::max);
            let place = changes.iter().position(|&x| x == largest).unwrap();
            assert!(moved.contains(&place) && largest < 0.09, "{changes:?}");
            for (date, smile) in &good {
                for &(strike, _) in smile {
                    let option = EuropeanOption::new("S", Put, strike, *date).unwrap();
                    let npv = local.price(&option, &fixed).unwrap().npv;
                    let exact = as_quoted(&fixed, Put, strike, *date);
                    assert!((npv - exact).abs() < 0.05, "{date} {strike} {npv} {exact}");
                }
            }
        }
    }
}

/// A payment that ends with a jump is worth as much before a dividend as at a level higher
/// by it.
#[test]
fn dividends_on_expiry_move_levels() {
    let expiry = d("2026-12-18");
    let paying = |volatility: f64| {
        let share = Underlying::new(100.0, "r").unwrap();
        let share = share.with_cash_dividends(&[(expiry, 3.0)]).unwrap();
        market(100.0, 0.04, 0.0, volatility).with_underlying("S", share)
    };
    let (market, plain) = (paying(0.25), market(100.0, 0.04, 0.0, 0.25));
    for (kind, strike) in [(Call, 100.0), (Put, 93.0)] {
        let option = |k: f64| DigitalOption::new("S", kind, k, expiry, Payout::Cash(100.0));
        let (ours, exact) = (
            option(strike).unwrap().price(&market).unwrap(),
            option(strike + 3.0).unwrap().price(&plain).unwrap(),
        );
        assert!((ours.npv - exact.npv).abs() < 1.5e-3, "{ours:?} {exact:?}");
        assert!(
            (ours.gamma - exact.gamma).abs() < 1e-3,
            "{ours:?} {exact:?}"
        );
    }
    let precise = FiniteDifferenceEngine::default()
        .with_size(1600, 1600)
        .unwrap();
    for (barrier, limit) in [
        (Barrier::below(90.0).unwrap(), 3e-3),
        (Barrier::above(112.0).unwrap(), 3e-3),
        (Barrier::outside(85.0, 125.0).unwrap(), 5e-3),
        (Barrier::below(90.0).unwrap().watched_daily(), 0.02),
    ] {
        let cash = Payout::Cash(100.0);
        for option in [
            TouchOption::one_touch("S", barrier, expiry, cash).unwrap(),
            TouchOption::one_touch("S", barrier, expiry, cash)
                .unwrap()
                .paid_at_expiry(),
            TouchOption::no_touch("S", barrier, expiry, cash).unwrap(),
        ] {
            let ours = option.price(&market).unwrap().npv;
            let exact = precise.price(&option, &market).unwrap().npv;
            assert!((ours - exact).abs() < limit, "{option:?} {ours} {exact}");
        }
    }
}
