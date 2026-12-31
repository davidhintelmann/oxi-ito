// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

//! Options under the models of Heston and Bates.

use oxi_ito::*;

fn day(year: i32, month: u32, day: u32) -> Date {
    Date::new(year, month, day).unwrap()
}

fn today() -> Date {
    day(2026, 3, 16)
}

fn heston() -> Heston {
    Heston {
        initial_variance: 0.05,
        mean_reversion: 1.7,
        long_term_variance: 0.07,
        volatility_of_variance: 0.6,
        correlation: -0.65,
        jumps: None,
    }
}

fn bates() -> Heston {
    Heston {
        jumps: Some(Jumps {
            per_year: 0.4,
            mean: -0.12,
            deviation: 0.15,
        }),
        ..heston()
    }
}

fn rate_market(as_of: Date, rate: f64) -> Market {
    let curve = DiscountCurve::flat(as_of, rate, DayCount::Actual365Fixed).unwrap();
    Market::new(as_of).with_curve("USD", curve)
}

fn market(model: Heston, spot: f64, rate: f64, as_of: Date) -> Market {
    rate_market(as_of, rate)
        .with_underlying(
            "ACME",
            Underlying::new(spot, "USD")
                .unwrap()
                .with_dividend_yield(0.015)
                .unwrap(),
        )
        .with_volatility("ACME", Volatility::heston(model).unwrap())
        .unwrap()
}

type Price = Box<dyn Fn(&Market) -> OptionValue>;
type Slopes = Box<dyn Fn(&Market) -> Vec<f64>>;

fn contracts() -> Vec<(String, Price, Slopes)> {
    let mut all: Vec<(String, Price, Slopes)> = vec![];
    for kind in [OptionKind::Call, OptionKind::Put] {
        for strike in [70.0, 100.0, 104.0, 135.0] {
            for expiry in [day(2026, 4, 17), day(2027, 3, 19)] {
                let name = format!("{kind} {strike} {expiry}");
                let option = EuropeanOption::new("ACME", kind, strike, expiry)
                    .unwrap()
                    .with_quantity(-3.0)
                    .unwrap();
                let same = option.clone();
                all.push((
                    name.clone(),
                    Box::new(move |m| option.price(m).unwrap()),
                    Box::new(move |m| same.volatility_sensitivities(m).unwrap()),
                ));
                for payout in [Payout::Cash(7.0), Payout::Asset] {
                    let option = DigitalOption::new("ACME", kind, strike, expiry, payout).unwrap();
                    let same = option.clone();
                    all.push((
                        format!("{name} {payout:?}"),
                        Box::new(move |m| option.price(m).unwrap()),
                        Box::new(move |m| same.volatility_sensitivities(m).unwrap()),
                    ));
                }
            }
        }
    }
    let dates: Vec<Date> = Calendar::Nyse
        .business_days(today(), day(2026, 12, 18))
        .collect();
    let swap = VarianceSwap::new("ACME", 0.2, &dates[1..]).unwrap();
    let capped = swap.clone().with_cap(0.4, 0.8).unwrap();
    for (name, swap) in [("swap", swap), ("capped", capped)] {
        let same = swap.clone();
        all.push((
            name.to_owned(),
            Box::new(move |m| swap.price(m).unwrap()),
            Box::new(move |m| same.volatility_sensitivities(m).unwrap()),
        ));
    }
    all
}

/// All Greeks are those of the model: variance stays while the price moves.
#[test]
fn greeks_match_differences() {
    for model in [heston(), bates()] {
        let base = market(model, 100.0, 0.04, today());
        for (name, price, slopes) in contracts() {
            let value = price(&base);
            let near = |found: f64, expected: f64, size: f64, what: &str| {
                assert!(
                    (found - expected).abs() < size,
                    "{name} {what}: {found} {expected}"
                );
            };
            let at = |spot: f64| price(&market(model, spot, 0.04, today()));
            let h = 0.01;
            let (up, down) = (at(100.0 + h), at(100.0 - h));
            near(value.delta, (up.npv - down.npv) / (2.0 * h), 1e-5, "delta");
            near(
                value.gamma,
                (up.delta - down.delta) / (2.0 * h),
                1e-5,
                "gamma",
            );
            let h = 1e-5;
            let at = |by: f64| price(&base.with_volatility_shift("ACME", by).unwrap()).npv;
            near(value.vega, (at(h) - at(-h)) / (2.0 * h), 1e-4, "vega");
            let at = |rate: f64| price(&market(model, 100.0, rate, today())).npv;
            near(
                value.rho,
                (at(0.04 + h) - at(0.04 - h)) / (2.0 * h),
                1e-4,
                "rho",
            );

            let found = slopes(&base);
            let quotes = base.volatility_surface("ACME").unwrap().quotes();
            assert_eq!(found.len(), quotes.len());
            for ((label, x), slope) in quotes.iter().zip(found) {
                let at = |by: f64| {
                    price(&base.with_volatility_quote("ACME", label, x + by).unwrap()).npv
                };
                near(slope, (at(h) - at(-h)) / (2.0 * h), 1e-4, label);
            }
            // A swap also earns the variance of the first day.
            if !name.contains("2026-04") && !name.contains("ap") {
                let later = market(model, 100.0, 0.04, today().add_days(1).unwrap());
                let sooner = market(model, 100.0, 0.04, today().add_days(-1).unwrap());
                let change = (price(&later).npv - price(&sooner).npv) * 182.5;
                near(value.theta, change, 2e-3, "theta");
            }
        }
    }
}

/// The model describes the price without the known value of dividends up to expiry.
#[test]
fn cash_dividends_lower_the_price_of_the_model() {
    let expiry = day(2027, 3, 19);
    let paid = [
        (day(2026, 5, 14), 2.0),
        (day(2026, 11, 12), 3.0),
        (day(2027, 5, 13), 4.0),
    ];
    let build = |model: Heston, spot: f64, rates: [f64; 2], as_of: Date| {
        let [growth, own] = rates;
        let curve = |rate| DiscountCurve::flat(as_of, rate, DayCount::Actual365Fixed).unwrap();
        let share = Underlying::new(spot, "GROWTH").unwrap();
        let share = share.with_dividend_curve("OWN");
        let share = share.with_cash_dividends(&paid).unwrap();
        Market::new(as_of)
            .with_curve("GROWTH", curve(growth))
            .with_curve("OWN", curve(own))
            .with_underlying("ACME", share)
            .with_volatility("ACME", Volatility::heston(model).unwrap())
            .unwrap()
    };
    let rates = [0.04, 0.015];
    // What the dividends are worth today, in shares that pay the dividend curve.
    let worth: f64 = (paid[..2].iter())
        .map(|(date, amount)| {
            let years = f64::from(date.unix_days() - today().unix_days()) / 365.0;
            amount * (-(rates[0] - rates[1]) * years).exp()
        })
        .sum();
    for model in [heston(), bates()] {
        let base = build(model, 100.0, rates, today());
        let lower = market(model, 100.0 - worth, 0.04, today());
        let mut options: Vec<(Price, Slopes)> = vec![];
        for (kind, strike) in [(OptionKind::Call, 105.0), (OptionKind::Put, 90.0)] {
            let one = EuropeanOption::new("ACME", kind, strike, expiry).unwrap();
            let two = one.clone();
            options.push((
                Box::new(move |m| one.price(m).unwrap()),
                Box::new(move |m| two.volatility_sensitivities(m).unwrap()),
            ));
            for payout in [Payout::Cash(7.0), Payout::Asset] {
                let one = DigitalOption::new("ACME", kind, strike, expiry, payout).unwrap();
                let two = one.clone();
                options.push((
                    Box::new(move |m| one.price(m).unwrap()),
                    Box::new(move |m| two.volatility_sensitivities(m).unwrap()),
                ));
            }
        }
        for (price, by_parameter) in &options {
            let (value, same) = (price(&base), price(&lower));
            let near = |found: f64, expected: f64, size: f64, what: &str| {
                assert!(
                    (found - expected).abs() < size,
                    "{what}: {found} {expected}"
                );
            };
            near(value.npv, same.npv, 1e-10, "value");
            near(value.delta, same.delta, 1e-12, "delta");
            near(value.gamma, same.gamma, 1e-12, "gamma");
            near(value.vega, same.vega, 1e-9, "vega");
            for (a, b) in by_parameter(&base).iter().zip(by_parameter(&lower)) {
                near(*a, b, 1e-9, "parameter");
            }
            let h = 1e-5;
            let at = |by: [f64; 2]| {
                let rates = [rates[0] + by[0], rates[1] + by[1]];
                price(&build(model, 100.0, rates, today())).npv
            };
            let rho = (at([h, 0.0]) - at([-h, 0.0])) / (2.0 * h);
            near(value.rho, rho, 1e-4, "rho");
            let rho = (at([0.0, h]) - at([0.0, -h])) / (2.0 * h);
            near(value.dividend_rho, rho, 1e-4, "dividend rho");
            let on = |days| {
                let date = today().add_days(days).unwrap();
                price(&build(model, 100.0, rates, date)).npv
            };
            near(value.theta, (on(1) - on(-1)) * 182.5, 2e-3, "theta");
        }
        // Quotes of a curve that was built from them.
        let quoted = |by: f64| {
            let curve = [("2Y", 0.04 + by)];
            let market = base.with_ois_curve(OvernightIndex::Sofr, &curve).unwrap();
            let share = Underlying::new(100.0, "SOFR").unwrap();
            let share = share.with_dividend_curve("OWN");
            market.with_underlying("ACME", share.with_cash_dividends(&paid).unwrap())
        };
        for kind in [OptionKind::Call, OptionKind::Put] {
            let option = EuropeanOption::new("ACME", kind, 100.0, expiry).unwrap();
            let found = option.quote_sensitivities(&quoted(0.0), "SOFR").unwrap();
            let h = 1e-5;
            let at = |by: f64| option.price(&quoted(by)).unwrap().npv;
            let expected = (at(h) - at(-h)) / (2.0 * h);
            assert!((found[0] - expected).abs() < 1e-4, "{found:?} {expected}");
            // What the volatility of the model at a strike gives.
            let (forward, years) = (base.forward("ACME", expiry).unwrap(), 368.0 / 365.0);
            let volatility = base.volatility("ACME", expiry, Some(100.0)).unwrap();
            let discount = (-rates[0] * years).exp();
            let same = black_price(kind, forward, 100.0, volatility, years, discount).unwrap();
            assert!((option.price(&base).unwrap().npv - same).abs() < 1e-10);
        }
    }
    let swap = VarianceSwap::new("ACME", 0.2, &[today(), expiry]).unwrap();
    assert!(swap.price(&build(heston(), 100.0, rates, today())).is_ok());
}

/// A digital option is the limit of a spread, a put follows from the call, and the
/// volatility given for a strike gives the price of the model.
#[test]
fn values_fit_together() {
    let market = market(bates(), 100.0, 0.04, today());
    let expiry = day(2026, 12, 18);
    let price = |kind, strike| {
        let option = EuropeanOption::new("ACME", kind, strike, expiry).unwrap();
        option.price(&market).unwrap().npv
    };
    let forward = market.forward("ACME", expiry).unwrap();
    let discount = market.curve("USD").unwrap().discount(expiry).unwrap();
    for strike in [40.0, 90.0, forward, 110.0, 250.0] {
        let (call, put) = (
            price(OptionKind::Call, strike),
            price(OptionKind::Put, strike),
        );
        assert!((call - put - discount * (forward - strike)).abs() < 1e-12);
        let volatility = market.volatility("ACME", expiry, Some(strike)).unwrap();
        let years = f64::from(expiry.unix_days() - today().unix_days()) / 365.0;
        let same = black_price(
            OptionKind::Call,
            forward,
            strike,
            volatility,
            years,
            discount,
        );
        assert!((same.unwrap() - call).abs() < 1e-11, "{strike}");
        let h = 1e-3;
        for (kind, sign) in [(OptionKind::Call, -1.0), (OptionKind::Put, 1.0)] {
            let digital = DigitalOption::new("ACME", kind, strike, expiry, Payout::Cash(1.0));
            let found = digital.unwrap().price(&market).unwrap().npv;
            let spread = sign * (price(kind, strike + h) - price(kind, strike - h)) / (2.0 * h);
            assert!((found - spread).abs() < 1e-8, "{strike} {found} {spread}");
        }
    }
}

/// Without jumps, expected variance is what options at all strikes are worth.
#[test]
fn variance_swaps_match_options() {
    let expiry = day(2026, 12, 18);
    let dates: Vec<Date> = Calendar::Nyse.business_days(today(), expiry).collect();
    let swap = VarianceSwap::new("ACME", 0.2, &dates).unwrap();
    let base = market(heston(), 100.0, 0.04, today());
    let forward = base.forward("ACME", expiry).unwrap();
    let mut sum = 0.0;
    let step = 0.01;
    let years = f64::from(expiry.unix_days() - today().unix_days()) / 365.0;
    for i in -500..=300 {
        let strike = forward * (f64::from(i) * step).exp();
        let volatility = base.volatility("ACME", expiry, Some(strike)).unwrap();
        let kind = if i > 0 {
            OptionKind::Call
        } else {
            OptionKind::Put
        };
        sum += 2.0 / strike
            * step
            * black_price(kind, forward, strike, volatility, years, 1.0).unwrap();
    }
    // The corner at the forward costs the sum a sixth of its square step.
    let fair = swap.fair_strike(&base).unwrap();
    let returns = (dates.len() - 1) as f64;
    let found = fair * fair * returns / 252.0;
    assert!((found - sum).abs() < 1e-4, "{found} {sum}");
}

#[test]
fn unsuitable_requests_are_refused() {
    let base = market(heston(), 100.0, 0.04, today());
    let expiry = day(2026, 12, 18);
    let asian = AsianOption::new(
        "ACME",
        OptionKind::Call,
        100.0,
        expiry,
        &[day(2026, 6, 1), expiry],
    )
    .unwrap();
    assert!(matches!(asian.price(&base), Err(Error::Unsupported(_))));

    for change in [
        Heston {
            initial_variance: -0.01,
            ..heston()
        },
        Heston {
            mean_reversion: 0.0,
            ..heston()
        },
        Heston {
            long_term_variance: f64::NAN,
            ..heston()
        },
        Heston {
            volatility_of_variance: -1.0,
            ..heston()
        },
        Heston {
            correlation: 1.0,
            ..heston()
        },
        Heston {
            jumps: Some(Jumps {
                per_year: -1.0,
                mean: 0.0,
                deviation: 0.1,
            }),
            ..heston()
        },
    ] {
        assert!(Volatility::heston(change).is_err(), "{change:?}");
    }
    assert!(base.with_volatility_shift("ACME", -0.3).is_err());
    assert!(base.volatility_arbitrage("ACME").unwrap().is_empty());
    let model = base.volatility_surface("ACME").unwrap().heston_model();
    assert_eq!(model, Some(heston()));
}

/// Strikes far beyond any price still have values.
#[test]
fn extreme_strikes_have_values() {
    for model in [heston(), bates()] {
        let base = market(model, 100.0, 0.04, today());
        for expiry in [day(2026, 3, 17), day(2027, 3, 16), day(2056, 3, 16)] {
            for strike in [1e-8, 1e-3, 1.0, 1e4, 1e10] {
                for kind in [OptionKind::Call, OptionKind::Put] {
                    let option = EuropeanOption::new("ACME", kind, strike, expiry).unwrap();
                    let value = option.price(&base).unwrap();
                    assert!(value.npv >= 0.0 && value.delta.abs() <= 1.0, "{value:?}");
                    assert!(value.vega.is_finite() && value.theta.is_finite());
                }
            }
        }
    }
}

/// The same bits on every platform and for any number of threads.
#[test]
fn values_never_change() {
    let mut bits = vec![];
    for model in [heston(), bates()] {
        let base = market(model, 100.0, 0.04, today());
        for (_, price, _) in contracts().iter().step_by(5) {
            let value = price(&base);
            for x in [value.npv, value.delta, value.gamma, value.vega, value.theta] {
                bits.push(x.to_bits());
            }
        }
    }
    let mixed = bits.iter().fold(0u64, |all, b| all.rotate_left(7) ^ b);
    assert_eq!((bits.len(), mixed), (100, 15_559_396_729_250_378_577));
}

/// Tables 4 to 8 of S. Boyarchenko and S. Levendorskii (2019), "Sinh-acceleration":
/// puts at an extreme volatility of variance, rounded to ten digits.
#[test]
fn published_values() {
    let near = [85.0, 90.0, 95.0, 100.0, 105.0, 110.0, 115.0];
    let far = [90.0, 100.0, 110.0, 120.0, 130.0, 140.0, 150.0];
    #[rustfmt::skip]
    let tables = [
        (0.004, near, [8.75606e-7, 0.0004112657, 0.046751956, 1.0603962422, 5.0125262734,
            9.991210204, 14.9908003682]),
        (0.1, near, [1.1764633175, 1.8719759966, 2.9150895284, 4.5125209091, 7.067104472,
            10.7962013124, 15.2373482324]),
        (1.0, near, [4.7941827931, 5.6161173264, 6.646714606, 8.0122168751, 9.9462613433,
            12.730505446, 16.3323981366]),
        (5.0, far, [8.9118170191, 11.3017608315, 14.4866039624, 18.9062479333, 24.8561314222,
            32.0308080039, 39.9171298805]),
        (15.0, far, [12.4856557684, 14.8462073848, 17.4752559196, 20.4094193312, 23.6896491628,
            27.3577089222, 31.4493345118]),
    ];
    let expiry = day(2027, 3, 16);
    for (years, strikes, values) in tables {
        // One year in which everything happens faster is the same as `years`.
        let model = Heston {
            initial_variance: 0.18 * years,
            mean_reversion: 0.30 * years,
            long_term_variance: 0.18 * years,
            volatility_of_variance: 2.44 * years,
            correlation: -0.58,
            jumps: None,
        };
        let market = rate_market(today(), 0.02 * years)
            .with_underlying("ACME", Underlying::new(100.0, "USD").unwrap())
            .with_volatility("ACME", Volatility::heston(model).unwrap())
            .unwrap();
        for (strike, expected) in strikes.into_iter().zip(values) {
            let option = EuropeanOption::new("ACME", OptionKind::Put, strike, expiry).unwrap();
            let found = option.price(&market).unwrap().npv;
            assert!(
                (found - expected).abs() < 2e-10,
                "{years} {strike}: {found} {expected}"
            );
        }
    }
}

/// Cash dividends under a model: Greeks match differences, and a model that hardly moves gives
/// the value of a smile that says the same.
#[test]
fn variance_swaps_with_cash_dividends_are_consistent() {
    let expiry = day(2026, 12, 18);
    let dates: Vec<Date> = Calendar::Nyse.business_days(today(), expiry).collect();
    let cash = [(day(2026, 5, 11), 2.0), (day(2026, 8, 10), 3.0)];
    let with = |model: Heston, spot: f64, rate: f64, cash: &[(Date, f64)]| {
        let mut stock = Underlying::new(spot, "USD").unwrap();
        if !cash.is_empty() {
            stock = stock.with_cash_dividends(cash).unwrap();
        }
        let curve = DiscountCurve::flat(today(), rate, DayCount::Actual365Fixed).unwrap();
        Market::new(today())
            .with_curve("USD", curve)
            .with_underlying("ACME", stock)
            .with_volatility("ACME", Volatility::heston(model).unwrap())
            .unwrap()
    };
    let moved = |by: f64| {
        let shift = |v: f64| (v.sqrt() + by).powi(2);
        Heston {
            initial_variance: shift(heston().initial_variance),
            long_term_variance: shift(heston().long_term_variance),
            ..heston()
        }
    };
    for counts in [false, true] {
        let mut swap = VarianceSwap::new("ACME", 0.2, &dates).unwrap();
        if counts {
            swap = swap.with_dividends_in_returns();
        }
        let npv =
            |by: f64, spot: f64, rate: f64| swap.npv(&with(moved(by), spot, rate, &cash)).unwrap();
        let value = swap.price(&with(heston(), 100.0, 0.04, &cash)).unwrap();
        let near = |name: &str, a: f64, b: f64| {
            assert!(
                (a - b).abs() < 1e-6 + 1e-5 * b.abs(),
                "{counts} {name}: {a} {b}"
            );
        };
        let slope = |up: f64, down: f64, h: f64| (up - down) / (2.0 * h);
        near(
            "delta",
            value.delta,
            slope(npv(0.0, 100.1, 0.04), npv(0.0, 99.9, 0.04), 0.1),
        );
        let bend = npv(0.0, 101.0, 0.04) - 2.0 * value.npv + npv(0.0, 99.0, 0.04);
        near("gamma", value.gamma, bend);
        near(
            "vega",
            value.vega,
            slope(npv(1e-4, 100.0, 0.04), npv(-1e-4, 100.0, 0.04), 1e-4),
        );
        near(
            "rho",
            value.rho,
            slope(npv(0.0, 100.0, 0.0401), npv(0.0, 100.0, 0.0399), 1e-4),
        );
        let by_quote = swap
            .volatility_sensitivities(&with(heston(), 100.0, 0.04, &cash))
            .unwrap();
        let bumped = |by: f64| {
            let model = Heston {
                correlation: heston().correlation + by,
                ..heston()
            };
            swap.npv(&with(model, 100.0, 0.04, &cash)).unwrap()
        };
        near(
            "correlation",
            by_quote[4],
            slope(bumped(1e-3), bumped(-1e-3), 1e-3),
        );
        // Prices whose variance hardly moves, against options at all strikes.
        let calm = Heston {
            initial_variance: 0.04,
            long_term_variance: 0.04,
            volatility_of_variance: 1e-5,
            jumps: None,
            ..heston()
        };
        let model = swap.fair_strike(&with(calm, 100.0, 0.04, &cash)).unwrap();
        let plain = with(calm, 100.0, 0.04, &cash);
        let smiles: Vec<(Date, Vec<(f64, f64)>)> = [cash[0].0, cash[1].0, expiry]
            .map(|date| (date, vec![(80.0, 0.2), (100.0, 0.2), (125.0, 0.2)]))
            .to_vec();
        let smile = plain
            .with_volatility("ACME", Volatility::by_strike(&smiles).unwrap())
            .unwrap();
        let options = swap.fair_strike(&smile).unwrap();
        assert!(
            (model - options).abs() < 2e-5,
            "{counts}: {model} {options}"
        );
        let without = swap.fair_strike(&with(calm, 100.0, 0.04, &[])).unwrap();
        assert!(counts || model < without);
    }
}
