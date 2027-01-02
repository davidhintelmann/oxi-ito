// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Books of several kinds of instruments, and scenarios on several curves.
#![allow(clippy::disallowed_methods, clippy::unwrap_used, missing_docs)]

use oxi_ito::{
    AsianOption, BasketOption, CustomVolatility, DayCount, DeltaSmile, DiscountCurve,
    EuropeanOption, FxPair, MonteCarloEngine, OptionKind, PricingEngine, Result, Scenarios,
    SimulatedValue, Underlying, Volatility, ladder,
};
use oxi_ito::{
    Bond, Date, Deposit, Error, FloatingRateBond, Fra, Instrument, Market,
    OvernightIndex::{Estr, Sofr},
    OvernightSwap, RateFuture, Schedule,
    TermIndex::Euribor6M,
    TermSwap, price_many, scenarios,
};
use oxi_ito::{
    CapFloor, CapQuotes, RateLimits, Swaption, SwaptionExpiry, SwaptionStrike, SwaptionVolatility,
    Tenor, rate_ladder,
};

const ESTR: [(&str, f64); 3] = [("1Y", 0.0201), ("5Y", 0.0229), ("10Y", 0.0256)];
const EURIBOR: [(&str, f64); 3] = [("DEP-6M", 0.0213), ("5Y", 0.0245), ("10Y", 0.0271)];

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

fn today() -> Date {
    d("2026-03-16")
}

fn market() -> Market {
    Market::new(today())
        .with_ois_curve(Estr, &ESTR)
        .and_then(|m| m.with_term_curve(Euribor6M, "ESTR", &EURIBOR))
        .and_then(|m| m.with_ois_curve(Sofr, &[("1Y", 0.036), ("5Y", 0.035)]))
        .unwrap()
}

/// One of each instrument.
fn book() -> Vec<Box<dyn Instrument>> {
    let schedule = |start, end| {
        Schedule::builder(d(start), d(end), "6M".parse().unwrap())
            .build()
            .unwrap()
    };
    let five = "5Y".parse().unwrap();
    vec![
        Box::new(OvernightSwap::new(Estr, today(), five).unwrap()),
        Box::new(term_swap()),
        Box::new(
            Bond::fixed_rate(0.03, schedule("2025-01-15", "2032-01-15"))
                .unwrap()
                .with_discount_curve("ESTR"),
        ),
        Box::new(
            FloatingRateBond::new(Euribor6M, schedule("2026-04-15", "2030-04-15"))
                .unwrap()
                .with_discount_curve("ESTR"),
        ),
        Box::new(Deposit::new(Estr, today(), "3M".parse().unwrap()).unwrap()),
        Box::new(Fra::new(Euribor6M, today(), 3).unwrap()),
        Box::new(RateFuture::new(Sofr, 2026, 6).unwrap()),
    ]
}

fn term_swap() -> TermSwap {
    TermSwap::new(Euribor6M, today(), "7Y".parse().unwrap())
        .and_then(|s| s.with_fixed_rate(0.025))
        .unwrap()
        .with_discount_curve("ESTR")
}

#[test]
fn a_mixed_book_equals_single_prices() {
    let (book, market) = (book(), market());
    let values = price_many(&book, &market).unwrap();
    let single: Vec<f64> = book.iter().map(|i| i.npv(&market).unwrap()).collect();
    assert_eq!(values, single);
    assert!(values.iter().all(|v| *v != 0.0), "{values:?}");
    assert_eq!(values[1], term_swap().price(&market).unwrap().npv);
    let borrowed: Vec<&dyn Instrument> = book.iter().map(|i| &**i).collect();
    assert_eq!(price_many(&borrowed, &market).unwrap(), values);
    let slopes = |i: &dyn Instrument| i.quote_sensitivities(&market, "ESTR").unwrap();
    assert_eq!(
        slopes(&*book[1]),
        term_swap().quote_sensitivities(&market, "ESTR").unwrap()
    );
}

#[test]
fn the_first_error_of_a_book_is_returned() {
    let missing = |name: &str| Bond::zero_coupon(d("2030-01-15")).with_discount_curve(name);
    let mut book = book();
    book.insert(2, Box::new(missing("FIRST")));
    book.push(Box::new(missing("SECOND")));
    let error = price_many(&book, &market()).unwrap_err();
    assert!(error.to_string().contains("FIRST"), "{error}");
}

#[test]
fn curves_move_together() {
    let (swap, market) = (term_swap(), market());
    let shifts = [0.0, 1e-3, -2e-3, 5e-3];
    let rows = |quotes: [(&str, f64); 3], size: f64| -> Vec<f64> {
        let row = |s: &f64| quotes.map(|q| q.1 + s * size);
        shifts.iter().flat_map(row).collect()
    };
    let (estr, euribor) = (rows(ESTR, 1.0), rows(EURIBOR, 0.5));
    let one_by_one: Vec<f64> = (0..shifts.len())
        .map(|i| {
            let row = |rows: &[f64]| rows[3 * i..3 * i + 3].to_vec();
            let moved = market.with_quotes("ESTR", row(&estr)).unwrap();
            let moved = moved.with_quotes("EURIBOR-6M", row(&euribor)).unwrap();
            swap.price(&moved).unwrap().npv
        })
        .collect();
    assert_eq!(one_by_one[0], swap.price(&market).unwrap().npv);

    let both: [(&str, &[f64]); 2] = [("ESTR", &estr), ("EURIBOR-6M", &euribor)];
    assert_eq!(scenarios(&swap, &market, &both).unwrap(), one_by_one);
    // The order of the curves does not matter, nor how the instrument is held.
    let swapped = [both[1], both[0]];
    let boxed: Box<dyn Instrument> = Box::new(swap.clone());
    assert_eq!(scenarios(&*boxed, &market, &swapped).unwrap(), one_by_one);
    // Moving both differs from adding up the moves of each.
    let alone = |i: usize| scenarios(&swap, &market, &both[i..=i]).unwrap()[3] - one_by_one[0];
    assert!((alone(0) + alone(1) - (one_by_one[3] - one_by_one[0])).abs() > 1e-9);
}

#[test]
fn bad_scenarios_give_errors() {
    let (swap, market) = (term_swap(), market());
    let six = [0.02; 6];
    type Quotes<'a> = &'a [(&'a str, &'a [f64])];
    let cases: [(Quotes<'_>, &str); 5] = [
        (&[], "something to move"),
        (&[("ESTR", &six[1..])], "do not divide"),
        (&[("ESTR", &six), ("ESTR", &six)], "twice"),
        (
            &[("ESTR", &six), ("EURIBOR-6M", &six[..3])],
            "has 1 scenarios, but the first has 2",
        ),
        (&[("ESTR", &six), ("SONIA", &six)], "SONIA"),
    ];
    for (quotes, message) in cases {
        let error = scenarios(&swap, &market, quotes).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
    let bad = [0.02, f64::NAN, 0.02];
    let error = scenarios(&swap, &market, &[("ESTR", &bad)]).unwrap_err();
    assert!(matches!(error, Error::InvalidInput(_)), "{error}");
    assert!(
        scenarios(&swap, &market, &[("ESTR", &[])])
            .unwrap()
            .is_empty()
    );
}

/// Two shares and an exchange rate, each with another kind of volatility.
fn options_market() -> Market {
    let flat = |r| DiscountCurve::flat(today(), r, DayCount::Actual365Fixed).unwrap();
    let pair: FxPair = "EURUSD".parse().unwrap();
    let smiles: Vec<DeltaSmile> = [
        ("1M", 0.0725, -0.0045, 0.0017),
        ("1Y", 0.0765, -0.007, 0.0023),
    ]
    .into_iter()
    .map(|(tenor, money, reversal, butterfly)| {
        let expiry = pair.expiry_date(today(), tenor.parse().unwrap()).unwrap();
        let convention = pair.delta_convention(today(), expiry).unwrap();
        DeltaSmile::new(expiry, convention, money, &[(0.25, reversal, butterfly)])
    })
    .collect();
    let strikes = |up: f64| vec![(80.0, 0.31 + up), (100.0, 0.27 + up), (120.0, 0.25 + up)];
    let by_strike = [
        (d("2026-06-19"), strikes(0.0)),
        (d("2027-06-18"), strikes(-0.01)),
    ];
    let volatility = [
        ("ACME", Volatility::by_strike(&by_strike).unwrap()),
        ("BOLT", Volatility::flat(0.3).unwrap()),
        ("EURUSD", Volatility::by_delta(&smiles).unwrap()),
    ];
    let mut market = Market::new(today())
        .with_curve("USD", flat(0.036))
        .with_curve("EUR", flat(0.021))
        .with_underlying("ACME", Underlying::new(100.0, "USD").unwrap())
        .with_underlying("BOLT", Underlying::new(50.0, "USD").unwrap())
        .with_underlying("EURUSD", Underlying::fx(pair, 1.17, "EUR", "USD").unwrap())
        .with_correlations(&[("ACME", "BOLT", 0.5), ("BOLT", "EURUSD", 0.1)])
        .unwrap();
    for (name, volatility) in volatility {
        market = market.with_volatility(name, volatility).unwrap();
    }
    market
}

fn call(name: &str, strike: f64) -> EuropeanOption {
    EuropeanOption::new(name, OptionKind::Call, strike, d("2026-12-18")).unwrap()
}

#[test]
fn everything_moves_together() {
    let base = options_market();
    let basket = [("ACME", 1.0), ("BOLT", 2.0)];
    let basket = BasketOption::new(&basket, OptionKind::Call, 200.0, d("2026-12-18")).unwrap();
    let (spots, others) = ([100.0, 85.0, 110.0], [50.0, 45.0, 52.0]);
    let (shifts, rhos) = ([0.0, 0.05, -0.02], [0.5, 0.9, 0.2]);
    let old: Vec<f64> = base
        .volatility_surface("ACME")
        .unwrap()
        .quotes()
        .iter()
        .map(|q| q.1)
        .collect();
    let quotes: Vec<f64> = [1.0, 1.1, 0.98]
        .iter()
        .flat_map(|k| old.iter().map(move |q| q * k))
        .collect();
    let all = Scenarios::new()
        .with_volatility_shifts("ACME", &shifts)
        .with_spots("ACME", &spots)
        .with_spots("BOLT", &others)
        .with_correlations("BOLT", "ACME", &rhos)
        .with_volatility_quotes("ACME", &quotes);
    let expected: Vec<f64> = (0..3)
        .map(|i| {
            let row: Vec<f64> = quotes[6 * i..6 * i + 6]
                .iter()
                .map(|q| q + shifts[i])
                .collect();
            let moved = base
                .with_spot("ACME", spots[i])
                .and_then(|m| m.with_spot("BOLT", others[i]))
                .and_then(|m| m.with_volatility_quotes("ACME", &row))
                .and_then(|m| m.with_correlation("ACME", "BOLT", rhos[i]))
                .unwrap();
            basket.price(&moved).unwrap().npv
        })
        .collect();
    assert_eq!(all.npvs(&basket, &base).unwrap(), expected);
    assert_eq!(expected[0], basket.price(&base).unwrap().npv);
}

#[test]
fn correlations_change_at_once() {
    // Going from one valid set to the other one pair at a time would be refused.
    let base = options_market()
        .with_correlations(&[
            ("ACME", "BOLT", 0.9),
            ("ACME", "EURUSD", 0.9),
            ("BOLT", "EURUSD", 0.9),
        ])
        .unwrap();
    assert!(base.with_correlation("ACME", "BOLT", -0.9).is_err());
    let option = call("ACME", 100.0);
    let (down, up) = ([-0.9], [0.9]);
    let moves = Scenarios::new()
        .with_correlations("ACME", "BOLT", &down)
        .with_correlations("ACME", "EURUSD", &down)
        .with_correlations("BOLT", "EURUSD", &up);
    assert!(moves.npvs(&option, &base).is_ok());
    let one = Scenarios::new().with_correlations("ACME", "BOLT", &down);
    assert!(one.npvs(&option, &base).is_err());
}

#[test]
fn shifts_apply_to_every_quote() {
    let base = options_market();
    for (name, strikes) in [("ACME", [80.0, 95.0, 120.0]), ("BOLT", [30.0, 50.0, 80.0])] {
        let moved = base.with_volatility_shift(name, 0.02).unwrap();
        for strike in strikes {
            let at = |m: &Market| m.volatility(name, d("2026-06-19"), Some(strike)).unwrap();
            // Between quotes, variance is interpolated rather than volatility.
            let allowed = if strike == 95.0 { 1e-4 } else { 1e-14 };
            assert!(
                (at(&moved) - at(&base) - 0.02).abs() < allowed,
                "{name} {strike}"
            );
        }
    }
    // Reversals and butterflies stay.
    let moved = base.with_volatility_shift("EURUSD", 0.01).unwrap();
    let quotes = |m: &Market| m.volatility_surface("EURUSD").unwrap().quotes();
    for ((label, before), (_, after)) in quotes(&base).into_iter().zip(quotes(&moved)) {
        let shift = if label.ends_with("ATM") { 0.01 } else { 0.0 };
        assert!((after - before - shift).abs() < 1e-15, "{label}");
    }
    assert!(base.with_volatility_shift("ACME", -0.3).is_err());
    assert!(base.with_volatility_shift("ACME", f64::NAN).is_err());
}

#[derive(Debug)]
struct Skew;

impl CustomVolatility for Skew {
    fn volatility(&self, years: f64, strike: f64) -> Result<f64> {
        Ok(0.25 + 0.01 * years - 0.1 * (strike / 100.0).ln())
    }
}

#[test]
fn volatility_from_user_code_can_be_shifted() {
    let custom = Volatility::custom(std::sync::Arc::new(Skew));
    let base = options_market().with_volatility("ACME", custom).unwrap();
    let at = |m: &Market| m.volatility("ACME", d("2026-12-18"), Some(90.0));
    let twice = base.with_volatility_shift("ACME", 0.02).unwrap();
    let twice = twice.with_volatility_shift("ACME", 0.01).unwrap();
    assert!((at(&twice).unwrap() - at(&base).unwrap() - 0.03).abs() < 1e-15);
    assert!(at(&base.with_volatility_shift("ACME", -0.5).unwrap()).is_err());
    let rows = [0.2; 4];
    let error = Scenarios::new()
        .with_volatility_quotes("ACME", &rows)
        .npvs(&call("ACME", 90.0), &base);
    assert!(matches!(error, Err(Error::Unsupported(_))), "{error:?}");
}

#[test]
fn ladders_equal_single_prices() {
    let base = options_market();
    let shifts = [0.0, -0.01, 0.02];
    for (name, strike, spots) in [
        ("ACME", 100.0, [80.0, 100.0, 125.0]),
        ("EURUSD", 1.2, [1.05, 1.17, 1.3]),
    ] {
        let option = call(name, strike);
        let values = ladder(&base, name, &spots, &shifts, |m| option.price(m)).unwrap();
        assert_eq!(values.len(), 9);
        for (i, value) in values.iter().enumerate() {
            let moved = base.with_spot(name, spots[i / 3]).unwrap();
            let moved = moved.with_volatility_shift(name, shifts[i % 3]).unwrap();
            assert_eq!(*value, option.price(&moved).unwrap());
        }
        assert_eq!(values[3], option.price(&base).unwrap());
    }

    let npv = |m: &Market| call("ACME", 100.0).npv(m);
    assert!(ladder(&base, "ACME", &[], &shifts, npv).unwrap().is_empty());
    assert!(ladder(&base, "ACME", &[90.0, -1.0], &[0.0], npv).is_err());
    assert!(matches!(
        ladder(&base, "CORE", &[90.0], &[0.0], npv),
        Err(Error::MissingUnderlying(_))
    ));
    // Spot prices alone need no volatility.
    let curve = DiscountCurve::flat(today(), 0.036, DayCount::Actual365Fixed).unwrap();
    let bare = Market::new(today())
        .with_curve("USD", curve)
        .with_underlying("ACME", Underlying::new(100.0, "USD").unwrap());
    let forward = |m: &Market| m.forward("ACME", d("2026-12-18"));
    assert_eq!(
        ladder(&bare, "ACME", &[90.0], &[0.0], forward)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn moves_that_do_not_fit_give_errors() {
    let (base, option) = (options_market(), call("ACME", 100.0));
    let (one, two) = ([0.1], [0.1, 0.2]);
    let cases = [
        (Scenarios::new(), "something to move"),
        (
            Scenarios::new()
                .with_spots("ACME", &one)
                .with_spots("ACME", &one),
            "twice",
        ),
        (
            Scenarios::new()
                .with_correlations("ACME", "BOLT", &one)
                .with_correlations("BOLT", "ACME", &one),
            "twice",
        ),
        (
            Scenarios::new()
                .with_spots("ACME", &two)
                .with_volatility_shifts("BOLT", &one),
            "has 1 scenarios, but the first has 2",
        ),
        (
            Scenarios::new().with_volatility_quotes("ACME", &two),
            "do not divide",
        ),
        (Scenarios::new().with_spots("CORE", &one), "CORE"),
        (
            Scenarios::new().with_volatility_shifts("CORE", &one),
            "CORE",
        ),
    ];
    for (moves, message) in cases {
        let error = moves.npvs(&option, &base).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
}

/// The same random numbers everywhere: a scenario is what the option alone is worth there.
#[test]
fn simulated_scenarios_share_random_numbers() {
    let base = options_market();
    let dates = [d("2026-09-18"), d("2026-12-18")];
    let average = AsianOption::new("ACME", OptionKind::Call, 100.0, dates[1], &dates).unwrap();
    let engine = MonteCarloEngine::default()
        .with_paths(4096)
        .unwrap()
        .with_random_numbers();
    let price = |m: &Market| engine.price(&average, m);
    let (spots, shifts) = ([100.0, 100.0, 101.0], [0.0, 0.02, 0.0]);
    let moves = Scenarios::new()
        .with_spots("ACME", &spots)
        .with_volatility_shifts("ACME", &shifts);
    let found = moves.values(&base, price).unwrap();
    for (i, value) in found.iter().enumerate() {
        let market = base.with_spot("ACME", spots[i]).unwrap();
        let market = market.with_volatility_shift("ACME", shifts[i]).unwrap();
        assert_eq!(*value, price(&market).unwrap());
    }
    let table = ladder(&base, "ACME", &[100.0, 101.0], &[0.0, 0.02], price).unwrap();
    assert_eq!(
        [&table[0], &table[1], &table[2]],
        [&found[0], &found[1], &found[2]]
    );

    // Over many seeds, a difference varies much less than a value does.
    let spread = |get: &dyn Fn(&[SimulatedValue]) -> f64| {
        let all: Vec<f64> = (0..40)
            .map(|seed| {
                let engine = engine.with_seed(seed);
                get(&moves.values(&base, |m| engine.price(&average, m)).unwrap())
            })
            .collect();
        let mean = all.iter().sum::<f64>() / 40.0;
        (all.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / 39.0).sqrt()
    };
    let (value, difference) = (spread(&|v| v[0].npv), spread(&|v| v[2].npv - v[0].npv));
    assert!(difference < 0.2 * value, "{difference} {value}");
}

/// Rates with caps quoted whole, and swaptions by distance from the forward rate.
fn rates_market() -> Market {
    let smile = |low, mid, high| {
        vec![
            (SwaptionStrike::FromForward(-0.01), low),
            (SwaptionStrike::FromForward(0.0), mid),
            (SwaptionStrike::FromForward(0.01), high),
        ]
    };
    let swaptions = SwaptionVolatility::by_strike(&[
        (
            SwaptionExpiry::After(tenor("1Y")),
            vec![(tenor("5Y"), smile(0.0085, 0.0080, 0.0083))],
        ),
        (
            SwaptionExpiry::After(tenor("5Y")),
            vec![(tenor("5Y"), smile(0.0081, 0.0077, 0.0079))],
        ),
    ]);
    let caps = CapQuotes::at_the_money(Euribor6M, &[(tenor("2Y"), 0.0075), (tenor("5Y"), 0.0081)]);
    market()
        .with_swaption_volatility(Euribor6M, swaptions.unwrap())
        .and_then(|m| m.with_cap_quotes(caps.unwrap().with_discount_curve("ESTR")))
        .unwrap()
}

fn tenor(text: &str) -> Tenor {
    text.parse().unwrap()
}

fn cap() -> CapFloor {
    let limits = RateLimits::Cap(0.026);
    let cap = CapFloor::new(Euribor6M, today(), tenor("4Y"), limits).unwrap();
    cap.with_discount_curve("ESTR")
}

fn swaption() -> Swaption {
    let payer = Swaption::from_tenors(Euribor6M, today(), tenor("2Y"), tenor("5Y")).unwrap();
    payer
        .with_fixed_rate(0.027)
        .unwrap()
        .with_discount_curve("ESTR")
}

#[test]
fn volatilities_of_rates_move() {
    let base = rates_market();
    let values = |quotes: Vec<(String, f64)>| quotes.into_iter().map(|q| q.1);
    let caps: Vec<f64> = values(base.caplet_volatility_quotes(Euribor6M).unwrap()).collect();
    let surface = base.swaption_volatility_surface(Euribor6M).unwrap();
    let swaptions: Vec<f64> = values(surface.quotes()).collect();
    let rows = |old: &[f64]| -> Vec<f64> {
        let factors = [1.0, 1.05, 0.9];
        let row = |k: f64| old.iter().map(move |q| q * k).collect::<Vec<_>>();
        factors.into_iter().flat_map(row).collect()
    };
    let (cap_rows, swaption_rows) = (rows(&caps), rows(&swaptions));
    let (rates, rises) = ([0.0, 0.01, -0.005], [0.0, 0.001, -0.0005]);
    let moves = Scenarios::new()
        .with_caplet_volatility_shifts(Euribor6M, &rises)
        .with_swaption_volatility_shifts(Euribor6M, &rises)
        .with_caplet_volatility_quotes(Euribor6M, &cap_rows)
        .with_swaption_volatility_quotes(Euribor6M, &swaption_rows)
        .with_curve_shifts("ESTR", &rates)
        .with_curve_shifts("EURIBOR-6M", &rates);
    let book: [&dyn Instrument; 2] = [&cap(), &swaption()];
    for instrument in book {
        let found = moves.npvs(instrument, &base).unwrap();
        assert_eq!(found[0], instrument.npv(&base).unwrap());
        for (i, value) in found.iter().enumerate() {
            let row = |all: &[f64]| -> Vec<f64> {
                let width = all.len() / 3;
                let row = &all[i * width..(i + 1) * width];
                row.iter().map(|q| q + rises[i]).collect()
            };
            let curve = |old: &[(&'static str, f64)]| -> Vec<f64> {
                old.iter().map(|q| q.1 + rates[i]).collect()
            };
            let moved = base
                .with_quotes("ESTR", curve(&ESTR))
                .and_then(|m| m.with_quotes("EURIBOR-6M", curve(&EURIBOR)))
                .and_then(|m| m.with_caplet_volatility_quotes(Euribor6M, &row(&cap_rows)))
                .and_then(|m| m.with_swaption_volatility_quotes(Euribor6M, &row(&swaption_rows)))
                .unwrap();
            assert_eq!(*value, instrument.npv(&moved).unwrap());
        }
    }
}

#[test]
fn rate_ladders_equal_single_prices() {
    let base = rates_market();
    let curves = ["ESTR", "EURIBOR-6M"];
    let (rates, rises) = ([-0.01, 0.0, 0.02], [0.0, 0.001]);
    let ladder = |curves: &[&str], rates: &[f64], rises: &[f64]| {
        rate_ladder(&base, curves, Euribor6M, rates, rises, |m| {
            Ok((cap().price(m)?.npv, swaption().price(m)?.npv))
        })
    };
    let found = ladder(&curves, &rates, &rises).unwrap();
    assert_eq!(found.len(), 6);
    for (i, value) in found.iter().enumerate() {
        let (rate, rise) = (rates[i / 2], rises[i % 2]);
        let moved = base
            .with_curve_shift("EURIBOR-6M", rate)
            .and_then(|m| m.with_curve_shift("ESTR", rate))
            .and_then(|m| m.with_caplet_volatility_shift(Euribor6M, rise))
            .and_then(|m| m.with_swaption_volatility_shift(Euribor6M, rise))
            .unwrap();
        let expected = (cap().npv(&moved).unwrap(), swaption().npv(&moved).unwrap());
        assert_eq!(*value, expected);
    }
    assert!(found[1].0 > found[0].0 && found[4].0 > found[2].0);

    // Small moves of everything are the sums of the exact sensitivities.
    let h = 1e-6;
    let small = ladder(&curves, &[-h, h], &[0.0]).unwrap();
    let change = (small[1].1 - small[0].1) / (2.0 * h);
    let slopes = curves.map(|c| swaption().quote_sensitivities(&base, c).unwrap());
    let total: f64 = slopes.iter().flatten().sum();
    assert!(
        (change - total).abs() < 1e-6 * total.abs(),
        "{change} {total}"
    );
    let small = ladder(&curves, &[0.0], &[-h, h]).unwrap();
    let change = (small[1].0 - small[0].0) / (2.0 * h);
    let total: f64 = (cap().volatility_sensitivities(&base).unwrap().iter()).sum();
    assert!(
        (change - total).abs() < 1e-6 * total.abs(),
        "{change} {total}"
    );

    let error = |curves: &[&str]| ladder(curves, &[0.0], &[0.0]).unwrap_err().to_string();
    assert!(error(&[]).contains("curves that move"));
    assert!(error(&["ESTR", "ESTR"]).contains("twice"));
    assert!(error(&["GBP"]).contains("GBP"));
    // Rates alone need no volatility.
    let npv = |m: &Market| term_swap().npv(m);
    let only = |rises: &[f64]| rate_ladder(&market(), &curves, Euribor6M, &rates, rises, npv);
    assert_eq!(only(&[0.0]).unwrap().len(), 3);
    assert!(matches!(only(&[0.001]), Err(Error::MissingVolatility(_))));
}

#[test]
fn futures_fall_when_rates_rise() {
    let quotes = [
        ("FUT-2026-06", 96.4),
        ("FUT-2026-09", 96.45),
        ("2Y", 0.0352),
    ];
    let base = Market::new(today()).with_ois_curve(Sofr, &quotes).unwrap();
    let moved = base.with_curve_shift("SOFR", 0.001).unwrap();
    let found: Vec<f64> = moved.quotes("SOFR").unwrap().iter().map(|q| q.1).collect();
    for (found, expected) in found.iter().zip([96.3, 96.35, 0.0362]) {
        assert!((found - expected).abs() < 1e-12);
    }
    // All forward rates rise by about as much. After the futures it is less, because swaps are
    // quoted with annual compounding: 10 basis points are then 9.5 of a daily rate.
    for date in ["2026-07-15", "2026-10-15", "2027-06-15"] {
        let rate = |m: &Market| m.rate(Sofr, d(date)).unwrap();
        let rise = rate(&moved) - rate(&base);
        assert!((rise - 0.001).abs() < 6e-5, "{date} {rise}");
    }
    assert!(base.with_curve_shift("SOFR", f64::NAN).is_err());
}

#[test]
fn rate_moves_that_do_not_fit_give_errors() {
    let (base, option) = (rates_market(), swaption());
    let (one, two) = ([0.001], [0.001, 0.002]);
    let new = Scenarios::new;
    let cases = [
        (
            new().with_swaption_volatility_quotes(Euribor6M, &two),
            "do not divide",
        ),
        (new().with_caplet_volatility_quotes(Sofr, &two), "SOFR"),
        (new().with_swaption_volatility_shifts(Sofr, &two), "SOFR"),
        (new().with_curve_shifts("GBP", &one), "GBP"),
        (
            new()
                .with_swaption_volatility_shifts(Euribor6M, &one)
                .with_swaption_volatility_shifts(Euribor6M, &one),
            "the shift of swaption volatilities of EURIBOR-6M is given twice",
        ),
        (
            new()
                .with_curve_shifts("ESTR", &two)
                .with_caplet_volatility_shifts(Euribor6M, &one),
            "the shift of cap volatilities of EURIBOR-6M has 1 scenarios, but the first has 2",
        ),
    ];
    for (moves, message) in cases {
        let error = moves.npvs(&option, &base).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
}
