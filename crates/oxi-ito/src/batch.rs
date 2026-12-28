// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

#[cfg(feature = "parallel")]
use rayon::prelude::*;

use crate::{
    Bond, Deposit, Error, EuropeanOption, FloatingRateBond, Fra, Market, OvernightSwap, RateFuture,
    Result, TermSwap,
};

/// Anything with a value in a market.
///
/// [`price_many`] and [`scenarios`] accept every implementation, including your
/// own. References and boxes work too, so a book can mix kinds:
///
/// ```
/// use oxi_ito::{Bond, Date, Instrument, Market, OvernightIndex::Estr, OvernightSwap, price_many};
///
/// let today = Date::new(2026, 3, 16)?;
/// let market = Market::new(today).with_ois_curve(Estr, &[("1Y", 0.0201), ("10Y", 0.0256)])?;
/// let swap = OvernightSwap::new(Estr, today, "5Y".parse()?)?;
/// let bond = Bond::zero_coupon(Date::new(2030, 1, 4)?).with_discount_curve("ESTR");
///
/// let book: [&dyn Instrument; 2] = [&swap, &bond];
/// assert_eq!(price_many(&book, &market)?[1], bond.price(&market)?.npv);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub trait Instrument: Send + Sync {
    /// Net present value to the holder.
    fn npv(&self, market: &Market) -> Result<f64>;

    /// Exact derivatives of the NPV with respect to each quote of a curve, in
    /// quote order.
    fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>>;
}

macro_rules! instruments {
    ($($kind:ident)*) => {$(
        impl Instrument for $kind {
            fn npv(&self, market: &Market) -> Result<f64> {
                Ok(self.price(market)?.npv)
            }

            fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
                // The type's own method, which takes precedence over this one.
                $kind::quote_sensitivities(self, market, curve)
            }
        }
    )*};
}

instruments!(OvernightSwap TermSwap Bond FloatingRateBond Deposit Fra RateFuture EuropeanOption);

macro_rules! pointers {
    ($($pointer:ty)*) => {$(
        impl<I: Instrument + ?Sized> Instrument for $pointer {
            fn npv(&self, market: &Market) -> Result<f64> {
                (**self).npv(market)
            }

            fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
                (**self).quote_sensitivities(market, curve)
            }
        }
    )*};
}

pointers!(&I Box<I> std::sync::Arc<I>);

/// Runs `f` for each index and keeps the results in order. If several fail,
/// the error for the lowest index is returned, whatever the thread count.
fn run(n: usize, f: impl Fn(usize) -> Result<f64> + Sync + Send) -> Result<Vec<f64>> {
    #[cfg(feature = "parallel")]
    let results: Vec<_> = (0..n).into_par_iter().map(f).collect();
    #[cfg(not(feature = "parallel"))]
    let results: Vec<_> = (0..n).map(f).collect();
    results.into_iter().collect()
}

/// Values many instruments in one market, returning their NPVs in order.
///
/// See [`Instrument`] for a book of several kinds. Uses all available threads
/// with the `parallel` feature. Results do not depend on the number of threads.
pub fn price_many<I: Instrument>(instruments: &[I], market: &Market) -> Result<Vec<f64>> {
    run(instruments.len(), |i| instruments[i].npv(market))
}

/// Values one instrument under many sets of quotes.
///
/// `quotes` names the curves that move. Each comes with one scenario after
/// another, in the curve's own quote order. Curves move together: scenario `i`
/// takes set `i` of every curve. Curves not named keep their quotes, though they
/// are solved again if they discount on one that moves. Returns one NPV per
/// scenario.
pub fn scenarios<I: Instrument + ?Sized>(
    instrument: &I,
    market: &Market,
    quotes: &[(&str, &[f64])],
) -> Result<Vec<f64>> {
    let mut widths = Vec::with_capacity(quotes.len());
    let mut count = None;
    for (i, &(curve, values)) in quotes.iter().enumerate() {
        if quotes[..i].iter().any(|&(other, _)| other == curve) {
            return Err(Error::invalid(format!("curve {curve:?} is given twice")));
        }
        let width = market.quotes(curve)?.len();
        if !values.len().is_multiple_of(width) {
            return Err(Error::invalid(format!(
                "{} values do not divide into scenarios of {width} quotes",
                values.len()
            )));
        }
        let rows = values.len() / width;
        if *count.get_or_insert(rows) != rows {
            return Err(Error::invalid(format!(
                "curve {curve:?} has {rows} scenarios, but the first has {}",
                count.unwrap_or_default()
            )));
        }
        widths.push(width);
    }
    let count = count.ok_or_else(|| Error::invalid("scenarios need a curve to move"))?;
    run(count, |i| {
        let mut moved = market.clone();
        for (&(curve, values), &width) in quotes.iter().zip(&widths) {
            moved = moved.with_quotes(curve, values[i * width..(i + 1) * width].to_vec())?;
        }
        instrument.npv(&moved)
    })
}
