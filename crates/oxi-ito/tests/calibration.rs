// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

//! Heston and Bates models fitted to volatilities.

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

fn flat(rate: f64) -> DiscountCurve {
    DiscountCurve::flat(today(), rate, DayCount::Actual365Fixed).unwrap()
}

/// A share whose volatility is that of a model.
fn world(model: Heston, dividends: &[(Date, f64)]) -> Market {
    let share = Underlying::new(100.0, "USD").unwrap();
    Market::new(today())
        .with_curve("USD", flat(0.04))
        .with_underlying("ACME", share.with_cash_dividends(dividends).unwrap())
        .with_volatility("ACME", Volatility::heston(model).unwrap())
        .unwrap()
}

fn grid() -> Vec<(Date, Vec<f64>)> {
    [
        day(2026, 4, 17),
        day(2026, 6, 19),
        day(2026, 12, 18),
        day(2027, 12, 17),
    ]
    .iter()
    .zip([0.5, 1.0, 1.5, 2.5])
    .map(|(&date, wide)| {
        let strikes = (-3..=3).map(|i| 100.0 + f64::from(i) * 9.0 * wide);
        (date, strikes.collect())
    })
    .collect()
}

/// The same market with quotes by strike in place of the model, each off by `noise`.
fn quoted(world: &Market, mut noise: impl FnMut() -> f64) -> Market {
    let mut smiles = vec![];
    for (date, strikes) in grid() {
        let mut one = |k: f64| {
            (
                k,
                world.volatility("ACME", date, Some(k)).unwrap() + noise(),
            )
        };
        smiles.push((date, strikes.into_iter().map(&mut one).collect()));
    }
    let surface = Volatility::by_strike(&smiles).unwrap();
    world.with_volatility("ACME", surface).unwrap()
}

fn numbers(model: Heston) -> Vec<f64> {
    let quotes = Volatility::heston(model).unwrap().quotes();
    quotes.into_iter().map(|q| q.1).collect()
}

fn close(found: Heston, expected: Heston, size: f64) {
    let (found, expected) = (numbers(found), numbers(expected));
    assert_eq!(found.len(), expected.len());
    for (a, b) in found.iter().zip(&expected) {
        assert!((a - b).abs() < size, "{found:?} {expected:?}");
    }
}

/// Quotes that a model made lead back to it, also with cash dividends.
#[test]
fn models_are_recovered() {
    let dividends = [(day(2026, 5, 14), 2.0), (day(2026, 11, 12), 2.0)];
    for (model, calibration) in [
        (heston(), HestonCalibration::new()),
        (bates(), HestonCalibration::new().with_jumps()),
    ] {
        for paid in [&dividends[..0], &dividends] {
            let market = quoted(&world(model, paid), || 0.0);
            for weights in [FitWeights::Equal, FitWeights::Vega] {
                let calibration = calibration.clone().with_weights(weights);
                let fit = calibration.fit(&market, "ACME").unwrap();
                assert!(fit.has_converged() && fit.largest_error() < 1e-9);
                close(fit.model(), model, 1e-6);
                let option = EuropeanOption::new("ACME", OptionKind::Put, 90.0, day(2026, 12, 18));
                let price = |m: &Market| option.as_ref().unwrap().price(m).unwrap().npv;
                assert!((price(fit.market()) - price(&world(model, paid))).abs() < 1e-7);
            }
        }
    }
}

/// Smiles by delta, with the butterflies of brokers, are read at their strikes.
#[test]
fn currency_smiles_are_fitted() {
    let pair: FxPair = "EURUSD".parse().unwrap();
    let smiles: Vec<DeltaSmile> = [
        (day(2026, 4, 16), 0.0740, -0.0040, 0.0017, -0.0075, 0.0050),
        (day(2026, 9, 16), 0.0755, -0.0035, 0.0021, -0.0070, 0.0072),
        (day(2027, 3, 16), 0.0765, -0.0030, 0.0024, -0.0062, 0.0088),
        (day(2028, 3, 16), 0.0780, -0.0025, 0.0026, -0.0055, 0.0096),
    ]
    .iter()
    .map(|&(expiry, money, r25, b25, r10, b10)| {
        let convention = pair.delta_convention(today(), expiry).unwrap();
        DeltaSmile::new(
            expiry,
            convention,
            money,
            &[(0.25, r25, b25), (0.1, r10, b10)],
        )
    })
    .collect();
    let market = Market::new(today())
        .with_curve("EUR", flat(0.02))
        .with_curve("USD", flat(0.037))
        .with_underlying("EURUSD", Underlying::fx(pair, 1.17, "EUR", "USD").unwrap())
        .with_volatility("EURUSD", Volatility::by_delta(&smiles).unwrap())
        .unwrap();
    let fit = HestonCalibration::new().fit(&market, "EURUSD").unwrap();
    assert_eq!(fit.quotes().len(), 20);
    assert!(fit.error() < 0.0015, "{}", fit.error());
    for quote in fit.quotes() {
        let at = |m: &Market| m.volatility("EURUSD", quote.expiry, Some(quote.strike));
        assert!((at(&market).unwrap() - quote.quoted).abs() < 1e-15);
        assert!((at(fit.market()).unwrap() - quote.fitted).abs() < 1e-13);
    }
    let better = HestonCalibration::new().with_jumps();
    assert!(better.fit(&market, "EURUSD").unwrap().error() < fit.error());
}

/// The uncertainty is the spread of parameters that noisy quotes give, and errors are smallest
/// at the result.
#[test]
fn uncertainty_is_that_of_noisy_quotes() {
    let base = world(heston(), &[]);
    let noise = 1e-4;
    let mut state = 12345u64;
    let mut normal = || {
        // Twelve uniform numbers add up to one that is nearly normal.
        let mut sum = -6.0;
        for _ in 0..12 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            sum += (state >> 11) as f64 / 2f64.powi(53);
        }
        sum * noise
    };
    let start = HestonCalibration::new().with_start(heston()).unwrap();
    let exact = start.fit(&quoted(&base, || 0.0), "ACME").unwrap();
    let count = 400;
    let mut found = vec![];
    for _ in 0..count {
        let fit = start.fit(&quoted(&base, &mut normal), "ACME").unwrap();
        found.push(numbers(fit.model()));
    }
    let truth = numbers(heston());
    let product = |i: usize, j: usize| {
        let each = found.iter().map(|x| (x[i] - truth[i]) * (x[j] - truth[j]));
        each.sum::<f64>() / f64::from(count)
    };
    let (stated, related) = (exact.uncertainty(noise), exact.correlations());
    for i in 0..5 {
        let spread = product(i, i).sqrt();
        assert!(
            (stated[i] / spread - 1.0).abs() < 0.12,
            "{i}: {} {spread}",
            stated[i]
        );
        for (j, found) in related[i].iter().enumerate().take(i) {
            let expected = product(i, j) / (product(i, i) * product(j, j)).sqrt();
            assert!((found - expected).abs() < 0.12, "{i} {j}");
        }
    }

    // No better model is near.
    let market = quoted(&base, &mut normal);
    let fit = HestonCalibration::new().fit(&market, "ACME").unwrap();
    let error = |p: &[f64]| {
        let model = market.with_volatility("ACME", Volatility::heston(heston()).unwrap());
        let model = model.unwrap().with_volatility_quotes("ACME", p).unwrap();
        let one = |q: &FittedQuote| {
            (model.volatility("ACME", q.expiry, Some(q.strike)).unwrap() - q.quoted).powi(2)
        };
        fit.quotes().iter().map(one).sum::<f64>()
    };
    let best = numbers(fit.model());
    let least = error(&best);
    assert!(((least / fit.quotes().len() as f64).sqrt() / fit.error() - 1.0).abs() < 1e-9);
    for i in 0..5 {
        for by in [-1e-3, 1e-3] {
            let mut other = best.clone();
            other[i] *= 1.0 + by;
            assert!(error(&other) > least);
        }
    }
}

#[test]
fn limits_and_weights_count() {
    let market = quoted(&world(heston(), &[]), || 0.0);
    let fixed = HestonCalibration::new()
        .with_limits("mean_reversion", 3.0, 3.0)
        .unwrap();
    let fit = fixed.fit(&market, "ACME").unwrap();
    assert_eq!(fit.model().mean_reversion, 3.0);
    assert!(fit.error() > 1e-5 && fit.uncertainty(0.001)[1] == 0.0);
    assert!(fit.at_limits().iter().all(|x| !x));
    let narrow = HestonCalibration::new()
        .with_limits("Correlation", -0.4, 0.4)
        .unwrap();
    let fit = narrow.fit(&market, "ACME").unwrap();
    assert_eq!(fit.model().correlation, -0.4);
    assert_eq!(fit.at_limits(), [false, false, false, false, true]);
    assert_eq!(fit.labels()[4], "CORRELATION");

    // Quotes without weight do not count, however wrong they are.
    let mut first = true;
    let wrong = quoted(&world(heston(), &[]), || {
        if std::mem::take(&mut first) {
            0.05
        } else {
            0.0
        }
    });
    let calibration = HestonCalibration::new();
    let count = calibration.quotes(&wrong, "ACME").unwrap().len();
    let mut weights = vec![2.0; count];
    weights[0] = 0.0;
    let calibration = calibration.with_weights(FitWeights::Each(weights));
    let fit = calibration.fit(&wrong, "ACME").unwrap();
    close(fit.model(), heston(), 1e-6);
    assert_eq!((fit.quotes()[0].weight, fit.quotes()[1].weight), (0.0, 1.0));
    assert!(fit.quotes()[0].quoted - fit.quotes()[0].fitted > 0.049);
    assert!(fit.largest_error() < 1e-8);

    // Any volatility can be read at strikes of your choice.
    let chosen = HestonCalibration::new().with_strikes(&grid());
    let fit = chosen.fit(&world(heston(), &[]), "ACME").unwrap();
    close(fit.model(), heston(), 1e-6);
}

#[test]
fn unsuitable_requests_are_refused() {
    let market = quoted(&world(heston(), &[]), || 0.0);
    let refused = |c: &HestonCalibration, m: &Market| {
        let error = c.fit(m, "ACME").unwrap_err();
        assert!(matches!(error, Error::InvalidInput(_)), "{error}");
        error.to_string()
    };
    let plain = HestonCalibration::new();
    assert!(refused(&plain, &world(heston(), &[])).contains("no strikes"));
    let few = plain
        .clone()
        .with_strikes(&[(day(2026, 12, 18), vec![90.0, 100.0])]);
    assert!(refused(&few, &market).contains("2 quotes cannot determine 5"));
    let past = plain.clone().with_strikes(&[(today(), vec![100.0])]);
    assert!(refused(&past, &market).contains("after 2026-03-16"));
    for weights in [vec![1.0], vec![-1.0; 28], vec![0.0; 28], vec![f64::NAN; 28]] {
        refused(
            &plain.clone().with_weights(FitWeights::Each(weights)),
            &market,
        );
    }
    assert!(plain.clone().with_limits("speed", 0.0, 1.0).is_err());
    assert!(plain.clone().with_limits("correlation", 0.5, 0.1).is_err());
    assert!(plain.clone().with_limits("correlation", -1.5, 0.1).is_err());
    assert!(
        plain
            .clone()
            .with_limits("mean reversion", 0.0, 1.0)
            .is_err()
    );
    assert!(matches!(
        plain.fit(&market, "OTHER"),
        Err(Error::MissingVolatility(_))
    ));
}

/// The same bits on every platform and for any number of threads.
#[test]
fn values_never_change() {
    let mut state = 7u64;
    let market = quoted(&world(bates(), &[]), || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        1e-3 * ((state >> 11) as f64 / 2f64.powi(53) - 0.5)
    });
    let mut mixed = 0u64;
    for calibration in [
        HestonCalibration::new(),
        HestonCalibration::new().with_jumps(),
    ] {
        let fit = calibration.fit(&market, "ACME").unwrap();
        for x in numbers(fit.model())
            .into_iter()
            .chain(fit.uncertainty(0.001))
        {
            mixed = mixed.rotate_left(7) ^ x.to_bits();
        }
    }
    assert_eq!(mixed, 5_013_415_272_205_636_621);
}
