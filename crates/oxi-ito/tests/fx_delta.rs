// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/blackdeltacalculator.cpp
// Copyright (C) 2010 Dimitri Reiswich

//! Deltas of currency options, from QuantLib's own suite.
//!
//! Cases left out, with the reason:
//!
//! - Zero strikes and zero volatility in `testDeltaPriceConsistency`: refused here
//! - `testAtmCalcs`: `deltas_and_strikes_match_quantlib` compares the same numbers
//! - All of `blackvolsurfacedelta.cpp`: `surfaces_by_delta_match_quantlib` compares a
//!   surface that varies by expiry and delta, with the settings used here
#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::DeltaConvention::{self, *};
use oxi_ito::OptionKind::{self, Call, Put};
use oxi_ito::{Date, DayCount, DiscountCurve, EuropeanOption, Market, Underlying, Volatility};

fn market(spot: f64, quote: f64, base: f64, deviation: f64) -> (Market, Date) {
    let today = Date::new(2026, 3, 16).unwrap();
    let expiry = today.add_days(365).unwrap();
    let curve = |discount: f64| {
        let rate = -discount.ln();
        DiscountCurve::flat(today, rate, DayCount::Actual365Fixed).unwrap()
    };
    let underlying = Underlying::new(spot, "Q").unwrap();
    let market = Market::new(today)
        .with_curve("Q", curve(quote))
        .with_curve("B", curve(base))
        .with_underlying("X", underlying.with_dividend_curve("B"))
        .with_volatility("X", Volatility::flat(deviation).unwrap());
    (market.unwrap(), expiry)
}

#[test]
fn delta_values() {
    type Row = (OptionKind, DeltaConvention, [f64; 4], f64, f64);
    let euro = [1.421, 0.997306, 0.992266, 0.1180654];
    let yen = [122.121, 0.9695434, 0.9872347, 0.0887676];
    let other = [3.4582, 0.99979, 0.9250616, 0.3199034];
    let castagna = [103.0, 0.99482, 0.98508, 0.07247845];
    let rows: [Row; 14] = [
        (Call, Spot, euro, 1.608080, 0.15),
        (Call, SpotPremiumAdjusted, euro, 1.600545, 0.15),
        (Call, Forward, euro, 1.609029, 0.15),
        (Call, ForwardPremiumAdjusted, euro, 1.601550, 0.15),
        (Call, Spot, yen, 119.8031, 0.67),
        (Call, SpotPremiumAdjusted, yen, 117.7096, 0.67),
        (Call, Forward, yen, 120.0592, 0.67),
        (Call, ForwardPremiumAdjusted, yen, 118.0532, 0.67),
        (Put, Spot, other, 4.964924, -0.821),
        (Put, SpotPremiumAdjusted, other, 3.778327, -0.821),
        (Put, Forward, other, 4.51896, -0.821),
        (Put, ForwardPremiumAdjusted, other, 3.65728, -0.821),
        (Put, Spot, castagna, 97.47, -0.25),
        (Put, SpotPremiumAdjusted, castagna, 97.22, -0.25),
    ];
    for (kind, convention, [spot, quote, base, deviation], strike, delta) in rows {
        let (market, expiry) = market(spot, quote, base, deviation);
        let option = EuropeanOption::new("X", kind, strike, expiry).unwrap();
        let found = option.quoted_delta(&market, convention).unwrap();
        assert!((found - delta).abs() < 1e-3, "{found} is not {delta}");
        let found = market.strike_for_delta("X", kind, f64::abs(delta), expiry, convention);
        let found = found.unwrap();
        assert!((found - strike).abs() < 1e-2, "{found} is not {strike}");
    }
}

/// Premium-adjusted deltas are the others less the premium, and calls less puts
/// give a forward contract.
#[test]
fn prices_and_parity() {
    let rows = [
        (0.9123, 0.0231, 0.0, 0.25, 0.301),
        (0.9234, 0.0231, 0.0, 0.35, 0.111),
        (0.9783, 0.0231, 0.0, 0.45, 0.071),
        (1.0000, 0.0231, 0.0, 0.55, 0.082),
        (1.1230, 0.0231, 0.0, 0.65, 0.012),
        (1.2212, 0.0231, 0.0, 0.75, 0.129),
        (1.3212, 0.0231, 0.0, 0.85, 0.034),
        (1.3923, 0.0131, 0.2344, 0.95, 0.001),
        (1.3455, 0.0, 0.0, 1.0, 0.127),
    ];
    let spot = 1.2212;
    let close = |a: f64, b: f64| assert!((a - b).abs() < 1e-10, "{a} is not {b}");
    for (strike, quote_rate, base_rate, years, volatility) in rows {
        let (quote, base): (f64, f64) = (-quote_rate * years, -base_rate * years);
        let (quote, base) = (quote.exp(), base.exp());
        let (market, expiry) = market(spot, quote, base, volatility * f64::sqrt(years));
        let sides = [Call, Put].map(|kind| {
            let option = EuropeanOption::new("X", kind, strike, expiry).unwrap();
            let value = option.price(&market).unwrap();
            let deltas = [Spot, Forward, SpotPremiumAdjusted, ForwardPremiumAdjusted];
            let deltas = deltas.map(|c| option.quoted_delta(&market, c).unwrap());
            close(deltas[0], value.delta);
            close(deltas[1], value.delta / base);
            close(deltas[2], value.delta - value.npv / spot);
            close(deltas[3], deltas[2] / base);
            deltas
        });
        let moneyness = strike * quote / (spot * base);
        for (i, parity) in [base, 1.0, base * moneyness, moneyness]
            .into_iter()
            .enumerate()
        {
            close(sides[0][i] - sides[1][i], parity);
        }
    }
}
