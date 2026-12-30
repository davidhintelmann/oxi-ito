// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Averages, extremes and variance with cash dividends, smiles, jumps and caps, against
//! models whose values are known in another way.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use std::sync::Arc;

use oxi_ito::{
    AsianEngine, AsianOption, CustomVolatility, Date, DayCount, DiscountCurve, Error,
    FiniteDifferenceEngine, LookbackOption, Market,
    OptionKind::{self, Call, Put},
    OptionValue, PricingEngine, Result, Underlying, VarianceSwap, Volatility, black_price,
    black_volatility,
};

const RATE: f64 = 0.04;
const YIELD: f64 = 0.01;

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

fn today() -> Date {
    d("2026-03-16")
}

fn years(from: Date, to: Date) -> f64 {
    f64::from(to.unix_days() - from.unix_days()) / 365.0
}

fn sign(kind: OptionKind) -> f64 {
    if kind == Call { 1.0 } else { -1.0 }
}

fn assert_near(a: f64, b: f64, limit: f64, what: &str) {
    assert!((a - b).abs() <= limit, "{what}: {a} is not {b}");
}

fn market(on: Date, spot: f64, paid: &[(Date, f64)], volatility: Volatility) -> Market {
    let curve = DiscountCurve::flat(on, RATE, DayCount::Actual365Fixed).unwrap();
    let share = Underlying::new(spot, "r").unwrap();
    let share = share.with_dividend_yield(YIELD).unwrap();
    Market::new(on)
        .with_curve("r", curve)
        .with_underlying("S", share.with_cash_dividends(paid).unwrap())
        .with_volatility("S", volatility)
        .unwrap()
}

/// Expected value of a function of a standard normal variable.
fn normal_mean(f: impl Fn(f64) -> f64) -> f64 {
    let step = 0.05;
    let one = |i: i32| {
        let z = f64::from(i) * step;
        step * (-0.5 * z * z).exp() / (2.0 * std::f64::consts::PI).sqrt() * f(z)
    };
    (-170..=170).map(one).sum()
}

/// The price without the value of dividends still to come has one constant volatility.
struct Rest {
    paid: Vec<(Date, f64)>,
    last: Date,
    volatility: f64,
}

impl Rest {
    fn growth(date: Date) -> f64 {
        ((RATE - YIELD) * years(today(), date)).exp()
    }

    fn start(&self) -> f64 {
        let value = |x: &(Date, f64)| x.1 / Self::growth(x.0);
        100.0 - self.paid.iter().map(value).sum::<f64>()
    }

    fn floor(&self, date: Date) -> f64 {
        let later = self.paid.iter().filter(|x| x.0 > date);
        let value = |x: &(Date, f64)| x.1 * Self::growth(date) / Self::growth(x.0);
        later.map(value).sum()
    }

    /// A market with the volatilities of this model on some dates.
    fn market(&self, dates: &[Date]) -> Market {
        let mut rows = Vec::new();
        for &date in dates {
            let (t, floor) = (years(today(), date), self.floor(date));
            let rest = self.start() * Self::growth(date);
            let mut row = Vec::new();
            for i in -28i32..=28 {
                let x = (self.volatility * t.sqrt() * 0.2 * f64::from(i)).exp();
                let (strike, forward) = (rest * x + floor, rest + floor);
                let kind = if i > 0 { Call } else { Put };
                let own = black_price(kind, rest, rest * x, self.volatility, t, 1.0).unwrap();
                let quote = black_volatility(kind, own, forward, strike, t, 1.0).unwrap();
                row.push((strike, quote));
            }
            rows.push((date, row));
        }
        let surface = Volatility::by_strike(&rows).unwrap();
        market(
            today(),
            100.0,
            &self.paid,
            surface.with_cubic_strikes().unwrap(),
        )
    }
}

fn paid() -> Vec<(Date, f64)> {
    vec![(d("2026-05-14"), 2.5), (d("2026-11-12"), 3.0)]
}

fn averaged() -> [Date; 6] {
    [
        "2026-04-17",
        "2026-05-14",
        "2026-07-17",
        "2026-09-18",
        "2026-11-20",
        "2026-12-18",
    ]
    .map(d)
}

#[test]
fn averages_with_quoted_volatilities_only_shift_the_strike() {
    let dates = averaged();
    let model = Rest {
        paid: paid(),
        last: dates[5],
        volatility: 0.27,
    };
    let quoted = model.market(&dates);
    let plain = market(today(), model.start(), &[], Volatility::flat(0.27).unwrap());
    let floors: f64 = dates.iter().map(|&x| model.floor(x)).sum::<f64>() / 6.0;
    let local = FiniteDifferenceEngine::default().with_local_volatility();
    for (kind, strike) in [(Call, 85.0), (Call, 100.0), (Put, 95.0), (Put, 115.0)] {
        let option = |k: f64| AsianOption::new("S", kind, k, model.last, &dates).unwrap();
        let exact = option(strike - floors).price(&plain).unwrap();
        let ours = option(strike).price(&quoted).unwrap();
        assert_near(ours.npv, exact.npv, 1e-4, "closed form");
        let fast = |k| option(k).with_engine(AsianEngine::TurnbullWakeman);
        let gap = fast(strike).price(&quoted).unwrap().npv
            - fast(strike - floors).price(&plain).unwrap().npv;
        assert_near(gap, 0.0, 1e-4, "approximation");
        // Local volatility is another way to the same numbers.
        let grid = local.price(&option(strike), &quoted).unwrap();
        assert_near(grid.npv, exact.npv, 3e-3, "grid");
        assert_near(grid.delta, exact.delta, 2e-3, "grid delta");
        assert_near(grid.gamma, exact.gamma, 0.03 * exact.gamma, "grid gamma");
    }
}

/// With one dividend, the value is an integral over the price on the first date.
#[test]
fn averages_with_one_volatility_match_an_integral() {
    let (first, ex, last) = (d("2026-06-18"), d("2026-08-13"), d("2026-12-18"));
    let v = 0.3;
    let market = market(today(), 100.0, &[(ex, 4.0)], Volatility::flat(v).unwrap());
    let carry = RATE - YIELD;
    for (kind, strike) in [(Call, 100.0), (Put, 90.0), (Put, 104.0)] {
        // The average is over prices before and on the ex-date.
        let t = [years(today(), first), years(first, ex)];
        let discount = (-RATE * years(today(), last)).exp();
        let exact = normal_mean(|z| {
            let s = 100.0 * ((carry - 0.5 * v * v) * t[0] + v * t[0].sqrt() * z).exp();
            let (needed, forward) = (2.0 * strike - s + 4.0, s * (carry * t[1]).exp());
            if needed <= 0.0 {
                return 0.5 * (sign(kind) * (forward - needed)).max(0.0);
            }
            0.5 * black_price(kind, forward, needed, v, t[1], 1.0).unwrap()
        }) * discount;
        let option = AsianOption::new("S", kind, strike, last, &[first, ex]).unwrap();
        assert_near(
            option.price(&market).unwrap().npv,
            exact,
            1e-3,
            "arithmetic",
        );

        let exact = normal_mean(|z| {
            let s = 100.0 * ((carry - 0.5 * v * v) * t[0] + v * t[0].sqrt() * z).exp();
            normal_mean(|z| {
                let next = s * ((carry - 0.5 * v * v) * t[1] + v * t[1].sqrt() * z).exp() - 4.0;
                (sign(kind) * ((s * next.max(0.0)).sqrt() - strike)).max(0.0)
            })
        }) * discount;
        let option = option.with_geometric_average();
        assert_near(option.price(&market).unwrap().npv, exact, 2e-3, "geometric");
    }
}

/// The closed form on the ex-date, integrated over the price and the extreme until then.
#[test]
fn lookbacks_with_a_dividend_match_an_integral() {
    let (ex, expiry, v) = (d("2026-07-16"), d("2026-12-18"), 0.25);
    let flat = || Volatility::flat(v).unwrap();
    let paying = market(today(), 100.0, &[(ex, 4.0)], flat());
    let t = years(today(), ex);
    let after = market(ex, 100.0, &[], flat());
    let value = |option: &LookbackOption, side: f64, start: f64| {
        let drift = (RATE - YIELD - 0.5 * v * v) * t;
        let (points, step) = (60, 0.1);
        let mut total = 0.0;
        for i in -points..=points {
            let z = f64::from(i) * step;
            let x = drift + v * t.sqrt() * z;
            let chance = step * (-0.5 * z * z).exp() / (2.0 * std::f64::consts::PI).sqrt();
            let on_ex = after.with_spot("S", 100.0 * x.exp() - 4.0).unwrap();
            for j in 0..60 {
                // The fourth root of an exponential variable, for a smooth integral.
                let y = (f64::from(j) + 0.5) * 0.04;
                let share = 0.16 * y.powi(3) * (-y.powi(4)).exp();
                let best = 0.5 * (x + side * (x * x + 2.0 * v * v * t * y.powi(4)).sqrt());
                let best = 100.0 * best.exp();
                let best = if (best - start) * side > 0.0 {
                    best
                } else {
                    start
                };
                let later = option.clone().with_extreme(best).unwrap();
                total += chance * share * later.price(&on_ex).unwrap().npv;
            }
        }
        total * (-RATE * t).exp()
    };
    for (option, side, start) in [
        (LookbackOption::floating("S", Call, expiry), -1.0, 100.0),
        (LookbackOption::floating("S", Put, expiry), 1.0, 100.0),
        (
            LookbackOption::floating("S", Put, expiry)
                .with_extreme(108.0)
                .unwrap(),
            1.0,
            108.0,
        ),
        (
            LookbackOption::fixed("S", Call, 110.0, expiry).unwrap(),
            1.0,
            100.0,
        ),
        (
            LookbackOption::fixed("S", Put, 95.0, expiry).unwrap(),
            -1.0,
            100.0,
        ),
    ] {
        let ours = option.price(&paying).unwrap().npv;
        let exact = value(&option, side, start);
        assert_near(ours, exact, 5e-4, &format!("{option:?}"));
    }
}

/// The price jumps where the option ends, or a day from now.
#[test]
fn lookbacks_with_dividends_at_both_ends_converge() {
    let expiry = d("2026-12-18");
    for (ex, daily) in [(expiry, false), (expiry, true), (d("2026-03-17"), true)] {
        let paying = market(
            today(),
            100.0,
            &[(ex, 3.0)],
            Volatility::flat(0.25).unwrap(),
        );
        let mut option = LookbackOption::floating("S", Call, expiry);
        if daily {
            option = option.watched_daily();
        }
        let usual = option.price(&paying).unwrap();
        let precise = FiniteDifferenceEngine::precise();
        let precise = precise.price(&option, &paying).unwrap();
        let limit = if daily { 6e-3 } else { 2e-3 };
        assert_near(usual.npv, precise.npv, limit, "value");
        assert_near(usual.delta, precise.delta, 2e-3, "delta");
        assert_near(usual.gamma, precise.gamma, 2e-3, "gamma");
    }
}

/// Values are means of 6.4 million paths, with standard errors of 0.002 to 0.003.
#[test]
fn daily_lookbacks_match_a_simulation() {
    let (ex, expiry) = (d("2026-07-16"), d("2026-12-18"));
    let paying = market(
        today(),
        100.0,
        &[(ex, 4.0)],
        Volatility::flat(0.25).unwrap(),
    );
    let floating = |kind| LookbackOption::floating("S", kind, expiry);
    let fixed = LookbackOption::fixed("S", Put, 95.0, expiry).unwrap();
    for (option, simulated) in [
        (floating(Call), 14.4161),
        (floating(Put), 17.8380),
        (fixed, 11.7743),
    ] {
        let ours = option.watched_daily().price(&paying).unwrap().npv;
        assert_near(ours, simulated, 0.012, "daily");
    }
}

/// The price and a constant together are lognormal.
#[derive(Debug)]
struct Displaced;

const SHIFT: f64 = 60.0;

impl CustomVolatility for Displaced {
    fn volatility(&self, years: f64, strike: f64) -> Result<f64> {
        let (f, k) = (100.0, strike.clamp(15.0, 600.0));
        let kind = if k < f { Put } else { Call };
        let price = black_price(kind, f + SHIFT, k + SHIFT, 0.15, years, 1.0)?;
        if price > 1e-200 {
            return black_volatility(kind, price, f, k, years, 1.0);
        }
        Ok(0.15 * ((f + SHIFT) / (k + SHIFT)).ln() / (f / k).ln())
    }
}

fn undrifted(spot: f64, volatility: Volatility) -> Market {
    let curve = DiscountCurve::flat(today(), RATE, DayCount::Actual365Fixed).unwrap();
    let share = Underlying::new(spot, "r").unwrap();
    Market::new(today())
        .with_curve("r", curve)
        .with_underlying("S", share.with_dividend_yield(RATE).unwrap())
        .with_volatility("S", volatility)
        .unwrap()
}

#[test]
fn local_volatility_reproduces_a_known_model() {
    let smile = undrifted(100.0, Volatility::custom(Arc::new(Displaced)));
    let plain = undrifted(100.0 + SHIFT, Volatility::flat(0.15).unwrap());
    let expiry = d("2026-12-18");
    let local = FiniteDifferenceEngine::default().with_local_volatility();
    let compare = |ours: OptionValue, exact: OptionValue, what: &str| {
        assert_near(ours.npv, exact.npv, 2e-3, what);
        assert_near(ours.delta, exact.delta, 1e-3, what);
        assert_near(ours.gamma, exact.gamma, 6e-4, what);
        assert_near(ours.theta, exact.theta, 0.01 * exact.theta.abs(), what);
    };
    let mut furthest: f64 = 0.0;
    for kind in [Call, Put] {
        let new = LookbackOption::floating("S", kind, expiry);
        let level = if kind == Call { 93.0 } else { 106.0 };
        let old = |s: f64| new.clone().with_extreme(level + s).unwrap();
        let fixed = |s: f64| LookbackOption::fixed("S", kind, 100.0 + s, expiry).unwrap();
        for (a, b) in [
            (new.clone(), new.clone()),
            (old(0.0), old(SHIFT)),
            (fixed(0.0), fixed(SHIFT)),
        ] {
            let (ours, exact) = (local.price(&a, &smile), b.price(&plain).unwrap());
            compare(ours.unwrap(), exact, &format!("{a:?}"));
            let simple = a.price(&smile).unwrap().npv;
            furthest = furthest.max((simple - exact.npv).abs());
        }
        let dates = averaged();
        let average = |s: f64| AsianOption::new("S", kind, 103.0 + s, expiry, &dates).unwrap();
        let ours = local.price(&average(0.0), &smile).unwrap();
        compare(ours, average(SHIFT).price(&plain).unwrap(), "average");
    }
    // The closed form with one volatility misses most of the smile.
    assert!(furthest > 0.3, "{furthest}");
}

#[test]
fn variance_with_dividends_follows_its_definition() {
    let model = Rest {
        paid: paid(),
        last: d("2026-12-18"),
        volatility: 0.27,
    };
    let quoted = model.market(&[model.paid[0].0, model.paid[1].0, model.last]);
    // Squared volatility of the whole price, summed over the days.
    let price = |date: Date, z: f64, floor: f64| {
        let t = years(today(), date);
        let rest = model.start()
            * Rest::growth(date)
            * (0.27 * t.sqrt() * z - 0.5 * 0.27 * 0.27 * t).exp();
        (rest, rest + floor)
    };
    let mut moves = 0.0;
    let mut day = today();
    while day < model.last {
        // From one day to the next, the mean of both ends.
        let next = day.add_days(1).unwrap();
        let ends = [
            (day, model.floor(day)),
            (
                next,
                model.floor(day) * Rest::growth(next) / Rest::growth(day),
            ),
        ];
        for (date, floor) in ends {
            let square = normal_mean(|z| {
                let (rest, whole) = price(date, z, floor);
                (0.27 * rest / whole).powi(2)
            });
            moves += 0.5 * square / 365.0;
        }
        day = next;
    }
    let falls: f64 = (model.paid.iter())
        .map(|&(ex, amount)| {
            normal_mean(|z| {
                let after = price(ex, z, model.floor(ex)).1;
                (after / (after + amount)).ln().powi(2)
            })
        })
        .sum();
    let dates = [today(), model.last];
    let swap = VarianceSwap::new("S", 0.25, &dates).unwrap();
    let swap = swap.with_annual_days(1.0).unwrap();
    let share = swap.fair_strike(&quoted).unwrap().powi(2);
    assert_near(share, moves, 2e-6, "single share");
    let index = swap.clone().with_dividends_in_returns();
    let index = index.fair_strike(&quoted).unwrap().powi(2);
    assert_near(index, moves + falls, 2e-6, "index");
    assert!(falls > 1e-3);

    // At one volatility for all strikes, that is the volatility of the whole price.
    let flat = market(today(), 100.0, &paid(), Volatility::flat(0.2).unwrap());
    let fair = swap.fair_strike(&flat).unwrap();
    assert_near(
        fair * fair,
        0.04 * years(today(), model.last),
        1e-15,
        "flat",
    );
    // The rest of the price is about 95% of it.
    let similar = Volatility::flat(0.27 * 0.95).unwrap();
    let similar = market(today(), 100.0, &paid(), similar);
    let index = swap.clone().with_dividends_in_returns();
    let fair = |swap: &VarianceSwap| swap.fair_strike(&similar).unwrap().powi(2);
    assert_near(fair(&index) - fair(&swap), falls, 0.01 * falls, "falls");
}

#[test]
fn past_dividends_are_taken_out_of_returns() {
    let dates = ["2026-03-12", "2026-03-13", "2026-06-18"].map(d);
    let paid = [(dates[1], 3.0), (d("2026-03-16"), 1.0)];
    let market = market(today(), 95.0, &paid, Volatility::flat(0.2).unwrap());
    let past = [(dates[0], 100.0), (dates[1], 96.0)];
    let market = market.with_past_prices("S", &past).unwrap();
    let swap = VarianceSwap::new("S", 0.2, &dates).unwrap();
    let ahead = 0.04 * years(today(), dates[2]);
    let expect = |swap: &VarianceSwap, before: [f64; 2]| {
        let returns = (96.0f64 / before[0]).ln().powi(2) + (95.0f64 / before[1]).ln().powi(2);
        let fair = swap.fair_strike(&market).unwrap();
        assert_near(fair * fair, 126.0 * (returns + ahead), 1e-12, "fair");
        let known = swap.realised_volatility(&market).unwrap().unwrap();
        let first = 252.0 * (96.0f64 / before[0]).ln().powi(2);
        assert_near(known * known, first, 1e-12, "realised");
    };
    expect(&swap, [97.0, 95.0]);
    expect(&swap.with_dividends_in_returns(), [100.0, 96.0]);
}

/// Ordinary moves and jumps of one size, at times that no one knows.
#[derive(Debug)]
struct Jumping {
    volatility: f64,
    size: f64,
    per_year: f64,
}

impl CustomVolatility for Jumping {
    fn volatility(&self, years: f64, strike: f64) -> Result<f64> {
        let forward = 100.0 * ((RATE - YIELD) * years).exp();
        let strike = strike.clamp(20.0, 400.0);
        let kind = if strike < forward { Put } else { Call };
        let expected = self.per_year * years;
        let (mut chance, mut price) = ((-expected).exp(), 0.0);
        for n in 0..40 {
            let moved = forward * (1.0 + self.size).powi(n) * (-expected * self.size).exp();
            price += chance * black_price(kind, moved, strike, self.volatility, years, 1.0)?;
            chance *= expected / f64::from(n + 1);
        }
        black_volatility(kind, price, forward, strike, years, 1.0)
    }
}

#[test]
fn jumps_add_the_variance_that_options_miss() {
    let (size, per_year) = (-0.2f64, 0.5);
    let surface = Volatility::custom(Arc::new(Jumping {
        volatility: 0.2,
        size,
        per_year,
    }));
    let market = market(today(), 100.0, &[], surface);
    let dates = [today(), d("2027-03-16")];
    let swap = VarianceSwap::new("S", 0.25, &dates).unwrap();
    let swap = swap.with_annual_days(1.0).unwrap();
    let exact = 0.04 + per_year * size.ln_1p().powi(2);
    let plain = swap.fair_strike(&market).unwrap().powi(2);
    assert!(exact - plain > 1.5e-3, "{exact} {plain}");
    let swap = swap.with_jumps(size, per_year).unwrap();
    assert_near(
        swap.fair_strike(&market).unwrap().powi(2),
        exact,
        2e-5,
        "with jumps",
    );
}

#[test]
fn caps_limit_the_variance() {
    let expiry = d("2027-03-16");
    let dates = [d("2026-03-13"), today(), expiry];
    let past = [(dates[0], 98.0), (dates[1], 100.0)];
    let market = market(today(), 100.0, &[], Volatility::flat(0.3).unwrap());
    let market = market.with_past_prices("S", &past).unwrap();
    let swap = VarianceSwap::new("S", 0.3, &dates).unwrap();
    let swap = swap.with_annual_days(2.0).unwrap();
    let known = (100.0f64 / 98.0).ln().powi(2);
    let fair = |swap: &VarianceSwap| swap.fair_strike(&market).unwrap().powi(2);
    for (cap, moves) in [(0.45, 1.2), (0.3, 0.8), (0.2, 1.0)] {
        // Remaining variance is lognormal, with a third of the variance of its own news.
        let deviation = moves / 3f64.sqrt();
        let exact = normal_mean(|z| {
            let later = 0.09 * (deviation * z - 0.5 * deviation * deviation).exp();
            (known + later).min(cap * cap)
        });
        let capped = swap.clone().with_cap(cap, moves).unwrap();
        // The kink is between points of the integral.
        assert_near(fair(&capped), exact, 5e-5, "cap");
    }
    assert_near(
        fair(&swap.clone().with_cap(5.0, 1.0).unwrap()),
        fair(&swap),
        1e-9,
        "no limit",
    );
    assert_near(
        fair(&swap.clone().with_cap(0.2, 0.0).unwrap()),
        0.04,
        1e-15,
        "certain",
    );

    // A quoted level replaces the surface, for the return still to come.
    let quoted = swap.clone().with_quoted_volatility(0.4).unwrap();
    assert_near(fair(&quoted), known + 0.16 / 2.0, 1e-15, "quoted");
    let value = quoted.price(&market).unwrap();
    let discount = market.curve("r").unwrap().discount(expiry).unwrap();
    assert_near(value.vega, discount * 0.4, 1e-12, "vega");
    let none = quoted.volatility_sensitivities(&market).unwrap();
    assert_eq!(none, vec![0.0]);

    for bad in [
        swap.clone().with_cap(0.0, 1.0),
        swap.clone().with_cap(0.5, -1.0),
        swap.clone().with_jumps(-1.0, 0.1),
        swap.clone().with_jumps(-0.1, f64::NAN),
        swap.with_quoted_volatility(0.0),
    ] {
        assert!(matches!(bad, Err(Error::InvalidInput(_))), "{bad:?}");
    }
}

/// Quotes on two curves, with a smile and two dividends.
fn quoted(kinds: (f64, f64, f64), smile: bool) -> Market {
    let (spot, rate, dividend) = kinds;
    let curve = |r: f64| DiscountCurve::flat(today(), r, DayCount::Actual365Fixed).unwrap();
    let share = Underlying::new(spot, "r").unwrap();
    let share = share.with_dividend_yield(dividend).unwrap();
    let row = |a: f64| vec![(75.0, a + 0.07), (100.0, a), (130.0, a - 0.02)];
    let surface = if smile {
        let rows = ["2026-04-17", "2026-12-18", "2027-06-18"].map(d);
        let rows = [
            (rows[0], row(0.27)),
            (rows[1], row(0.26)),
            (rows[2], row(0.25)),
        ];
        let surface = Volatility::by_strike(&rows).unwrap();
        surface.with_cubic_strikes().unwrap()
    } else {
        Volatility::by_expiry(&[(d("2026-06-19"), 0.27), (d("2027-06-18"), 0.25)]).unwrap()
    };
    Market::new(today())
        .with_curve("r", curve(rate))
        .with_underlying("S", share.with_cash_dividends(&paid()).unwrap())
        .with_volatility("S", surface)
        .unwrap()
        .with_past_prices("S", &[(d("2026-02-20"), 97.0)])
        .unwrap()
}

#[test]
fn greeks_with_dividends_match_differences() {
    let base = (100.0, 0.04, 0.01);
    let expiry = d("2026-12-18");
    let dates = averaged();
    let seen = [d("2026-02-20"), d("2026-08-21"), expiry];
    macro_rules! check {
        ($option:expr, $smile:expr, $step:expr, $limit:expr, $bend:expr) => {{
            let option = $option;
            let market = quoted(base, $smile);
            let value = option.price(&market).unwrap();
            let size = value.vega.abs().max(value.rho.abs());
            let npv = |m: &Market| option.price(m).unwrap().npv;
            let near = |ours: f64, other: f64, scale: f64, what: &str| {
                let gap = (ours - other).abs() / scale;
                assert!(gap < $limit, "{option:?} {what}: {ours} is not {other}");
            };
            let h = $step;
            let at = |s: f64, r: f64, q: f64| npv(&quoted((100.0 + s, 0.04 + r, 0.01 + q), $smile));
            let slope = |f: &dyn Fn(f64) -> f64, h: f64| (f(h) - f(-h)) / (2.0 * h);
            near(value.rho, slope(&|h| at(0.0, h, 0.0), h), size, "rho");
            let moved = slope(&|h| at(0.0, 0.0, h), h);
            near(value.dividend_rho, moved, size, "dividend rho");
            near(
                value.delta,
                slope(&|h| at(h, 0.0, 0.0), 0.2),
                0.01 * size,
                "delta",
            );
            let bend = at(1.0, 0.0, 0.0) + at(-1.0, 0.0, 0.0) - 2.0 * value.npv;
            assert_near(value.gamma, bend, $bend, "gamma");
            let slopes = option.volatility_sensitivities(&market).unwrap();
            let quotes = market.volatility_surface("S").unwrap().quotes();
            for ((label, quote), slope) in quotes.iter().zip(&slopes) {
                let at = |by: f64| {
                    npv(&market
                        .with_volatility_quote("S", label, quote + by)
                        .unwrap())
                };
                near(*slope, (at(h) - at(-h)) / (2.0 * h), size, label);
            }
            // Between quotes, it is variance that moves evenly, not volatility.
            assert_near(value.vega, slopes.iter().sum(), 0.02 * size, "vega");
        }};
    }
    let asian = |kind: OptionKind| AsianOption::new("S", kind, 101.0, expiry, &dates).unwrap();
    check!(asian(Call), true, 2e-3, 1e-3, 2e-4);
    check!(
        asian(Put).with_engine(AsianEngine::TurnbullWakeman),
        true,
        1e-4,
        2e-4,
        2e-4
    );
    let running = AsianOption::new("S", Call, 98.0, expiry, &seen).unwrap();
    check!(running, true, 2e-3, 1e-3, 2e-4);
    // On a grid, Greeks hold the local volatility, which with a smile depends on the spot
    // price. Without one, it does not.
    let geometric = AsianOption::new("S", Put, 98.0, expiry, &seen).unwrap();
    check!(geometric.with_geometric_average(), false, 1e-4, 2e-3, 2e-3);
    check!(asian(Call), false, 1e-4, 2e-3, 2e-3);
    let floating = |kind| LookbackOption::floating("S", kind, expiry);
    check!(floating(Call), false, 1e-4, 2e-3, 2e-3);
    check!(floating(Put).watched_daily(), false, 1e-4, 5e-3, 6e-3);
    let fixed = LookbackOption::fixed("S", Call, 104.0, expiry).unwrap();
    check!(fixed, false, 1e-4, 2e-3, 2e-3);
    let swap = VarianceSwap::new("S", 0.25, &seen).unwrap();
    let swap = swap.with_annual_days(100.0).unwrap();
    check!(swap.clone(), true, 1e-4, 1e-3, 2e-3);
    check!(
        swap.clone().with_dividends_in_returns(),
        true,
        1e-4,
        1e-3,
        2e-3
    );
    check!(
        swap.clone().with_dividends_in_returns(),
        false,
        1e-4,
        1e-3,
        2e-3
    );
    let capped = swap.with_cap(2.0, 0.9).unwrap();
    let capped = capped.with_jumps(-0.2, 0.3).unwrap();
    check!(capped, true, 1e-4, 1e-3, 2e-3);
}
