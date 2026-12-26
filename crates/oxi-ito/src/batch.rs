// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

#[cfg(feature = "parallel")]
use rayon::prelude::*;

use crate::{Error, Market, OvernightSwap, Result};

/// Runs `f` for each index and keeps the results in order. If several fail,
/// the error for the lowest index is returned, whatever the thread count.
fn run(n: usize, f: impl Fn(usize) -> Result<f64> + Sync + Send) -> Result<Vec<f64>> {
    #[cfg(feature = "parallel")]
    let results: Vec<_> = (0..n).into_par_iter().map(f).collect();
    #[cfg(not(feature = "parallel"))]
    let results: Vec<_> = (0..n).map(f).collect();
    results.into_iter().collect()
}

/// Values many swaps in one market, returning their NPVs in order.
///
/// Uses all available threads with the `parallel` feature. Results do not
/// depend on the number of threads.
pub fn price_many(swaps: &[OvernightSwap], market: &Market) -> Result<Vec<f64>> {
    run(swaps.len(), |i| Ok(swaps[i].price(market)?.npv))
}

/// Values one swap under many sets of quotes for one curve.
///
/// `quotes` holds one scenario after another, each in the curve's own quote
/// order. Returns one NPV per scenario.
pub fn scenarios(
    swap: &OvernightSwap,
    market: &Market,
    curve: &str,
    quotes: &[f64],
) -> Result<Vec<f64>> {
    let width = market.quotes(curve)?.len();
    if !quotes.len().is_multiple_of(width) {
        return Err(Error::invalid(format!(
            "{} values do not divide into scenarios of {width} quotes",
            quotes.len()
        )));
    }
    run(quotes.len() / width, |i| {
        let row = quotes[i * width..(i + 1) * width].to_vec();
        Ok(swap.price(&market.with_quotes(curve, row)?)?.npv)
    })
}
