// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! The error of long steps under the Heston model, against tables 2 to 4 of L. Andersen,
//! "Efficient simulation of the Heston stochastic volatility model" (2006).

#![allow(clippy::disallowed_methods, clippy::unwrap_used)]

use oxi_ito::{
    Date, DayCount, DiscountCurve, EuropeanOption, Heston, Market, MonteCarloEngine, OptionKind,
    PricingEngine, Underlying, Volatility,
};

/// Long steps are off by as much as the paper says for its scheme "QE-M". That holds only if
/// each part of a step is the same as there: any other scheme has other errors.
#[test]
fn errors_of_long_steps_match_published_ones() {
    let today = Date::new(2026, 3, 16).unwrap();
    let curve = DiscountCurve::flat(today, 0.0, DayCount::Actual365Fixed).unwrap();
    // Years, volatility of variance, mean reversion, correlation and both variances; steps a
    // year, and for strikes of 70, 100 and 140 the exact less the simulated value, and its
    // standard error in the paper.
    for (years, size, speed, correlation, variance, steps, published) in [
        (
            10,
            1.0,
            0.5,
            -0.9,
            0.04,
            1,
            [(-0.114, 0.022), (-0.233, 0.013), (0.086, 0.002)],
        ),
        (
            10,
            1.0,
            0.5,
            -0.9,
            0.04,
            2,
            [(0.012, 0.023), (-0.133, 0.013), (0.025, 0.003)],
        ),
        (
            15,
            0.9,
            0.3,
            -0.5,
            0.04,
            1,
            [(-0.070, 0.046), (0.528, 0.041), (0.324, 0.035)],
        ),
        (
            15,
            0.9,
            0.3,
            -0.5,
            0.04,
            2,
            [(-0.076, 0.050), (0.118, 0.045), (0.006, 0.039)],
        ),
        (
            5,
            1.0,
            1.0,
            -0.3,
            0.09,
            2,
            [(-0.052, 0.061), (0.144, 0.054), (0.132, 0.046)],
        ),
    ] {
        let model = Heston {
            initial_variance: variance,
            mean_reversion: speed,
            long_term_variance: variance,
            volatility_of_variance: size,
            correlation,
            jumps: None,
        };
        let market = Market::new(today)
            .with_curve("r", curve.clone())
            .with_underlying("S", Underlying::new(100.0, "r").unwrap())
            .with_volatility("S", Volatility::heston(model).unwrap())
            .unwrap();
        let expiry = today.add_days(365 * years).unwrap();
        let engine = MonteCarloEngine::default()
            .with_paths(1 << 18)
            .unwrap()
            .with_steps_per_year(steps)
            .unwrap();
        for (strike, (error, chance)) in [70.0, 100.0, 140.0].into_iter().zip(published) {
            let option = EuropeanOption::new("S", OptionKind::Call, strike, expiry).unwrap();
            let exact = option.price(&market).unwrap().npv;
            let found = engine.price(&option, &market).unwrap();
            let own = exact - found.npv;
            let both = f64::hypot(chance, found.standard_error);
            assert!(
                (own - error).abs() < 4.0 * both + 5e-4,
                "{years} years, {steps} a year, {strike}: {own} {error}"
            );
        }
    }
}
