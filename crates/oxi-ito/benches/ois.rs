// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Speed of curve building and swap pricing.
#![allow(clippy::unwrap_used, missing_docs)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use oxi_ito::{
    Date, Market, OvernightIndex::Estr, OvernightSwap, TermIndex::Euribor6M, TermSwap, price_many,
    scenarios,
};

const QUOTES: [(&str, f64); 13] = [
    ("1W", 0.01245),
    ("1M", 0.01281),
    ("3M", 0.01143),
    ("6M", 0.01111),
    ("1Y", 0.01153),
    ("2Y", 0.01510),
    ("3Y", 0.01916),
    ("5Y", 0.02523),
    ("7Y", 0.02934),
    ("10Y", 0.03380),
    ("15Y", 0.03702),
    ("20Y", 0.03703),
    ("30Y", 0.03369),
];

fn benches(c: &mut Criterion) {
    let today: Date = "2009-02-05".parse().unwrap();
    let market = Market::new(today).with_ois_curve(Estr, &QUOTES).unwrap();
    let swap = |tenor: &str| {
        let swap = OvernightSwap::new(Estr, today, tenor.parse().unwrap()).unwrap();
        swap.with_fixed_rate(0.03).unwrap()
    };
    let ten = swap("10Y");
    ten.price(&market).unwrap();

    c.bench_function("price, curve ready", |b| {
        b.iter(|| ten.price(black_box(&market)).unwrap())
    });
    c.bench_function("one quote changes, reprice", |b| {
        b.iter(|| {
            let moved = market.with_quote("ESTR", "10Y", black_box(0.0339)).unwrap();
            ten.price(&moved).unwrap()
        })
    });
    c.bench_function("13 quote sensitivities, new curve", |b| {
        b.iter(|| {
            let moved = market.with_quote("ESTR", "10Y", black_box(0.0339)).unwrap();
            ten.quote_sensitivities(&moved, "ESTR").unwrap()
        })
    });
    let euros = Market::new(today)
        .with_ois_curve(Estr, &QUOTES)
        .unwrap()
        .with_term_curve(Euribor6M, "ESTR", &QUOTES[4..])
        .unwrap();
    let term = TermSwap::new(Euribor6M, today, "10Y".parse().unwrap());
    let term = term.unwrap().with_discount_curve("ESTR");
    c.bench_function("discount quote changes, reprice on two curves", |b| {
        b.iter(|| {
            let moved = euros.with_quote("ESTR", "10Y", black_box(0.0339)).unwrap();
            term.price(&moved).unwrap()
        })
    });
    c.bench_function("sensitivities across two curves, new curves", |b| {
        b.iter(|| {
            let moved = euros.with_quote("ESTR", "10Y", black_box(0.0339)).unwrap();
            term.quote_sensitivities(&moved, "ESTR").unwrap()
        })
    });
    let book: Vec<_> = (0..1000)
        .map(|i| swap(&format!("{}Y", 1 + i % 29)))
        .collect();
    c.bench_function("price 1,000 swaps", |b| {
        b.iter(|| price_many(&book, &market).unwrap())
    });
    let rows: Vec<f64> = (0..1000)
        .flat_map(|i| QUOTES.map(|q| q.1 + f64::from(i) * 1e-6))
        .collect();
    c.bench_function("1,000 curve scenarios", |b| {
        b.iter(|| scenarios(&ten, &market, "ESTR", &rows).unwrap())
    });
}

criterion_group! {
    name = ois;
    config = Criterion::default()
        .sample_size(20)
        .warm_up_time(std::time::Duration::from_millis(500))
        .measurement_time(std::time::Duration::from_secs(2));
    targets = benches
}
criterion_main!(ois);
