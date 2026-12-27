// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Books of several kinds of instruments, and scenarios on several curves.
#![allow(clippy::unwrap_used, missing_docs)]

use oxi_ito::{
    Bond, Date, Deposit, Error, FloatingRateBond, Fra, Instrument, Market,
    OvernightIndex::{Estr, Sofr},
    OvernightSwap, RateFuture, Schedule,
    TermIndex::Euribor6M,
    TermSwap, price_many, scenarios,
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
        (&[], "a curve to move"),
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
