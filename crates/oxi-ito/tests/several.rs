// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: test-suite/basketoption.cpp
// Copyright (C) 2003, 2004, 2005, 2008 StatPro Italia srl
// Copyright (C) 2004 Ferdinando Ametrano
// Copyright (C) 2004 Neil Firth
// Copyright (C) 2026 Yassine Idyiahia
// Other cases read their expected values from fixtures/several_underlyings.json.

//! Options on several underlyings.
//!
//! Cases of QuantLib's suite left out, with the reason:
//!
//! - `testBarraquandThreeValues`, `testTavellaValues`, `testOneDAmericanValues`,
//!   `testOddSamples`, `testFdmAmericanBasketOptions`, `testAccurateAmericanBasketOptions`:
//!   American options on several underlyings come with Monte Carlo in the next milestone
//! - `testLocalVolatilitySpreadOption`, `test2DPDEGreeks`, `testPDEvsApproximations`,
//!   `testNdimPDEvs2dimPDE`, `testNdimPDEinDifferentDims`: no finite differences in several
//!   dimensions
//! - `testOperatorSplittingSpreadEngine`, `testStrangSplittingSpreadEngineVsMathematica`,
//!   `testNoDivByZeroOperatorSplitting`, `testDengLiZhouVsPDE`,
//!   `testDengLiZhouWithNegativeStrike`, `testPearsonSpreadEngine`, `testGaussianCopula...`:
//!   methods not covered
//! - `testRootOfSumExponentials`, `testSingleFactorBsmBasketEngine`: parts of QuantLib's
//!   implementation that have no public counterpart
#![allow(clippy::unwrap_used)]

use oxi_ito::OptionKind::{Call, Put};
use oxi_ito::{
    BasketOption, BasketValue, Date, DayCount, DiscountCurve, Error, EuropeanOption, Instrument,
    Market, OptionKind, OvernightIndex, RainbowOption, SpreadEngine, SpreadOption, Underlying,
    Volatility, price_many,
};
use serde_json::Value;

fn d(text: &str) -> Date {
    text.parse().unwrap()
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap()
}

fn nums(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().map(num).collect()
}

fn fixture() -> Value {
    let text = include_str!("../../../fixtures/several_underlyings.json");
    let file: Value = serde_json::from_str(text).unwrap();
    file["data"].clone()
}

const NAMES: [&str; 11] = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K"];

/// Shares with flat volatilities. Correlations are listed row by row above the diagonal.
struct Shares<'a> {
    today: Date,
    day_count: DayCount,
    rate: f64,
    spots: &'a [f64],
    yields: &'a [f64],
    volatilities: &'a [f64],
    correlations: &'a [f64],
}

impl Shares<'_> {
    fn market(&self) -> Market {
        let curve = DiscountCurve::flat(self.today, self.rate, self.day_count).unwrap();
        let mut market = Market::new(self.today).with_curve("r", curve);
        for (i, &spot) in self.spots.iter().enumerate() {
            let share = Underlying::new(spot, "r").unwrap();
            let volatility = Volatility::flat(self.volatilities[i]).unwrap();
            let paid = DiscountCurve::flat(self.today, self.yields[i], self.day_count).unwrap();
            let paid_name = format!("q{i}");
            market = market
                .with_curve(&paid_name, paid)
                .with_underlying(NAMES[i], share.with_dividend_curve(&paid_name))
                .with_volatility(NAMES[i], volatility.with_day_count(self.day_count).unwrap())
                .unwrap();
        }
        let n = self.spots.len();
        let pairs = (0..n).flat_map(|i| (i + 1..n).map(move |j| (NAMES[i], NAMES[j])));
        let pairs = pairs.zip(self.correlations);
        let all: Vec<_> = pairs.map(|((a, b), &value)| (a, b, value)).collect();
        market.with_correlations(&all).unwrap()
    }
}

fn weighted(weights: &[f64]) -> Vec<(&'static str, f64)> {
    NAMES.into_iter().zip(weights.iter().copied()).collect()
}

fn assert_near(a: f64, b: f64, limit: f64, what: &str) {
    assert!((a - b).abs() <= limit, "{what}: {a} is not {b}");
}

enum Two {
    Min,
    Max,
    Spread,
}
use Two::{Max, Min, Spread};

/// Kind of option, call or put, then strike, spot prices, dividend yields, rate, years,
/// volatilities, correlation, value and tolerance.
#[rustfmt::skip]
const EURO_TWO: &[(Two, OptionKind, [f64; 12])] = &[
    (Min, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.9, 10.898, 0.001]),
    (Min, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.7, 8.483, 0.001]),
    (Min, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.5, 6.844, 0.001]),
    (Min, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.3, 5.531, 0.001]),
    (Min, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.1, 4.413, 0.001]),
    (Min, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.5, 0.7, 0.0, 4.981, 0.001]),
    (Min, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.5, 0.3, 0.0, 4.159, 0.001]),
    (Min, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.5, 0.1, 0.0, 2.597, 0.001]),
    (Min, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.5, 0.1, 0.5, 4.03, 0.001]),
    (Max, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.9, 17.565, 0.001]),
    (Max, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.7, 19.98, 0.001]),
    (Max, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.5, 21.619, 0.001]),
    (Max, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.3, 22.932, 0.001]),
    (Max, Call, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.1, 24.049, 0.0011]),
    (Max, Call, [100.0, 80.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.3, 16.508, 0.001]),
    (Max, Call, [100.0, 80.0, 80.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.3, 8.049, 0.001]),
    (Max, Call, [100.0, 80.0, 120.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.3, 30.141, 0.001]),
    (Max, Call, [100.0, 120.0, 120.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.3, 42.889, 0.001]),
    (Min, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.9, 11.369, 0.001]),
    (Min, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.7, 12.856, 0.001]),
    (Min, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.5, 13.89, 0.001]),
    (Min, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.3, 14.741, 0.001]),
    (Min, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.1, 15.485, 0.001]),
    (Min, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 0.5, 0.3, 0.3, 0.1, 11.893, 0.001]),
    (Min, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 0.25, 0.3, 0.3, 0.1, 8.881, 0.001]),
    (Min, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 2.0, 0.3, 0.3, 0.1, 19.268, 0.001]),
    (Max, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.9, 7.339, 0.001]),
    (Max, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.7, 5.853, 0.001]),
    (Max, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.5, 4.818, 0.001]),
    (Max, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.3, 3.967, 0.0011]),
    (Max, Put, [100.0, 100.0, 100.0, 0.0, 0.0, 0.05, 1.0, 0.3, 0.3, 0.1, 3.223, 0.001]),
    (Min, Call, [98.0, 100.0, 105.0, 0.0, 0.0, 0.05, 0.5, 0.11, 0.16, 0.63, 4.8177, 0.0001]),
    (Max, Call, [98.0, 100.0, 105.0, 0.0, 0.0, 0.05, 0.5, 0.11, 0.16, 0.63, 11.6323, 0.0001]),
    (Min, Put, [98.0, 100.0, 105.0, 0.0, 0.0, 0.05, 0.5, 0.11, 0.16, 0.63, 2.0376, 0.0001]),
    (Max, Put, [98.0, 100.0, 105.0, 0.0, 0.0, 0.05, 0.5, 0.11, 0.16, 0.63, 0.5731, 0.0001]),
    (Min, Call, [98.0, 100.0, 105.0, 0.06, 0.09, 0.05, 0.5, 0.11, 0.16, 0.63, 2.934, 0.0001]),
    (Min, Put, [98.0, 100.0, 105.0, 0.06, 0.09, 0.05, 0.5, 0.11, 0.16, 0.63, 3.5224, 0.0001]),
    (Max, Call, [98.0, 100.0, 105.0, 0.06, 0.09, 0.05, 0.5, 0.11, 0.16, 0.63, 8.0701, 0.0001]),
    (Max, Put, [98.0, 100.0, 105.0, 0.06, 0.09, 0.05, 0.5, 0.11, 0.16, 0.63, 1.2181, 0.0001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.1, 0.2, 0.2, -0.5, 4.753, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.1, 0.2, 0.2, 0.0, 3.797, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.1, 0.2, 0.2, 0.5, 2.5537, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.1, 0.25, 0.2, -0.5, 5.4275, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.1, 0.25, 0.2, 0.0, 4.3712, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.1, 0.25, 0.2, 0.5, 3.0086, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.1, 0.2, 0.25, -0.5, 5.4061, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.1, 0.2, 0.25, 0.0, 4.3451, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.1, 0.2, 0.25, 0.5, 2.9723, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.5, 0.2, 0.2, -0.5, 10.7517, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.5, 0.2, 0.2, 0.0, 8.702, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.5, 0.2, 0.2, 0.5, 6.0257, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.5, 0.25, 0.2, -0.5, 12.1941, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.5, 0.25, 0.2, 0.0, 9.934, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.5, 0.25, 0.2, 0.5, 7.0067, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.5, 0.2, 0.25, -0.5, 12.1483, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.5, 0.2, 0.25, 0.0, 9.878, 0.001]),
    (Spread, Call, [3.0, 122.0, 120.0, 0.0, 0.0, 0.1, 0.5, 0.2, 0.25, 0.5, 6.9284, 0.001]),
];

#[test]
fn euro_two_values() {
    for (what, kind, x) in EURO_TWO {
        let [strike, s1, s2, q1, q2, r, t, v1, v2, rho, expected, limit] = *x;
        let today = d("2026-03-16");
        let futures = matches!(what, Spread);
        let market = Shares {
            today,
            day_count: DayCount::Actual360,
            rate: r,
            spots: &[s1, s2],
            // The prices of futures have no drift.
            yields: &if futures { [r, r] } else { [q1, q2] },
            volatilities: &[v1, v2],
            correlations: &[rho],
        }
        .market();
        let expiry = today.add_days((t * 360.0_f64).round() as i32).unwrap();
        let npv = match what {
            Min => RainbowOption::worst_of("A", "B", *kind, strike, expiry)
                .unwrap()
                .npv(&market),
            Max => RainbowOption::best_of("A", "B", *kind, strike, expiry)
                .unwrap()
                .npv(&market),
            Spread => SpreadOption::new("A", "B", *kind, strike, expiry)
                .unwrap()
                .with_engine(SpreadEngine::Kirk)
                .npv(&market),
        };
        assert_near(npv.unwrap(), expected, limit, &format!("{x:?}"));
    }
}

#[test]
fn bjerksund_stensland_spread_engine() {
    let market = Shares {
        today: d("2024-03-01"),
        day_count: DayCount::Actual365Fixed,
        rate: 0.05,
        spots: &[100.0, 110.0],
        yields: &[0.05, 0.05],
        volatilities: &[0.25, 0.35],
        correlations: &[0.75],
    }
    .market();
    let expiry = d("2025-03-01");
    let npv = |kind| {
        let option = SpreadOption::new("A", "B", kind, 5.0, expiry).unwrap();
        let option = option.with_engine(SpreadEngine::BjerksundStensland);
        option.npv(&market).unwrap()
    };
    assert_near(npv(Put), 17.850835947276213, 1e-13, "put");
    let discount = market.curve("r").unwrap().discount(expiry).unwrap();
    assert_near((npv(Call) - npv(Put)) / discount, -15.0, 1e-13, "parity");
}

#[test]
fn golden_choi_basket_engine_example() {
    let market = Shares {
        today: d("2024-09-26"),
        day_count: DayCount::Actual365Fixed,
        rate: 0.05,
        spots: &[100.0, 50.0, 75.0, 25.0],
        yields: &[0.075, 0.035, 0.08, 0.02],
        volatilities: &[0.45, 0.4, 0.35, 0.2],
        correlations: &[0.2, 0.3, 0.0, -0.3, 0.1, 0.7],
    }
    .market();
    for (kind, expected) in [(Put, 15.92008513388834), (Call, 22.36122704630282)] {
        let weights = weighted(&[1.0, -2.0, -1.0, 4.0]);
        let option = BasketOption::new(&weights, kind, 20.0, d("2026-03-26")).unwrap();
        let value = option.price(&market).unwrap();
        assert_near(value.npv, expected, 2e-5, "npv");
        for risk in &value.underlyings {
            let spot = market.underlying(&risk.name).unwrap().spot();
            let at = |x: f64| {
                let market = market.with_spot(&risk.name, spot * x).unwrap();
                option.npv(&market).unwrap()
            };
            let slope = (at(1.001) - at(0.999)) / (0.002 * spot);
            assert_near(risk.delta, slope, 1e-4, &risk.name);
        }
    }
}

struct Bench<'a> {
    spots: &'a [f64],
    volatilities: &'a [f64],
    yields: &'a [f64],
    rate: f64,
    correlations: &'a [f64],
    weights: &'a [f64],
    years: &'a [f64],
    strikes: &'a [f64],
    kind: OptionKind,
    npvs: &'a [f64],
}

/// Values from the literature, collected in QuantLib's test. Sources there: Dempster and
/// Hong (2002), Hurd and Zhou (2010), Choi (2018), Lo (2016), Krekel et al. (2004), Caldana
/// et al. (2016), Milevsky and Posner (1998), Zhou and Wang (2008), Deng, Li and Zhou (2008).
#[test]
fn spread_and_basket_benchmarks() {
    #[rustfmt::skip]
    let benches = [
        Bench { spots: &[100.0, 96.0], volatilities: &[0.2, 0.1], yields: &[0.05, 0.05], rate: 0.1, correlations: &[0.5], weights: &[1.0, -1.0], years: &[1.0], strikes: &[0.4, 0.8, 1.2, 1.6, 2.0, 2.4, 2.8, 3.2, 3.6, 4.0], kind: Put, npvs: &[4.86947800209291, 5.033945997085957, 5.201706979594268, 5.37275466121791, 5.547081033918743, 5.724676404140546, 5.905529429073141, 6.08962715491645, 6.276955056999568, 6.467497081609649] },
        Bench { spots: &[100.0, 96.0], volatilities: &[0.2, 0.1], yields: &[0.05, 0.05], rate: 0.1, correlations: &[0.5], weights: &[1.0, -1.0], years: &[1.0], strikes: &[0.4, 0.8, 1.2, 1.6, 2.0, 2.4, 2.8, 3.2, 3.6, 4.0], kind: Call, npvs: &[8.312460732881519, 8.114993760660171, 7.920819775954081, 7.729932490363331, 7.542323895849758, 7.35798429885716, 7.176902356575362, 6.999065115204262, 6.824458050072985, 6.653065107468672] },
        Bench { spots: &[200.0, 100.0], volatilities: &[0.15, 0.3], yields: &[0.0, 0.0], rate: 0.0, correlations: &[-0.9], weights: &[1.0, -1.0], years: &[1.0], strikes: &[100.0], kind: Call, npvs: &[23.139867377785862] },
        Bench { spots: &[200.0, 100.0], volatilities: &[0.15, 0.3], yields: &[0.0, 0.0], rate: 0.0, correlations: &[-0.7], weights: &[1.0, -1.0], years: &[1.0], strikes: &[100.0], kind: Call, npvs: &[21.90779891700033] },
        Bench { spots: &[200.0, 100.0], volatilities: &[0.15, 0.3], yields: &[0.0, 0.0], rate: 0.0, correlations: &[-0.5], weights: &[1.0, -1.0], years: &[1.0], strikes: &[100.0], kind: Call, npvs: &[20.59827053177864] },
        Bench { spots: &[200.0, 100.0], volatilities: &[0.15, 0.3], yields: &[0.0, 0.0], rate: 0.0, correlations: &[-0.3], weights: &[1.0, -1.0], years: &[1.0], strikes: &[100.0], kind: Call, npvs: &[19.195420136494047] },
        Bench { spots: &[200.0, 100.0], volatilities: &[0.15, 0.3], yields: &[0.0, 0.0], rate: 0.0, correlations: &[-0.1], weights: &[1.0, -1.0], years: &[1.0], strikes: &[100.0], kind: Call, npvs: &[17.677024859614296] },
        Bench { spots: &[200.0, 100.0], volatilities: &[0.15, 0.3], yields: &[0.0, 0.0], rate: 0.0, correlations: &[0.1], weights: &[1.0, -1.0], years: &[1.0], strikes: &[100.0], kind: Call, npvs: &[16.01021904457292] },
        Bench { spots: &[200.0, 100.0], volatilities: &[0.15, 0.3], yields: &[0.0, 0.0], rate: 0.0, correlations: &[0.3], weights: &[1.0, -1.0], years: &[1.0], strikes: &[100.0], kind: Call, npvs: &[14.14258694614277] },
        Bench { spots: &[200.0, 100.0], volatilities: &[0.15, 0.3], yields: &[0.0, 0.0], rate: 0.0, correlations: &[0.5], weights: &[1.0, -1.0], years: &[1.0], strikes: &[100.0], kind: Call, npvs: &[11.980491829393817] },
        Bench { spots: &[200.0, 100.0], volatilities: &[0.15, 0.3], yields: &[0.0, 0.0], rate: 0.0, correlations: &[0.7], weights: &[1.0, -1.0], years: &[1.0], strikes: &[100.0], kind: Call, npvs: &[9.320943922175662] },
        Bench { spots: &[200.0, 100.0], volatilities: &[0.15, 0.3], yields: &[0.0, 0.0], rate: 0.0, correlations: &[0.9], weights: &[1.0, -1.0], years: &[1.0], strikes: &[100.0], kind: Call, npvs: &[5.4792720278567595] },
        Bench { spots: &[110.0, 90.0], volatilities: &[0.3, 0.2], yields: &[0.0, 0.0], rate: 0.05, correlations: &[0.6], weights: &[1.0, -1.0], years: &[1.0, 2.0, 3.0, 4.0, 5.0], strikes: &[10.0, 20.0, 60.0], kind: Call, npvs: &[16.104947656550966, 10.976611551640604, 1.8312336341531321, 20.22289325529548, 15.692747722844292, 5.415643496075758, 23.4547216033492, 19.337564588688135, 8.937141844297896, 26.193880539368536, 22.411087651798425, 12.220543305395237, 28.605219120254613, 25.109344351667, 15.267098855178373] },
        Bench { spots: &[110.0, 90.0], volatilities: &[0.3, 0.2], yields: &[0.03, 0.02], rate: 0.05, correlations: &[0.9], weights: &[1.0, -1.0], years: &[1.0], strikes: &[20.0], kind: Put, npvs: &[7.40655995328727] },
        Bench { spots: &[110.0, 90.0], volatilities: &[0.3, 0.2], yields: &[0.03, 0.02], rate: 0.05, correlations: &[0.7], weights: &[1.0, -1.0], years: &[1.0], strikes: &[20.0], kind: Put, npvs: &[9.579656658289796] },
        Bench { spots: &[110.0, 90.0], volatilities: &[0.3, 0.2], yields: &[0.03, 0.02], rate: 0.05, correlations: &[0.5], weights: &[1.0, -1.0], years: &[1.0], strikes: &[20.0], kind: Put, npvs: &[11.32575332252834] },
        Bench { spots: &[110.0, 90.0], volatilities: &[0.3, 0.2], yields: &[0.03, 0.02], rate: 0.05, correlations: &[0.3], weights: &[1.0, -1.0], years: &[1.0], strikes: &[20.0], kind: Put, npvs: &[12.825350463493583] },
        Bench { spots: &[110.0, 90.0], volatilities: &[0.3, 0.2], yields: &[0.03, 0.02], rate: 0.05, correlations: &[0.1], weights: &[1.0, -1.0], years: &[1.0], strikes: &[20.0], kind: Put, npvs: &[14.158825720959758] },
        Bench { spots: &[110.0, 90.0], volatilities: &[0.3, 0.2], yields: &[0.03, 0.02], rate: 0.05, correlations: &[-0.1], weights: &[1.0, -1.0], years: &[1.0], strikes: &[20.0], kind: Put, npvs: &[15.370365313110407] },
        Bench { spots: &[110.0, 90.0], volatilities: &[0.3, 0.2], yields: &[0.03, 0.02], rate: 0.05, correlations: &[-0.3], weights: &[1.0, -1.0], years: &[1.0], strikes: &[20.0], kind: Put, npvs: &[16.487373131514047] },
        Bench { spots: &[110.0, 90.0], volatilities: &[0.3, 0.2], yields: &[0.03, 0.02], rate: 0.05, correlations: &[-0.5], weights: &[1.0, -1.0], years: &[1.0], strikes: &[20.0], kind: Put, npvs: &[17.528244479253534] },
        Bench { spots: &[110.0, 90.0], volatilities: &[0.3, 0.2], yields: &[0.03, 0.02], rate: 0.05, correlations: &[-0.7], weights: &[1.0, -1.0], years: &[1.0], strikes: &[20.0], kind: Put, npvs: &[18.506041923976117] },
        Bench { spots: &[110.0, 90.0], volatilities: &[0.3, 0.2], yields: &[0.03, 0.02], rate: 0.05, correlations: &[-0.9], weights: &[1.0, -1.0], years: &[1.0], strikes: &[20.0], kind: Put, npvs: &[19.430440611656444] },
        Bench { spots: &[100.0, 100.0, 100.0, 100.0], volatilities: &[0.4, 0.4, 0.4, 0.4], yields: &[0.0, 0.0, 0.0, 0.0], rate: 0.0, correlations: &[0.5, 0.5, 0.5, 0.5, 0.5, 0.5], weights: &[0.25, 0.25, 0.25, 0.25], years: &[5.0], strikes: &[50.0, 60.0, 70.0, 80.0, 90.0, 100.0, 110.0, 120.0, 130.0, 140.0, 150.0], kind: Call, npvs: &[54.310176050381855, 47.48112649837288, 41.52251923217216, 36.35178434557074, 31.876803197183087, 28.007369544503934, 24.660529513093174, 21.762578867170934, 19.249329443423427, 17.065541993991953, 15.164010288933335] },
        Bench { spots: &[100.0, 100.0, 100.0, 100.0], volatilities: &[0.4, 0.4, 0.4, 0.4], yields: &[0.0, 0.0, 0.0, 0.0], rate: 0.0, correlations: &[-0.1, -0.1, -0.1, -0.1, -0.1, -0.1], weights: &[0.25, 0.25, 0.25, 0.25], years: &[5.0], strikes: &[100.0], kind: Call, npvs: &[17.75691633375373] },
        Bench { spots: &[100.0, 100.0, 100.0, 100.0], volatilities: &[0.4, 0.4, 0.4, 0.4], yields: &[0.0, 0.0, 0.0, 0.0], rate: 0.0, correlations: &[0.1, 0.1, 0.1, 0.1, 0.1, 0.1], weights: &[0.25, 0.25, 0.25, 0.25], years: &[5.0], strikes: &[100.0], kind: Call, npvs: &[21.692096483460222] },
        Bench { spots: &[100.0, 100.0, 100.0, 100.0], volatilities: &[0.4, 0.4, 0.4, 0.4], yields: &[0.0, 0.0, 0.0, 0.0], rate: 0.0, correlations: &[0.3, 0.3, 0.3, 0.3, 0.3, 0.3], weights: &[0.25, 0.25, 0.25, 0.25], years: &[5.0], strikes: &[100.0], kind: Call, npvs: &[25.029299237118412] },
        Bench { spots: &[100.0, 100.0, 100.0, 100.0], volatilities: &[0.4, 0.4, 0.4, 0.4], yields: &[0.0, 0.0, 0.0, 0.0], rate: 0.0, correlations: &[0.5, 0.5, 0.5, 0.5, 0.5, 0.5], weights: &[0.25, 0.25, 0.25, 0.25], years: &[5.0], strikes: &[100.0], kind: Call, npvs: &[28.007369544503863] },
        Bench { spots: &[100.0, 100.0, 100.0, 100.0], volatilities: &[0.4, 0.4, 0.4, 0.4], yields: &[0.0, 0.0, 0.0, 0.0], rate: 0.0, correlations: &[0.8, 0.8, 0.8, 0.8, 0.8, 0.8], weights: &[0.25, 0.25, 0.25, 0.25], years: &[5.0], strikes: &[100.0], kind: Call, npvs: &[32.041226452368036] },
        Bench { spots: &[100.0, 100.0, 100.0, 100.0], volatilities: &[0.4, 0.4, 0.4, 0.4], yields: &[0.0, 0.0, 0.0, 0.0], rate: 0.0, correlations: &[0.95, 0.95, 0.95, 0.95, 0.95, 0.95], weights: &[0.25, 0.25, 0.25, 0.25], years: &[5.0], strikes: &[100.0], kind: Call, npvs: &[33.918687433807804] },
        Bench { spots: &[100.0, 100.0, 100.0, 100.0], volatilities: &[0.05, 0.05, 0.05, 1.0], yields: &[0.0, 0.0, 0.0, 0.0], rate: 0.0, correlations: &[0.5, 0.5, 0.5, 0.5, 0.5, 0.5], weights: &[0.25, 0.25, 0.25, 0.25], years: &[5.0], strikes: &[100.0], kind: Call, npvs: &[19.459094976208455] },
        Bench { spots: &[100.0, 100.0, 100.0, 100.0], volatilities: &[0.4, 0.4, 0.4, 1.0], yields: &[0.0, 0.0, 0.0, 0.0], rate: 0.0, correlations: &[0.5, 0.5, 0.5, 0.5, 0.5, 0.5], weights: &[0.25, 0.25, 0.25, 0.25], years: &[5.0], strikes: &[100.0], kind: Call, npvs: &[36.04854068748019] },
        Bench { spots: &[100.0, 100.0, 100.0, 100.0], volatilities: &[0.8, 0.8, 0.8, 1.0], yields: &[0.0, 0.0, 0.0, 0.0], rate: 0.0, correlations: &[0.5, 0.5, 0.5, 0.5, 0.5, 0.5], weights: &[0.25, 0.25, 0.25, 0.25], years: &[5.0], strikes: &[100.0], kind: Put, npvs: &[56.77721983873427] },
        Bench { spots: &[100.0, 100.0, 100.0, 100.0, 100.0, 100.0, 100.0], volatilities: &[0.1155, 0.2068, 0.1453, 0.1799, 0.1559, 0.1462, 0.1568], yields: &[0.0169, 0.0239, 0.0136, 0.0192, 0.0081, 0.0362, 0.0166], rate: 0.063, correlations: &[0.35, 0.1, 0.27, 0.04, 0.17, 0.71, 0.39, 0.27, 0.5, -0.08, 0.15, 0.53, 0.7, -0.23, 0.09, 0.46, -0.22, 0.32, -0.29, 0.13, -0.03], weights: &[0.1, 0.15, 0.15, 0.05, 0.2, 0.1, 0.25], years: &[0.5, 1.0, 2.0, 3.0], strikes: &[80.0, 100.0, 120.0], kind: Call, npvs: &[21.60655244283791, 3.889861677893847, 0.02383863636836831, 23.14116269210501, 6.221681043137766, 0.35355840201117406, 26.042432829454423, 10.215601193459326, 2.0570043902752824, 28.699260236907197, 13.742558012561336, 4.457838940606292] },
        Bench { spots: &[150.0, 60.0, 50.0], volatilities: &[0.3, 0.3, 0.3], yields: &[0.0, 0.0, 0.0], rate: 0.05, correlations: &[0.2, 0.8, 0.4], weights: &[1.0, -1.0, -1.0], years: &[0.25], strikes: &[30.0, 35.0, 40.0, 45.0, 50.0], kind: Call, npvs: &[13.567035546746487, 10.34697149243503, 7.650220450345058, 5.480801504452919, 3.8052516038084034] },
        Bench { spots: &[150.0, 60.0, 50.0], volatilities: &[0.6, 0.6, 0.6], yields: &[0.0, 0.0, 0.0], rate: 0.05, correlations: &[0.2, 0.8, 0.4], weights: &[1.0, -1.0, -1.0], years: &[0.25], strikes: &[30.0, 35.0, 40.0, 45.0, 50.0], kind: Call, npvs: &[20.187167856927644, 17.456785518508518, 15.007302690417903, 12.830753952884837, 10.914015484036913] },
        Bench { spots: &[10.0, 10.0, 10.0, 10.0, 10.0, 10.0, 10.0, 10.0, 10.0, 10.0, 10.0], volatilities: &[0.3, 0.3, 0.3, 0.3, 0.3, 0.3, 0.3, 0.3, 0.3, 0.3, 0.3], yields: &[0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], rate: 0.05, correlations: &[0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4, 0.4], weights: &[11.0, -1.0, -1.0, -1.0, -1.0, -1.0, -1.0, -1.0, -1.0, -1.0, -1.0], years: &[0.25], strikes: &[0.0, 5.0, 10.0, 15.0, 20.0], kind: Call, npvs: &[11.579524624837283, 8.114861242331402, 5.368906848027731, 3.351462997825136, 1.9771159331881225] },
        Bench { spots: &[80.0, 120.0, 100.0, 100.0], volatilities: &[0.3, 0.4, 0.2, 0.35], yields: &[0.01, 0.03, 0.07, 0.04], rate: 0.03, correlations: &[0.5, 0.35, 0.35, 0.5, 0.6, -0.1], weights: &[2.0, 1.0, -1.0, -1.5], years: &[1.5], strikes: &[-10.0, -5.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 35.0, 40.0, 45.0], kind: Put, npvs: &[8.261706095014931, 9.48942603546257, 12.36147376566713, 14.01364513745725, 15.81293112893055, 17.75999586876829, 19.85432452565376, 22.09433488973327, 24.47750315548787, 27.00049629189819, 29.65930486322155] },
    ];
    let today = d("2024-09-26");
    let mut squares = [(0.0, 0.0); 3];
    for b in &benches {
        let market = Shares {
            today,
            day_count: DayCount::Actual365Fixed,
            rate: b.rate,
            spots: b.spots,
            yields: b.yields,
            volatilities: b.volatilities,
            correlations: b.correlations,
        }
        .market();
        let mut npvs = b.npvs.iter();
        for years in b.years {
            let expiry = today.add_days((years * 365.0).round() as i32).unwrap();
            for &strike in b.strikes {
                let expected = *npvs.next().unwrap();
                let option =
                    BasketOption::new(&weighted(b.weights), b.kind, strike, expiry).unwrap();
                let npv = option.npv(&market).unwrap();
                assert_near(npv, expected, 1e-4, &format!("{option:?}"));
                let mut add = |i: usize, npv: f64| {
                    squares[i].0 += (npv - expected).powi(2);
                    squares[i].1 += 1.0;
                };
                add(0, npv);
                if b.weights == [1.0, -1.0] {
                    let option = SpreadOption::new("A", "B", b.kind, strike, expiry).unwrap();
                    assert_eq!(npv, option.npv(&market).unwrap());
                    for (i, engine) in [
                        (1, SpreadEngine::Kirk),
                        (2, SpreadEngine::BjerksundStensland),
                    ] {
                        add(i, option.clone().with_engine(engine).npv(&market).unwrap());
                    }
                }
            }
        }
    }
    // QuantLib's own limits for the root of the mean square.
    for (i, limit) in [0.000182177, 0.030673, 0.0222423].into_iter().enumerate() {
        let error = f64::sqrt(squares[i].0 / squares[i].1);
        assert!(error < limit * 1.0001, "{i}: {error}");
    }
}

#[test]
fn closed_forms_match_quantlib() {
    let today = d("2026-03-16");
    let (mut worst, mut kirk, mut stensland) = (0.0f64, 0.0f64, 0.0f64);
    for case in fixture()["pairs"].as_array().unwrap() {
        let market = Shares {
            today,
            day_count: DayCount::Actual365Fixed,
            rate: num(&case["rate"]),
            spots: &nums(&case["spots"]),
            yields: &nums(&case["dividend_yields"]),
            volatilities: &nums(&case["volatilities"]),
            correlations: &[num(&case["correlation"])],
        }
        .market();
        let kind: OptionKind = case["kind"].as_str().unwrap().parse().unwrap();
        let expiry = d(case["expiry"].as_str().unwrap());
        let check = |name: &str, npv: &dyn Fn(f64) -> f64, limit: f64| {
            let mut largest = 0.0f64;
            for pair in case[name].as_array().unwrap() {
                let (strike, expected) = (num(&pair[0]), num(&pair[1]));
                let found = npv(strike);
                largest = largest.max((found - expected).abs() / expected.abs().max(1.0));
                assert_near(
                    found,
                    expected,
                    limit * expected.abs().max(1.0),
                    &format!("{name} {strike} {case:?}"),
                );
            }
            largest
        };
        let best = |k: f64| RainbowOption::best_of("A", "B", kind, k, expiry).unwrap();
        let low = |k: f64| RainbowOption::worst_of("A", "B", kind, k, expiry).unwrap();
        let spread = |k: f64, engine| {
            let option = SpreadOption::new("A", "B", kind, k, expiry).unwrap();
            option.with_engine(engine).npv(&market).unwrap()
        };
        worst = worst.max(check("best", &|k| best(k).npv(&market).unwrap(), 1e-7));
        worst = worst.max(check("worst", &|k| low(k).npv(&market).unwrap(), 1e-7));
        kirk = kirk.max(check("kirk", &|k| spread(k, SpreadEngine::Kirk), 1e-12));
        let engine = SpreadEngine::BjerksundStensland;
        let found = check("bjerksund_stensland", &|k| spread(k, engine), 1e-12);
        stensland = stensland.max(found);
    }
    println!("stulz {worst:.1e} kirk {kirk:.1e} bjerksund-stensland {stensland:.1e}");
}

#[test]
fn baskets_match_quantlib() {
    let data = &fixture()["basket"];
    let matrix: Vec<Vec<f64>> = (data["correlations"].as_array().unwrap().iter())
        .map(nums)
        .collect();
    let above = (0..4).flat_map(|i| (i + 1..4).map(move |j| (i, j)));
    let market = Shares {
        today: d("2026-03-16"),
        day_count: DayCount::Actual365Fixed,
        rate: num(&data["rate"]),
        spots: &nums(&data["spots"]),
        yields: &nums(&data["dividend_yields"]),
        volatilities: &nums(&data["volatilities"]),
        correlations: &above.map(|(i, j)| matrix[i][j]).collect::<Vec<_>>(),
    }
    .market();
    let expiry = d(data["expiry"].as_str().unwrap());
    let mut largest = 0.0f64;
    for case in data["cases"].as_array().unwrap() {
        let kind = case["kind"].as_str().unwrap().parse().unwrap();
        let weights = weighted(&nums(&case["weights"]));
        let option = BasketOption::new(&weights, kind, num(&case["strike"]), expiry).unwrap();
        let npv = option.npv(&market).unwrap();
        largest = largest.max((npv - num(&case["npv"])).abs());
        assert_near(npv, num(&case["npv"]), 1e-4, &format!("{case:?}"));
    }
    println!("baskets {largest:.1e}");
}

/// Quoted curves, smiles, cash dividends, a dividend curve and a currency.
fn rich_market(today: Date) -> Market {
    let expiries = [d("2026-06-19"), d("2027-06-18")];
    let smile = |shift: f64| {
        let one = |lift: f64| {
            vec![
                (60.0, 0.38 + shift + lift),
                (100.0, 0.30 + shift),
                (150.0, 0.26 + shift),
            ]
        };
        let all = [(expiries[0], one(0.02)), (expiries[1], one(0.0))];
        let ahead: Vec<_> = all.into_iter().filter(|x| x.0 > today).collect();
        Volatility::by_strike(&ahead).unwrap()
    };
    Market::new(today)
        .with_ois_curve(OvernightIndex::Sofr, &[("6M", 0.036), ("2Y", 0.038)])
        .unwrap()
        .with_curve(
            "lent",
            DiscountCurve::flat(today, 0.015, DayCount::Actual365Fixed).unwrap(),
        )
        .with_underlying(
            "A",
            Underlying::new(100.0, "SOFR")
                .unwrap()
                .with_cash_dividends(&[(d("2026-08-14"), 2.0)])
                .unwrap(),
        )
        .with_underlying(
            "B",
            Underlying::new(95.0, "SOFR")
                .unwrap()
                .with_dividend_curve("lent"),
        )
        .with_volatility("A", smile(0.0))
        .unwrap()
        .with_volatility("B", smile(0.05))
        .unwrap()
        .with_correlation("A", "B", 0.55)
        .unwrap()
}

type Priced = (
    &'static str,
    Box<dyn Fn(&Market) -> BasketValue>,
    Box<dyn Instrument>,
);

fn book(expiry: Date) -> Vec<Priced> {
    let strikes = [100.0, 95.0];
    let best = RainbowOption::best_of("A", "B", Call, 105.0, expiry).unwrap();
    let low = RainbowOption::worst_of("A", "B", Put, 90.0, expiry).unwrap();
    let spread = SpreadOption::new("A", "B", Call, 4.0, expiry).unwrap();
    let spread = spread.with_volatility_strikes(&strikes).unwrap();
    let kirk = spread.clone().with_engine(SpreadEngine::Kirk);
    let stensland = spread.clone().with_engine(SpreadEngine::BjerksundStensland);
    let basket = BasketOption::new(&[("A", 0.6), ("B", 0.4)], Call, 97.0, expiry).unwrap();
    let basket = basket.with_volatility_strikes(&strikes).unwrap();
    macro_rules! item {
        ($name:literal, $option:expr) => {{
            let option = $option.with_quantity(-3.0).unwrap();
            let same = option.clone();
            (
                $name,
                Box::new(move |m: &Market| option.price(m).unwrap()),
                Box::new(same),
            )
        }};
    }
    vec![
        item!("best", best),
        item!("worst", low),
        item!("spread", spread),
        item!("kirk", kirk),
        item!("bjerksund", stensland),
        item!("basket", basket),
    ]
}

#[test]
fn risks_match_differences() {
    let (today, expiry) = (d("2026-03-16"), d("2027-03-16"));
    let market = rich_market(today);
    for (name, price, option) in book(expiry) {
        let value = price(&market);
        let at = |m: Market| price(&m).npv;
        assert_eq!(value.npv, option.npv(&market).unwrap());
        for (i, risk) in value.underlyings.iter().enumerate() {
            let what = format!("{name} {}", risk.name);
            let spot = market.underlying(&risk.name).unwrap().spot();
            let h = 1e-3 * spot;
            let up = price(&market.with_spot(&risk.name, spot + h).unwrap());
            let down = price(&market.with_spot(&risk.name, spot - h).unwrap());
            assert_near(risk.delta, (up.npv - down.npv) / (2.0 * h), 1e-5, &what);
            let gamma = (up.underlyings[i].delta - down.underlyings[i].delta) / (2.0 * h);
            assert_near(risk.gamma, gamma, 1e-6, &what);
            let cross = (up.underlyings[1 - i].delta - down.underlyings[1 - i].delta) / (2.0 * h);
            assert_near(value.pairs[0].cross_gamma, cross, 1e-6, &what);
            // Moving every quote moves the volatility by almost as much.
            let quotes = market.volatility_surface(&risk.name).unwrap().quotes();
            let quotes: Vec<f64> = quotes.into_iter().map(|q| q.1).collect();
            let shifted = |h: f64| {
                let moved: Vec<f64> = quotes.iter().map(|q| q + h).collect();
                let market = market.with_volatility_quotes(&risk.name, &moved).unwrap();
                let strike = match name {
                    "best" => 105.0,
                    "worst" => 90.0,
                    _ => [100.0, 95.0][i],
                };
                let volatility = market.volatility(&risk.name, expiry, Some(strike));
                (price(&market).npv, volatility.unwrap())
            };
            let (up, down) = (shifted(1e-4), shifted(-1e-4));
            let vega = (up.0 - down.0) / (up.1 - down.1);
            assert_near(risk.vega, vega, 1e-3, &what);
        }
        let pair = &value.pairs[0];
        let moved = |h: f64| at(market.with_correlation("A", "B", 0.55 + h).unwrap());
        assert_near(
            pair.correlation,
            (moved(1e-4) - moved(-1e-4)) / 2e-4,
            1e-3,
            name,
        );
        // Rates and one quote at a time.
        let quotes = market.quotes("SOFR").unwrap();
        let slopes = option.quote_sensitivities(&market, "SOFR").unwrap();
        for ((label, quote), slope) in quotes.iter().zip(&slopes) {
            let moved = |h: f64| at(market.with_quote("SOFR", label, quote + h).unwrap());
            let expected = (moved(1e-5) - moved(-1e-5)) / 2e-5;
            assert_near(*slope, expected, 2e-3, &format!("{name} {label}"));
        }
        let lent = |h: f64| {
            let curve = DiscountCurve::flat(today, 0.015 + h, DayCount::Actual365Fixed);
            at(market.with_curve("lent", curve.unwrap()))
        };
        let expected = (lent(1e-5) - lent(-1e-5)) / 2e-5;
        assert_near(value.underlyings[1].dividend_rho, expected, 2e-3, name);
    }
}

#[test]
fn volatility_quotes_match_differences() {
    let market = rich_market(d("2026-03-16"));
    let expiry = d("2027-03-16");
    // At the forward, where the strike moves with the curve too.
    let option = SpreadOption::new("A", "B", Put, -3.0, expiry).unwrap();
    for name in ["A", "B"] {
        let slopes = option.volatility_sensitivities(&market, name).unwrap();
        let quotes = market.volatility_surface(name).unwrap().quotes();
        assert_eq!(slopes.len(), quotes.len());
        for ((label, quote), slope) in quotes.iter().zip(&slopes) {
            let at = |h: f64| {
                let moved = market
                    .with_volatility_quote(name, label, quote + h)
                    .unwrap();
                option.npv(&moved).unwrap()
            };
            assert_near(*slope, (at(1e-4) - at(-1e-4)) / 2e-4, 1e-3, label);
        }
    }
    for ((label, quote), slope) in (market.quotes("SOFR").unwrap().iter())
        .zip(option.quote_sensitivities(&market, "SOFR").unwrap())
    {
        let at = |h: f64| option.npv(&market.with_quote("SOFR", label, quote + h).unwrap());
        let expected = (at(1e-5).unwrap() - at(-1e-5).unwrap()) / 2e-5;
        assert_near(slope, expected, 2e-3, label);
    }
    assert!(option.volatility_sensitivities(&market, "C").is_err());
}

#[test]
fn theta_and_rho_match_differences() {
    let expiry = d("2027-03-16");
    let at = |days: i32, rate: f64| {
        Shares {
            today: d("2026-03-16").add_days(days).unwrap(),
            day_count: DayCount::Actual365Fixed,
            rate,
            spots: &[100.0, 95.0],
            yields: &[0.01, 0.03],
            volatilities: &[0.3, 0.2],
            correlations: &[0.4],
        }
        .market()
    };
    for (name, price, _) in book(expiry) {
        let value = price(&at(0, 0.05));
        let theta = (price(&at(1, 0.05)).npv - price(&at(-1, 0.05)).npv) / (2.0 / 365.0);
        assert_near(value.theta, theta, 2e-3, name);
        let rho = (price(&at(0, 0.0501)).npv - price(&at(0, 0.0499)).npv) / 2e-4;
        assert_near(value.rho, rho, 2e-3, name);
    }
}

#[test]
fn one_underlying_is_a_european_option() {
    let market = rich_market(d("2026-03-16"));
    let expiry = d("2027-03-16");
    for kind in [Call, Put] {
        let one = BasketOption::new(&[("B", 1.0)], kind, 100.0, expiry).unwrap();
        let one = one.with_volatility_strikes(&[100.0]).unwrap();
        let expected = EuropeanOption::new("B", kind, 100.0, expiry).unwrap();
        let (one, expected) = (
            one.price(&market).unwrap(),
            expected.price(&market).unwrap(),
        );
        assert_near(one.npv, expected.npv, 1e-11, "npv");
        let risk = &one.underlyings[0];
        assert_near(risk.delta, expected.delta, 1e-12, "delta");
        assert_near(risk.gamma, expected.gamma, 1e-12, "gamma");
        assert_near(risk.vega, expected.vega, 1e-9, "vega");
        assert_near(one.theta, expected.theta, 1e-9, "theta");
        assert_near(one.rho, expected.rho, 1e-9, "rho");
        assert!(one.pairs.is_empty());
    }
}

#[test]
fn on_and_after_expiry() {
    let expiry = d("2027-03-16");
    let past = [
        (d("2027-03-17"), [0.0, 0.0, 0.0]),
        (expiry, [0.0, 0.0, -3.0]),
    ];
    for (today, [best, low, spread]) in past {
        let market = rich_market(today);
        let book = book(expiry);
        let npv = |i: usize| (book[i].1)(&market);
        assert_near(npv(0).npv, best, 1e-12, "best");
        assert_near(npv(1).npv, low, 1e-12, "worst");
        for i in [2, 3, 4] {
            assert_near(npv(i).npv, spread, 1e-12, "spread");
        }
        let value = npv(2);
        assert_eq!(value.underlyings[1].name, "B");
        assert_eq!(value.underlyings[0].vega, 0.0);
        assert_eq!(value.pairs.len(), 1);
        for (_, _, option) in &book {
            assert_eq!(
                option.quote_sensitivities(&market, "SOFR").unwrap().len(),
                2
            );
        }
    }
}

#[test]
fn mistakes_are_reported() {
    let expiry = d("2027-03-16");
    let market = rich_market(d("2026-03-16"));
    assert!(RainbowOption::best_of("A", "A", Call, 1.0, expiry).is_err());
    assert!(RainbowOption::best_of("A", "B", Call, -1.0, expiry).is_err());
    assert!(SpreadOption::new("A", "B", Call, f64::NAN, expiry).is_err());
    assert!(BasketOption::new(&[], Call, 1.0, expiry).is_err());
    let spread = SpreadOption::new("A", "B", Call, 1.0, expiry).unwrap();
    assert!(spread.clone().with_volatility_strikes(&[1.0]).is_err());

    let share = |curve: &str| Underlying::new(100.0, curve).unwrap();
    let other = market
        .with_underlying("C", share("SOFR"))
        .with_volatility("C", Volatility::flat(0.2).unwrap())
        .unwrap();
    let option = SpreadOption::new("A", "C", Call, 1.0, expiry).unwrap();
    let missing = Error::MissingCorrelation {
        first: "A".into(),
        second: "C".into(),
    };
    assert_eq!(
        option.npv(&other).unwrap_err().to_string(),
        missing.to_string()
    );

    // Two curves for growth, so the one for discounting has to be named.
    let mixed = market.with_underlying("B", share("lent"));
    assert!(
        spread
            .npv(&mixed)
            .unwrap_err()
            .to_string()
            .contains("must be named")
    );
    assert!(
        spread
            .clone()
            .with_discount_curve("SOFR")
            .npv(&mixed)
            .is_ok()
    );

    // Cash dividends need volatilities by strike.
    let flat = market
        .with_volatility("A", Volatility::flat(0.3).unwrap())
        .unwrap();
    assert!(matches!(spread.npv(&flat), Err(Error::Unsupported(_))));
}

#[test]
fn many_prices_equal_single_ones() {
    let market = rich_market(d("2026-03-16"));
    let book: Vec<_> = book(d("2027-03-16")).into_iter().map(|x| x.2).collect();
    let all = price_many(&book, &market).unwrap();
    for (option, npv) in book.iter().zip(all) {
        assert_eq!(option.npv(&market).unwrap(), npv);
    }
}
