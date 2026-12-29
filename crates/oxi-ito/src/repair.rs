// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito. The least squares problem is solved by C. Hildreth's method, "A
// quadratic programming procedure" (1957).

//! Volatility quotes changed as little as possible until they allow no arbitrage.

use std::collections::BTreeSet;

use oxi_ito_math::Dual;

use crate::bootstrap::WIDTH;
use crate::{ArbitrageKind, Error, Market, Result};

/// How far repaired quotes stay from arbitrage, as a share of what a constant volatility
/// would give. Quotes on the edge give prices with no chance at all between strikes.
///
/// The first is for prices at one expiry, and the second for variance over time, where
/// staying away costs larger changes.
const CUSHIONS: [f64; 2] = [0.3, 0.1];

/// Lowest volatility that a repair leaves.
const LEAST: f64 = 1e-3;

/// The shortest vector whose products with some rows are at least some numbers.
fn shortest(rows: &[Vec<f64>], least: &[f64], width: usize) -> Vec<f64> {
    let mut found = vec![0.0; width];
    let mut weights = vec![0.0f64; rows.len()];
    let sizes: Vec<f64> = rows.iter().map(|r| r.iter().map(|x| x * x).sum()).collect();
    for _ in 0..20_000 {
        let mut largest = 0.0f64;
        for (i, row) in rows.iter().enumerate() {
            if sizes[i] <= 0.0 {
                continue;
            }
            let product: f64 = row.iter().zip(&found).map(|(a, x)| a * x).sum();
            let next = (weights[i] + (least[i] - product) / sizes[i]).max(0.0);
            let change = next - weights[i];
            weights[i] = next;
            for (x, a) in found.iter_mut().zip(row) {
                *x += change * a;
            }
            largest = largest.max(change.abs() * sizes[i].sqrt());
        }
        if largest < 1e-13 {
            break;
        }
    }
    found
}

impl Market {
    /// Changes the volatility quotes of an underlying as little as possible, so that
    /// [`volatility_arbitrage`](Self::volatility_arbitrage) finds nothing.
    ///
    /// "Little" is measured by the sum of squared changes. Quotes without arbitrage stay
    /// exactly as they are. Compare [`Volatility::quotes`](crate::Volatility::quotes)
    /// before and after to see what moved: a large change often means that a quote is
    /// old or wrong.
    ///
    /// ```
    /// use oxi_ito::{Date, DayCount, DiscountCurve, Market, Underlying, Volatility};
    ///
    /// let today = Date::new(2026, 3, 16)?;
    /// let smile = vec![(90.0, 0.27), (95.0, 0.25), (100.0, 0.29), (110.0, 0.24)];
    /// let market = Market::new(today)
    ///     .with_curve("USD", DiscountCurve::flat(today, 0.04, DayCount::Actual365Fixed)?)
    ///     .with_underlying("ACME", Underlying::new(100.0, "USD")?)
    ///     .with_volatility("ACME", Volatility::by_strike(&[(Date::new(2026, 6, 19)?, smile)])?)?;
    /// assert_eq!(market.volatility_arbitrage("ACME")?.len(), 1);
    ///
    /// let repaired = market.with_arbitrage_removed("ACME")?;
    /// assert!(repaired.volatility_arbitrage("ACME")?.is_empty());
    /// let quotes = repaired.volatility_surface("ACME")?.quotes();
    /// assert!(quotes[2].1 < 0.29 && quotes[1].1 > 0.25);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn with_arbitrage_removed(&self, underlying: &str) -> Result<Self> {
        let surface = self.volatility_surface(underlying)?;
        let original = surface.values().to_vec();
        let floor = if surface.follows_forward() {
            f64::NEG_INFINITY
        } else {
            LEAST
        };
        let mut market = self.clone();
        // Conditions that failed in any round stay in force.
        let mut active = BTreeSet::new();
        for _ in 0..60 {
            let quotes = market.volatility_surface(underlying)?.values().to_vec();
            let checks = market.arbitrage_checks(underlying, &quotes, false)?;
            let failed = checks.iter().enumerate().filter(|c| c.1.fails());
            let before = active.len();
            let mut clean = true;
            for (i, _) in failed {
                clean = false;
                active.insert(i);
            }
            if clean && before == active.len() {
                return Ok(market);
            }
            let mut rows = vec![vec![0.0; quotes.len()]; checks.len()];
            for first in (0..quotes.len()).step_by(WIDTH) {
                let lift = |(i, &q): (usize, &f64)| match i.checked_sub(first) {
                    Some(k) if k < WIDTH => Dual::<WIDTH>::variable(q, k),
                    _ => Dual::from(q),
                };
                let moving: Vec<_> = quotes.iter().enumerate().map(lift).collect();
                let moved = market.arbitrage_checks(underlying, &moving, true)?;
                for (row, check) in rows.iter_mut().zip(moved) {
                    let slopes = check.gap.slopes();
                    let width = WIDTH.min(row.len() - first);
                    row[first..first + width].copy_from_slice(&slopes[..width]);
                }
            }
            // Conditions are straight lines around the current quotes, and distances
            // count from the original ones.
            let chosen = active.iter().filter(|&&i| i < checks.len());
            let (mut lines, mut least) = (Vec::new(), Vec::new());
            for &i in chosen {
                let size = rows[i].iter().map(|x| x * x).sum::<f64>().sqrt();
                if size <= 0.0 {
                    continue;
                }
                let moved = quotes.iter().zip(&original).map(|(x, q)| x - q);
                let so_far: f64 = rows[i].iter().zip(moved).map(|(a, d)| a * d).sum();
                let cushion = match checks[i].place.kind {
                    ArbitrageKind::Butterfly => CUSHIONS[0],
                    ArbitrageKind::Calendar => CUSHIONS[1],
                };
                let goal = cushion * checks[i].usual.max(0.0) - checks[i].gap + so_far;
                lines.push(rows[i].iter().map(|a| a / size).collect::<Vec<_>>());
                least.push(goal / size);
            }
            let change = shortest(&lines, &least, quotes.len());
            let next = original.iter().zip(&change).map(|(q, d)| q + d);
            // Long steps leave the range in which straight lines are close.
            let next: Vec<f64> = next
                .zip(&quotes)
                .map(|(x, q)| (q + (x - q).clamp(-0.1, 0.1)).max(floor))
                .collect();
            market = market.with_volatility_quotes(underlying, &next)?;
        }
        Err(Error::NoConvergence(format!(
            "found no quotes close to those of {underlying:?} that are free of arbitrage"
        )))
    }
}
