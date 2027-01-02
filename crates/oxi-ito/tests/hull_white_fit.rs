// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/shortratemodels.cpp
// Copyright (C) 2007 Marco Bianchetti
// Copyright (C) 2007 Giorgio Facchinetti
// Copyright (C) 2006 Chiara Fornarola
// Copyright (C) 2005 StatPro Italia srl
// Copyright (C) 2013 Peter Caspers

//! Hull-White models fitted to swaptions and caps.
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::{
    CapFloor, CapletVolatility, Date, DayCount, DiscountCurve, FitWeights, HullWhite,
    HullWhiteCalibration, Market, OvernightIndex::Estr, RateLimits, RateOption, Swaption,
    SwaptionVolatility, Tenor, TermIndex::Euribor6M, TermSwap, VolatilityKind,
};

fn day(text: &str) -> Date {
    text.parse().unwrap()
}

fn tenor(text: &str) -> Tenor {
    text.parse().unwrap()
}

/// The swaptions of QuantLib's tests, and a market with their volatilities. Swaps start
/// `delayed` by the usual two days, or on expiry.
fn quantlib(delayed: bool) -> (Vec<Swaption>, Market) {
    let (today, settlement) = (day("2002-02-15"), day("2002-02-19"));
    let curve = DiscountCurve::flat(settlement, 0.04875825, DayCount::Actual365Fixed).unwrap();
    let curves = Market::new(settlement).with_curve("EURIBOR-6M", curve);
    let mut options = Vec::new();
    let mut quotes = Vec::new();
    for (expiry, length, volatility) in [
        ("1Y", "5Y", 0.1148),
        ("2Y", "4Y", 0.1108),
        ("3Y", "3Y", 0.1070),
        ("4Y", "2Y", 0.1021),
        ("5Y", "1Y", 0.1000),
    ] {
        let (date, start) = Swaption::dates(Euribor6M, settlement, tenor(expiry)).unwrap();
        let start = if delayed { start } else { date };
        let swap = TermSwap::starting(Euribor6M, start, tenor(length)).unwrap();
        options.push(Swaption::new(swap, date).unwrap());
        // QuantLib counts the time of these volatilities from `today`, and that of the model from
        // the start of the curve.
        let days = |from: Date| f64::from(date.unix_days() - from.unix_days());
        let volatility = volatility * (days(today) / days(settlement)).sqrt();
        quotes.push((date.into(), vec![(tenor(length), volatility)]));
    }
    let volatility = SwaptionVolatility::at_the_money(&quotes).unwrap();
    let volatility = volatility.with_kind(VolatilityKind::Lognormal { shift: 0.0 });
    let market = curves
        .with_swaption_volatility(Euribor6M, volatility.unwrap())
        .unwrap();
    let money = |o: Swaption| o.at_the_money(&market).unwrap();
    (options.into_iter().map(money).collect(), market)
}

/// Weights with which errors of volatilities count as relative errors of prices do in QuantLib.
fn relative(options: &[Swaption], market: &Market) -> FitWeights {
    let one = |o: &Swaption| {
        let value = o.price(market).unwrap();
        (value.vega / value.npv).powi(2)
    };
    FitWeights::Each(options.iter().map(one).collect())
}

/// `testCachedHullWhite` and `testCachedHullWhite2`.
///
/// QuantLib allows an error of 1.3e-5. Its engine takes the floating side for a loan that ends with
/// each coupon, but the rate of one coupon here is for a loan that ends a day after it. That makes
/// the first swaption 0.002% dearer, and these quotes say so little about the reversion that it
/// moves by 0.00012.
#[test]
fn quantlib_cached() {
    for (delayed, reversion, volatility) in [
        (true, 0.0463679, 0.00579831),
        (false, 0.0481608, 0.00582493),
    ] {
        let (options, market) = quantlib(delayed);
        let weights = relative(&options, &market);
        let fit = HullWhiteCalibration::new(options).with_weights(weights);
        let fit = fit.fit(&market).unwrap();
        assert!(fit.has_converged());
        let found = (fit.model().reversion(), fit.model().volatilities()[0]);
        assert!((found.0 - reversion).abs() < 1.3e-4, "{found:?}");
        assert!((found.1 - volatility).abs() < 1.3e-5, "{found:?}");
    }
}

/// `testCachedHullWhiteFixedReversion`.
#[test]
fn quantlib_cached_fixed_reversion() {
    let (options, market) = quantlib(true);
    let weights = relative(&options, &market);
    let fit = HullWhiteCalibration::new(options).with_weights(weights);
    let fit = fit.with_reversion(0.05).unwrap().fit(&market).unwrap();
    assert_eq!(fit.model().reversion(), 0.05);
    assert!((fit.model().volatilities()[0] - 0.00585835).abs() < 1.3e-5);
    assert_eq!(fit.uncertainty(1e-4)[0], 0.0);
    assert_eq!(fit.at_limits(), [false, false]);
}

fn curves() -> Market {
    Market::new(day("2026-03-16"))
        .with_ois_curve(Estr, &[("1Y", 0.0201), ("5Y", 0.0232), ("30Y", 0.0270)])
        .unwrap()
}

/// Swaptions of these expiries and lengths, and a market with the volatilities of a model.
fn made(model: &HullWhite, places: &[(&str, &str)]) -> (Vec<Swaption>, Market) {
    let market = curves();
    let mut options = Vec::new();
    let mut quotes: Vec<(_, Vec<_>)> = Vec::new();
    for &(expiry, length) in places {
        let (expiry, length) = (tenor(expiry), tenor(length));
        let option = Swaption::from_tenors(Estr, market.as_of(), expiry, length).unwrap();
        let option = option.at_the_money(&market).unwrap();
        let npv = model.price(&option, &market).unwrap().npv;
        let volatility = option.implied_volatility(&market, npv, VolatilityKind::Normal);
        let quote = (length, volatility.unwrap());
        let expiry = expiry.into();
        match quotes.iter_mut().find(|q| q.0 == expiry) {
            Some(row) => row.1.push(quote),
            None => quotes.push((expiry, vec![quote])),
        }
        options.push(option);
    }
    let volatility = SwaptionVolatility::at_the_money(&quotes).unwrap();
    let market = market.with_swaption_volatility(Estr, volatility).unwrap();
    (options, market)
}

fn stepped(reversion: f64) -> HullWhite {
    let volatilities = [
        (day("2027-03-16"), 0.0092),
        (day("2029-03-16"), 0.0078),
        (day("2031-03-17"), 0.0085),
        (day("2034-03-16"), 0.0071),
    ];
    HullWhite::by_date(reversion, &volatilities).unwrap()
}

fn same(found: &HullWhite, expected: &HullWhite, tolerance: f64) {
    assert_eq!(found.changes(), expected.changes());
    let gap = (found.reversion() - expected.reversion()).abs();
    assert!(gap < tolerance, "{found:?} is not {expected:?}");
    for (a, b) in found.volatilities().iter().zip(expected.volatilities()) {
        assert!((a - b).abs() < tolerance, "{found:?} is not {expected:?}");
    }
}

#[test]
fn finds_the_model_that_made_the_quotes() {
    let places = [
        ("1Y", "2Y"),
        ("1Y", "10Y"),
        ("5Y", "5Y"),
        ("8Y", "1Y"),
        ("8Y", "15Y"),
    ];
    for reversion in [-0.03, 0.0, 0.05, 0.4] {
        let model = HullWhite::new(reversion, 0.0085).unwrap();
        let (options, market) = made(&model, &places);
        for weights in [FitWeights::Equal, FitWeights::Vega] {
            let fit = HullWhiteCalibration::new(options.clone()).with_weights(weights);
            let fit = fit.fit(&market).unwrap();
            same(fit.model(), &model, 1e-8);
            assert!(fit.has_converged() && fit.largest_error() < 1e-10);
            assert!(fit.error() <= fit.largest_error() + 1e-10);
            assert_eq!(fit.labels(), ["Reversion", "Volatility"]);
        }
    }
}

#[test]
fn finds_volatilities_by_expiry() {
    let places = [("1Y", "9Y"), ("3Y", "7Y"), ("5Y", "5Y"), ("8Y", "2Y")];
    let model = stepped(0.03);
    let (options, market) = made(&model, &places);
    let fit = HullWhiteCalibration::new(options.clone())
        .with_reversion(0.03)
        .unwrap()
        .with_volatility_by_expiry()
        .fit(&market)
        .unwrap();
    same(fit.model(), &model, 1e-9);
    assert_eq!(fit.labels()[1], "2027-03-16");
    for (option, quote) in options.iter().zip(fit.quotes()) {
        assert_eq!(quote.expiry, option.expiry());
        let npv = option.price(&market).unwrap().npv;
        let found = fit.model().price(option, &market).unwrap().npv;
        assert!((found - npv).abs() < 1e-11, "{found} is not {npv}");
    }
    // With more options than expiries, the reversion follows too.
    let more = [&[("1Y", "1Y")], &places[..], &[("8Y", "20Y")]].concat();
    let (options, market) = made(&model, &more);
    let fit = HullWhiteCalibration::new(options.clone()).with_volatility_by_expiry();
    same(fit.fit(&market).unwrap().model(), &model, 1e-8);
    // Dates can be chosen, and those after the last expiry don't matter.
    let dates = [model.changes(), &[day("2034-03-16"), day("2050-01-03")]].concat();
    let fit = HullWhiteCalibration::new(options).with_volatility_by_date(&dates);
    same(fit.fit(&market).unwrap().model(), &model, 1e-8);
    // One date makes two volatilities.
    let fit = fit
        .with_volatility_by_date(&dates[..1])
        .fit(&market)
        .unwrap();
    assert_eq!(fit.model().changes(), &dates[..1]);
    assert_eq!(fit.model().volatilities().len(), 2);
}

#[test]
fn fits_caps_and_swaptions_together() {
    let market = curves()
        .with_caplet_volatility(Estr, CapletVolatility::flat(0.0085).unwrap())
        .unwrap()
        .with_swaption_volatility(Estr, SwaptionVolatility::flat(0.0080).unwrap())
        .unwrap();
    let mut options: Vec<RateOption> = Vec::new();
    for length in ["1Y", "2Y", "5Y", "10Y"] {
        let limits = RateLimits::Cap(0.024);
        let cap = CapFloor::starting(Estr, day("2026-03-18"), tenor(length), limits).unwrap();
        options.push(cap.into());
    }
    for (expiry, length) in [("2Y", "5Y"), ("5Y", "5Y")] {
        let option = Swaption::from_tenors(Estr, market.as_of(), tenor(expiry), tenor(length));
        options.push(option.unwrap().at_the_money(&market).unwrap().into());
    }
    let calibration = HullWhiteCalibration::new(options);
    let fit = calibration.fit(&market).unwrap();
    assert!(fit.has_converged());
    assert!(fit.largest_error() < 6e-4, "{fit:?}");
    // What the errors are, and that no model nearby is better.
    let squares = |model: &HullWhite| -> f64 {
        let one = |option: &RateOption| {
            let (npv, value) = match option {
                RateOption::Swaption(o) => {
                    let value = o.price(&market).unwrap();
                    (
                        model.price(o, &market).unwrap().npv,
                        (value.npv, value.vega),
                    )
                }
                RateOption::CapFloor(c) => {
                    let value = c.price(&market).unwrap();
                    (
                        model.price(c, &market).unwrap().npv,
                        (value.npv, value.vega),
                    )
                }
                _ => unreachable!(),
            };
            ((npv - value.0) / value.1).powi(2)
        };
        calibration.options().iter().map(one).sum::<f64>()
    };
    let best = squares(fit.model());
    assert!((fit.error() - (best / 6.0).sqrt()).abs() < 1e-12);
    let (a, v) = (fit.model().reversion(), fit.model().volatilities()[0]);
    for (da, dv) in [(1e-3, 0.0), (-1e-3, 0.0), (0.0, 1e-5), (0.0, -1e-5)] {
        assert!(squares(&HullWhite::new(a + da, v + dv).unwrap()) > best);
    }
}

#[test]
fn says_how_sure_it_is() {
    // Moves every quote by a small amount, and compares the parameters with the matrix that
    // gives the uncertainty.
    let places = [("1Y", "5Y"), ("3Y", "3Y"), ("5Y", "10Y")];
    let (options, market) = made(&HullWhite::new(0.04, 0.008).unwrap(), &places);
    let calibration = HullWhiteCalibration::new(options);
    let noise = 1e-6;
    let base: Vec<f64> = {
        let surface = market.swaption_volatility_surface(Estr).unwrap();
        surface.quotes().iter().map(|q| q.1).collect()
    };
    let fitted = |i: usize, by: f64| {
        let mut quotes = base.clone();
        quotes[i] += by;
        let market = market
            .with_swaption_volatility_quotes(Estr, &quotes)
            .unwrap();
        let fit = calibration.fit(&market).unwrap();
        [fit.model().reversion(), fit.model().volatilities()[0]]
    };
    let mut sums = [0.0; 2];
    for i in 0..3 {
        let (up, down) = (fitted(i, noise), fitted(i, -noise));
        for (sum, (u, d)) in sums.iter_mut().zip(up.iter().zip(down)) {
            *sum += (0.5 * (u - d)).powi(2);
        }
    }
    let found = calibration.fit(&market).unwrap().uncertainty(noise);
    for (a, b) in found.iter().zip(sums) {
        assert!((a / b.sqrt() - 1.0).abs() < 1e-3, "{found:?} {sums:?}");
    }
}

#[test]
fn limits_hold_and_mistakes_are_reported() {
    let places = [("1Y", "5Y"), ("3Y", "3Y"), ("5Y", "10Y")];
    let (options, market) = made(&HullWhite::new(0.3, 0.008).unwrap(), &places);
    let calibration = HullWhiteCalibration::new(options.clone());
    let fit = calibration.clone().with_limits(0.0, 0.1).unwrap();
    let fit = fit.fit(&market).unwrap();
    assert_eq!(fit.model().reversion(), 0.1);
    assert_eq!(fit.at_limits(), [true, false]);
    assert_eq!(fit.uncertainty(1e-4)[0], 0.0);

    let text = |c: HullWhiteCalibration, market: &Market| c.fit(market).unwrap_err().to_string();
    let found = text(calibration.clone().with_volatility_by_expiry(), &market);
    assert!(
        found.contains("3 options cannot determine 4 parameters"),
        "{found}"
    );
    let none: [Swaption; 0] = [];
    assert!(text(HullWhiteCalibration::new(none), &market).contains("needs options"));
    let wrong = calibration
        .clone()
        .with_weights(FitWeights::Each(vec![1.0]));
    assert!(text(wrong, &market).contains("3 weights"));
    let early = calibration
        .clone()
        .with_volatility_by_date(&[market.as_of()]);
    assert!(text(early, &market).contains("can only change after"));
    assert!(text(calibration.clone(), &curves()).contains("volatility"));
    let old = Swaption::from_tenors(Estr, day("2024-03-15"), tenor("1Y"), tenor("5Y")).unwrap();
    let found = text(HullWhiteCalibration::new([old]), &market);
    assert!(found.contains("option 0"), "{found}");
    assert!(calibration.clone().with_limits(0.2, 0.1).is_err());
    assert!(calibration.with_reversion(f64::NAN).is_err());
}
