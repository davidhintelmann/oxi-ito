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
    let american = AmericanOption::new("ACME", OptionKind::Put, 100.0, expiry).unwrap();
    let error = american.price(&base).unwrap_err().to_string();
    assert!(error.contains("Heston"), "{error}");
    let barrier = Barrier::above(130.0).unwrap();
    let barrier =
        BarrierOption::new("ACME", OptionKind::Call, 100.0, expiry, Knock::Out, barrier).unwrap();
    assert!(matches!(barrier.price(&base), Err(Error::Unsupported(_))));
    let european = EuropeanOption::new("ACME", OptionKind::Put, 100.0, expiry).unwrap();
    let grid = european.with_finite_differences(FiniteDifferenceEngine::default());
    assert!(matches!(grid.price(&base), Err(Error::Unsupported(_))));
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
