// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Speed of curve building and pricing.
#![allow(clippy::unwrap_used, missing_docs)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use oxi_ito::{
    AmericanOption, AsianEngine, AsianOption, Barrier, BarrierOption, BasketOption, BermudanOption,
    BermudanSwaption, Bond, CallableBond, CapFloor, CapQuotes, CapStrike, CapletVolatility, Date,
    DeltaConvention, DeltaSmile, EuropeanOption, FiniteDifferenceEngine, Heston, HestonCalibration,
    HullWhite, HullWhiteCalibration, Instrument, Jumps, Knock, LookbackOption, Market,
    MonteCarloEngine, OptionKind, OvernightIndex::Estr, OvernightSwap, PricingEngine,
    RainbowOption, RateLimits, Sabr, SabrCalibration, SabrMethod, Scenarios, Schedule,
    SpreadEngine, SpreadOption, Swaption, SwaptionStrike, SwaptionVolatility, Tenor,
    TermIndex::Euribor6M, TermSwap, Underlying, VarianceSwap, Volatility, VolatilityKind,
    black_price, black_volatility, ladder, price_many, rate_ladder, scenarios,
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
    let (ten_years, half_year) = ("10Y".parse().unwrap(), "6M".parse().unwrap());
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
        b.iter(|| scenarios(&ten, &market, &[("ESTR", &rows)]).unwrap())
    });

    let forecast: Vec<f64> = (0..1000)
        .flat_map(|i| (4..13).map(move |q| QUOTES[q].1 + f64::from(i) * 1e-6))
        .collect();
    c.bench_function("1,000 scenarios on two curves", |b| {
        let quotes: [(&str, &[f64]); 2] = [("ESTR", &rows), ("EURIBOR-6M", &forecast)];
        b.iter(|| scenarios(&term, &euros, &quotes).unwrap())
    });

    let schedule = Schedule::builder(today, today.add_tenor(ten_years).unwrap(), half_year);
    let bond = Bond::fixed_rate(0.04, schedule.build().unwrap()).unwrap();
    let bond = bond.with_discount_curve("ESTR");
    let settlement = bond.settlement_date(today).unwrap();
    c.bench_function("price a 10-year bond, curve ready", |b| {
        b.iter(|| bond.price(black_box(&market)).unwrap())
    });
    c.bench_function("yield of a 10-year bond", |b| {
        b.iter(|| bond.yield_at(black_box(101.5), settlement).unwrap())
    });
    c.bench_function("Z-spread of a 10-year bond", |b| {
        b.iter(|| bond.z_spread(&market, black_box(101.5), Some(2)).unwrap())
    });
    let mixed: Vec<&dyn Instrument> = (0..1000)
        .map(|i| match i % 3 {
            0 => &ten as &dyn Instrument,
            1 => &term,
            _ => &bond,
        })
        .collect();
    c.bench_function("price 1,000 mixed instruments", |b| {
        b.iter(|| price_many(&mixed, &euros).unwrap())
    });

    let shares = euros
        .with_underlying("ACME", Underlying::new(100.0, "ESTR").unwrap())
        .with_volatility("ACME", Volatility::flat(0.2).unwrap())
        .unwrap();
    let expiry = shares.as_of().add_days(400).unwrap();
    let option = EuropeanOption::new("ACME", OptionKind::Call, 105.0, expiry).unwrap();
    c.bench_function("price a European option and its Greeks", |b| {
        b.iter(|| black_box(&option).price(&shares).unwrap())
    });
    c.bench_function("sensitivities of a European option", |b| {
        b.iter(|| option.quote_sensitivities(&shares, "ESTR").unwrap())
    });
    let american = AmericanOption::new("ACME", OptionKind::Put, 105.0, expiry).unwrap();
    c.bench_function("price an American option", |b| {
        b.iter(|| black_box(&american).npv(&shares).unwrap())
    });
    c.bench_function("price an American option and its Greeks", |b| {
        b.iter(|| black_box(&american).price(&shares).unwrap())
    });
    let level = |barrier: Barrier| {
        let kind = OptionKind::Call;
        BarrierOption::new("ACME", kind, 105.0, expiry, Knock::Out, barrier).unwrap()
    };
    let single = level(Barrier::below(85.0).unwrap());
    c.bench_function("price a barrier option and its Greeks", |b| {
        b.iter(|| black_box(&single).price(&shares).unwrap())
    });
    let double = level(Barrier::outside(80.0, 140.0).unwrap());
    c.bench_function("price a double barrier option and its Greeks", |b| {
        b.iter(|| black_box(&double).price(&shares).unwrap())
    });
    let grid = FiniteDifferenceEngine::default();
    let on_grid = american.clone().with_finite_differences(grid);
    c.bench_function("price an American option by finite differences", |b| {
        b.iter(|| black_box(&on_grid).price(&shares).unwrap())
    });
    let strikes = |low: f64| (0..9).map(|i| (low + 10.0 * f64::from(i), 0.2)).collect();
    let dates = [100, 300, 500].map(|n| shares.as_of().add_days(n).unwrap());
    let surface = Volatility::by_strike(&dates.map(|date| (date, strikes(60.0)))).unwrap();
    let by_strike = shares.with_volatility("ACME", surface).unwrap();
    c.bench_function("price an option on a surface by strike", |b| {
        b.iter(|| black_box(&option).price(&by_strike).unwrap())
    });
    let weekly = |n: i32| -> Vec<Date> {
        (1..=n)
            .map(|i| shares.as_of().add_days(7 * i).unwrap())
            .collect()
    };
    let weeks = weekly(52);
    let asian = AsianOption::new("ACME", OptionKind::Call, 100.0, weeks[51], &weeks).unwrap();
    c.bench_function("price an average of 52 prices by Choi's method", |b| {
        b.iter(|| black_box(&asian).price(&shares).unwrap())
    });
    let quick = asian.clone().with_engine(AsianEngine::TurnbullWakeman);
    c.bench_function("price an average of 52 prices by Turnbull-Wakeman", |b| {
        b.iter(|| black_box(&quick).price(&shares).unwrap())
    });
    let lookback = LookbackOption::floating("ACME", OptionKind::Call, weeks[51]);
    c.bench_function("price a lookback option and its Greeks", |b| {
        b.iter(|| black_box(&lookback).price(&shares).unwrap())
    });
    let swap = VarianceSwap::new("ACME", 0.2, &weeks).unwrap();
    let on_grid = lookback.clone().with_finite_differences(grid);
    c.bench_function("price a lookback option by finite differences", |b| {
        b.iter(|| black_box(&on_grid).price(&shares).unwrap())
    });
    let on_grid = asian.clone().with_finite_differences(grid);
    c.bench_function("price an average of 52 prices by finite differences", |b| {
        b.iter(|| black_box(&on_grid).price(&shares).unwrap())
    });
    c.bench_function("price a variance swap on a surface by strike", |b| {
        b.iter(|| black_box(&swap).price(&by_strike).unwrap())
    });
    let year = shares.as_of().add_days(365).unwrap();
    let names = ["ACME", "B", "C", "D"];
    let mut several = shares.clone();
    for name in &names[1..] {
        several = several
            .with_underlying(*name, shares.underlying("ACME").unwrap().clone())
            .with_volatility(*name, Volatility::flat(0.3).unwrap())
            .unwrap();
    }
    let pairs = (0..4).flat_map(|i| (0..i).map(move |j| (names[i], names[j], 0.5)));
    let several = several
        .with_correlations(&pairs.collect::<Vec<_>>())
        .unwrap();
    let best = RainbowOption::best_of("ACME", "B", OptionKind::Call, 100.0, year).unwrap();
    c.bench_function("price the best of two and its Greeks", |b| {
        b.iter(|| black_box(&best).price(&several).unwrap())
    });
    let spread = SpreadOption::new("ACME", "B", OptionKind::Call, 5.0, year).unwrap();
    c.bench_function("price a spread option by Choi's method", |b| {
        b.iter(|| black_box(&spread).price(&several).unwrap())
    });
    let kirk = spread.clone().with_engine(SpreadEngine::Kirk);
    c.bench_function("price a spread option by Kirk's formula", |b| {
        b.iter(|| black_box(&kirk).price(&several).unwrap())
    });
    let weights = names.map(|name| (name, 0.25));
    let basket = BasketOption::new(&weights, OptionKind::Call, 100.0, year).unwrap();
    c.bench_function("price a basket of four and its Greeks", |b| {
        b.iter(|| black_box(&basket).price(&several).unwrap())
    });
    let local = single.with_finite_differences(grid.with_local_volatility());
    c.bench_function("price a barrier option with local volatility", |b| {
        b.iter(|| black_box(&local).price(&by_strike).unwrap())
    });
    let wings = [(0.25, -0.006, 0.002), (0.1, -0.011, 0.007)];
    let smiles = dates.map(|date| DeltaSmile::new(date, DeltaConvention::Spot, 0.2, &wings));
    let by_delta = shares
        .with_volatility("ACME", Volatility::by_delta(&smiles).unwrap())
        .unwrap();
    c.bench_function("price an option on a smile by delta, smile ready", |b| {
        b.iter(|| black_box(&option).price(&by_delta).unwrap())
    });
    c.bench_function("one smile quote changes, reprice", |b| {
        b.iter(|| {
            let moved = by_delta.with_volatility_quotes(
                "ACME",
                black_box(&[
                    0.2, -0.006, 0.002, -0.011, 0.007, 0.2, -0.006, 0.002, -0.011, 0.007, 0.21,
                    -0.006, 0.002, -0.011, 0.007,
                ]),
            );
            option.price(&moved.unwrap()).unwrap()
        })
    });
    let spots: Vec<f64> = (0..101).map(|i| 50.0 + f64::from(i)).collect();
    let shifts: Vec<f64> = (-5..=5).map(|i| f64::from(i) / 100.0).collect();
    c.bench_function(
        "ladder of 101 spot prices and 11 volatilities, smile by delta",
        |b| b.iter(|| ladder(&by_delta, "ACME", &spots, &shifts, |m| option.price(m)).unwrap()),
    );
    let (falls, rises, rhos) = (&spots, [0.02; 101], [0.6; 101]);
    let stress = Scenarios::new()
        .with_spots("ACME", falls)
        .with_volatility_shifts("ACME", &rises)
        .with_spots("B", falls)
        .with_correlations("ACME", "B", &rhos);
    c.bench_function("101 scenarios of a spread option", |b| {
        b.iter(|| stress.npvs(black_box(&spread), &several).unwrap())
    });
    c.bench_function("15 volatility quote sensitivities", |b| {
        b.iter(|| option.volatility_sensitivities(&by_delta).unwrap())
    });
    let simulation = MonteCarloEngine::default();
    c.bench_function("simulate a European option, 65,536 Sobol paths", |b| {
        b.iter(|| simulation.price(black_box(&option), &by_delta).unwrap())
    });
    let local = simulation.with_local_volatility();
    c.bench_function("the same with local volatility", |b| {
        b.iter(|| local.price(black_box(&option), &by_delta).unwrap())
    });
    let watch: Vec<Date> = (1..=12).map(|i| today.add_days(30 * i).unwrap()).collect();
    let average = AsianOption::new("ACME", OptionKind::Call, 105.0, watch[11], &watch).unwrap();
    c.bench_function(
        "simulate an average of 12 prices, 65,536 Sobol paths",
        |b| b.iter(|| simulation.price(black_box(&average), &by_delta).unwrap()),
    );
    c.bench_function("the same with Greeks", |b| {
        b.iter(|| {
            simulation
                .with_greeks()
                .price(black_box(&average), &by_delta)
                .unwrap()
        })
    });
    let early = BermudanOption::new("ACME", OptionKind::Put, 105.0, &watch).unwrap();
    c.bench_function("simulate a Bermudan option with 12 dates", |b| {
        b.iter(|| simulation.price(black_box(&early), &by_delta).unwrap())
    });
    c.bench_function("the same with an upper bound", |b| {
        let bounded = simulation.with_upper_bound();
        b.iter(|| bounded.price(black_box(&early), &by_delta).unwrap())
    });
    let falls: Vec<f64> = (0..20).map(|i| 100.0 - f64::from(i)).collect();
    let moves = Scenarios::new().with_spots("ACME", &falls);
    c.bench_function("20 scenarios of a simulated average", |b| {
        b.iter(|| {
            let value = |m: &Market| Ok(simulation.price(&average, m)?.npv);
            moves.values(black_box(&by_delta), value).unwrap()
        })
    });
    let price = black_price(OptionKind::Call, 100.0, 105.0, 0.2, 1.0, 0.98).unwrap();
    let mut model = Heston {
        initial_variance: 0.05,
        mean_reversion: 1.7,
        long_term_variance: 0.07,
        volatility_of_variance: 0.6,
        correlation: -0.65,
        jumps: None,
    };
    let under = |model| {
        let volatility = Volatility::heston(model).unwrap();
        shares.with_volatility("ACME", volatility).unwrap()
    };
    let heston = under(model);
    c.bench_function("Heston: price of a European option", |b| {
        b.iter(|| option.npv(black_box(&heston)).unwrap())
    });
    c.bench_function("Heston: price and Greeks", |b| {
        b.iter(|| option.price(black_box(&heston)).unwrap())
    });
    c.bench_function("Heston: sensitivities to the parameters", |b| {
        b.iter(|| option.volatility_sensitivities(black_box(&heston)).unwrap())
    });
    let expiry = today.add_days(365).unwrap();
    let american = AmericanOption::new("ACME", OptionKind::Put, 105.0, expiry).unwrap();
    c.bench_function("Heston: value of an American option", |b| {
        b.iter(|| american.npv(black_box(&heston)).unwrap())
    });
    c.bench_function("Heston: American option and Greeks", |b| {
        b.iter(|| american.price(black_box(&heston)).unwrap())
    });
    let smile = |k: f64| (k, 0.22 - 0.001 * (k - 100.0));
    let smile = [80.0, 100.0, 120.0].map(smile).to_vec();
    let surface = Volatility::by_strike(&[(expiry, smile)]).unwrap();
    let blended = surface.with_random_variance(model, 0.6).unwrap();
    let blended = shares.with_volatility("ACME", blended).unwrap();
    c.bench_function("Heston on a surface: value of an American option", |b| {
        b.iter(|| american.npv(black_box(&blended)).unwrap())
    });
    c.bench_function("Heston: simulate a European option", |b| {
        b.iter(|| simulation.price(black_box(&option), &heston).unwrap())
    });
    c.bench_function("Heston: simulate an average", |b| {
        b.iter(|| simulation.price(black_box(&average), &heston).unwrap())
    });
    c.bench_function("Heston: simulate a Bermudan option", |b| {
        b.iter(|| simulation.price(black_box(&early), &heston).unwrap())
    });
    model.jumps = Some(Jumps {
        per_year: 0.4,
        mean: -0.12,
        deviation: 0.15,
    });
    let bates = under(model);
    let points: Vec<(Date, Vec<f64>)> = [30, 90, 180, 365, 730]
        .map(|days| {
            (
                today.add_days(days).unwrap(),
                (0..10).map(|i| 70.0 + 7.0 * f64::from(i)).collect(),
            )
        })
        .to_vec();
    for (name, market, calibration) in [
        (
            "Heston: fit to 50 quotes",
            &heston,
            HestonCalibration::new(),
        ),
        (
            "Heston with jumps: fit to 50 quotes",
            &bates,
            HestonCalibration::new().with_jumps(),
        ),
    ] {
        let calibration = calibration.with_strikes(&points);
        c.bench_function(name, |b| {
            b.iter(|| calibration.fit(black_box(market), "ACME").unwrap().error())
        });
    }
    c.bench_function("Heston with jumps: price and Greeks", |b| {
        b.iter(|| option.price(black_box(&bates)).unwrap())
    });

    let index = Euribor6M;
    let volatility = CapletVolatility::flat(0.008).unwrap();
    let rates = Market::new(today)
        .with_ois_curve(Estr, &[("1Y", 0.0201), ("10Y", 0.0256)])
        .and_then(|m| m.with_term_curve(index, "ESTR", &[("DEP-6M", 0.0213), ("10Y", 0.0271)]))
        .and_then(|m| m.with_caplet_volatility(index, volatility))
        .unwrap();
    let cap = CapFloor::new(index, today, "10Y".parse().unwrap(), RateLimits::Cap(0.03))
        .unwrap()
        .with_discount_curve("ESTR");
    c.bench_function("10-year cap: price and Greeks", |b| {
        b.iter(|| cap.price(black_box(&rates)).unwrap())
    });
    c.bench_function("10-year cap: curve sensitivities", |b| {
        b.iter(|| cap.quote_sensitivities(black_box(&rates), "ESTR").unwrap())
    });
    let years = |n: i32| format!("{n}Y").parse().unwrap();
    let rows: Vec<_> = [1, 2, 5, 10, 20]
        .map(|expiry| {
            let row: [(Tenor, f64); 5] =
                [1, 2, 5, 10, 30].map(|length| (years(length), 0.0081 - 1e-5 * f64::from(expiry)));
            (years(expiry).into(), row.to_vec())
        })
        .to_vec();
    let smile = [-100.0, -50.0, 50.0, 100.0]
        .map(|k: f64| (SwaptionStrike::FromForward(k * 1e-4), 1e-5 * k.abs()));
    let smiles = vec![(years(5).into(), vec![(years(10), smile.to_vec())])];
    let volatility = SwaptionVolatility::at_the_money(&rows)
        .and_then(|v| v.with_smiles(&smiles))
        .unwrap();
    let swaps = Market::new(today)
        .with_ois_curve(Estr, &[("1Y", 0.0201), ("20Y", 0.0256)])
        .and_then(|m| m.with_term_curve(index, "ESTR", &[("DEP-6M", 0.0213), ("20Y", 0.0271)]))
        .and_then(|m| m.with_swaption_volatility(index, volatility))
        .unwrap();
    let swaption = Swaption::from_tenors(index, today, years(5), years(10))
        .and_then(|s| s.with_fixed_rate(0.03))
        .unwrap()
        .with_discount_curve("ESTR");
    c.bench_function("5-year option on a 10-year swap: price and Greeks", |b| {
        b.iter(|| swaption.price(black_box(&swaps)).unwrap())
    });
    c.bench_function(
        "5-year option on a 10-year swap: curve sensitivities",
        |b| {
            b.iter(|| {
                swaption
                    .quote_sensitivities(black_box(&swaps), "ESTR")
                    .unwrap()
            })
        },
    );
    let model = HullWhite::new(0.03, 0.009).unwrap();
    c.bench_function("swaption under Hull-White: price and Greeks", |b| {
        b.iter(|| model.price(black_box(&swaption), &swaps).unwrap())
    });
    c.bench_function("10-year cap under Hull-White: price and Greeks", |b| {
        b.iter(|| model.price(black_box(&cap), &rates).unwrap())
    });
    let bermudan = Swaption::from_tenors(index, today, years(1), years(9)).unwrap();
    let bermudan = bermudan.with_discount_curve("ESTR");
    let bermudan = BermudanSwaption::before_each_period(bermudan.swap().clone(), 2).unwrap();
    c.bench_function("Bermudan swaption with 9 dates: price and Greeks", |b| {
        b.iter(|| model.price(black_box(&bermudan), &swaps).unwrap())
    });
    c.bench_function("Bermudan swaption with 9 dates: quote sensitivities", |b| {
        b.iter(|| (model.quote_sensitivities(black_box(&bermudan), &swaps, "ESTR")).unwrap())
    });
    let day = |year| Date::new(year, 9, 15).unwrap();
    let schedule = Schedule::builder(day(2008), day(2018), "6M".parse().unwrap());
    let callable = Bond::fixed_rate(0.03, schedule.build().unwrap()).unwrap();
    let calls: Vec<_> = (2010..2018).map(|year| (day(year), 100.0)).collect();
    let callable = CallableBond::new(callable.with_discount_curve("ESTR")).with_calls(&calls);
    let callable = callable.unwrap();
    c.bench_function("bond with 8 calls: price and Greeks", |b| {
        b.iter(|| model.price(black_box(&callable), &swaps).unwrap())
    });
    c.bench_function("bond with 8 calls: option-adjusted spread", |b| {
        b.iter(|| (model.option_adjusted_spread(black_box(&callable), &swaps, 98.0, None)).unwrap())
    });
    let hedges: Vec<_> = (1..10)
        .map(|n| {
            let option = Swaption::from_tenors(index, today, years(n), years(10 - n));
            let option = option.unwrap().with_discount_curve("ESTR");
            option.at_the_money(&swaps).unwrap()
        })
        .collect();
    let calibration = HullWhiteCalibration::new(hedges)
        .with_reversion(0.03)
        .unwrap()
        .with_volatility_by_expiry();
    c.bench_function("fit 9 volatilities of Hull-White to 9 swaptions", |b| {
        b.iter(|| calibration.fit(black_box(&swaps)).unwrap())
    });
    let (rate_moves, rises) = ([-0.02, -0.01, 0.0, 0.01, 0.02], [-0.001, 0.0, 0.001]);
    let curves = ["ESTR", "EURIBOR-6M"];
    c.bench_function("rate ladder of 5 x 3 for a swaption", |b| {
        b.iter(|| {
            let value = |m: &Market| swaption.price(m);
            rate_ladder(
                black_box(&swaps),
                &curves,
                index,
                &rate_moves,
                &rises,
                value,
            )
            .unwrap()
        })
    });
    let refit = HullWhiteCalibration::new(bermudan.europeans().to_vec())
        .with_reversion(0.03)
        .unwrap()
        .with_volatility_by_expiry();
    c.bench_function(
        "rate ladder of 5 x 3 for a Bermudan swaption, fitted each time",
        |b| {
            b.iter(|| {
                let value = |m: &Market| refit.fit(m)?.model().price(&bermudan, m);
                rate_ladder(
                    black_box(&swaps),
                    &curves,
                    index,
                    &rate_moves,
                    &rises,
                    value,
                )
                .unwrap()
            })
        },
    );
    let model = Sabr::new(0.035, 0.5, 0.4, -0.2)
        .and_then(|m| m.with_shift(0.02))
        .unwrap();
    c.bench_function("SABR volatility by formula", |b| {
        b.iter(|| (black_box(model).volatility(VolatilityKind::Normal, 0.025, 0.035, 5.0)).unwrap())
    });
    let grid = model.with_method(SabrMethod::Grid);
    c.bench_function("SABR volatility on a grid", |b| {
        b.iter(|| (black_box(grid).volatility(VolatilityKind::Normal, 0.025, 0.035, 5.0)).unwrap())
    });
    let smile = [0.0, 0.01, 0.02, 0.025, 0.03, 0.04, 0.06]
        .map(|k| (k, 0.0075 + 0.9 * (k - 0.022) * (k - 0.022)));
    let calibration = SabrCalibration::new(0.5).with_shift(0.02);
    c.bench_function("fit a SABR model to 7 quotes", |b| {
        b.iter(|| (calibration.fit(VolatilityKind::Normal, 0.025, 5.0, black_box(&smile))).unwrap())
    });
    // 70 quotes: 10 lengths with 7 strikes each.
    let smiles: Vec<_> = (1..=10)
        .map(|years| {
            let strikes = (1..=7).map(|k| {
                let strike = 0.007 * f64::from(k);
                let volatility = 0.008 + 0.1 * (strike - 0.027).abs();
                (CapStrike::Rate(strike), volatility)
            });
            (format!("{years}Y").parse().unwrap(), strikes.collect())
        })
        .collect();
    let quotes = CapQuotes::by_strike(index, &smiles)
        .unwrap()
        .with_discount_curve("ESTR");
    let quoted = rates.with_cap_quotes(quotes).unwrap();
    quoted
        .curve("ESTR")
        .and(quoted.curve("EURIBOR-6M"))
        .unwrap();
    let values: Vec<f64> = (quoted.caplet_volatility_quotes(index).unwrap().iter())
        .map(|q| q.1)
        .collect();
    c.bench_function("solve 70 quotes for whole caps", |b| {
        b.iter(|| {
            let market = quoted
                .with_caplet_volatility_quotes(index, black_box(&values))
                .unwrap();
            market.unusual_cap_quotes(index).unwrap().len()
        })
    });

    c.bench_function("Black's formula", |b| {
        b.iter(|| black_price(OptionKind::Call, 100.0, black_box(105.0), 0.2, 1.0, 0.98))
    });
    c.bench_function("implied volatility", |b| {
        b.iter(|| black_volatility(OptionKind::Call, black_box(price), 100.0, 105.0, 1.0, 0.98))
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
