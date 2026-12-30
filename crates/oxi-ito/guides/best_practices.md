# Reuse a market

A curve is solved once per market, on first use. Price a whole book against one
[`Market`](crate::Market) instead of rebuilding it for each trade. Cloning a
market is cheap and shares its solved curves.

# Change only what moved

[`with_quote`](crate::Market::with_quote) keeps every other curve, and keeps the
date calculations of the curve it changes. Building a market from scratch
repeats both.

# Use batch functions for volume

With the `parallel` feature, [`price_many`](crate::price_many),
[`scenarios`](crate::scenarios) and [`ladder`](crate::ladder) use all cores. Set `RAYON_NUM_THREADS` to limit
them. A book can mix kinds of
[`Instrument`](crate::Instrument). Results do not depend on the number of threads.

# Handle errors by kind

No input should cause a panic. Match on [`Error`](crate::Error) for the cases
you can act on, such as a missing fixing. Curves are solved when first needed, so
quotes that cannot be fitted are reported by the first call that uses the curve.
Call [`curve`](crate::Market::curve) straight away to check them early.

# Know the conventions

- Rates are decimals. Futures are quoted as prices, such as 97.95. Sensitivities are
  per unit of the quote.
- Curves discount their own swaps unless you name another with
  [`with_discount_curve`](crate::TermCurve::with_discount_curve).
- Quoted swaps are assumed to pay without a lag, as in QuantLib. The €STR market
  convention is one business day, so set
  [`with_payment_lag(1)`](crate::OisCurve::with_payment_lag) for real quotes, and
  the same on the swaps you price.
- Payments on the discount curve's reference date count as settled.
- Dates past a curve's last quote are errors, not extrapolated.
