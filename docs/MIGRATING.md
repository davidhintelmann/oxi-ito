# Moving from 0.4 to 0.5

Code written for 0.4 runs unchanged, in Python and in Rust.

# Moving from 0.3 to 0.4

Python code written for 0.3 runs unchanged. The `strike` of an `AsianOption` can be `None`, but
only if you create one without it.

In Rust, `AsianOption::strike` returns an `Option`, which is `None` if the average is the strike.

# Moving from 0.2 to 0.3

Python code written for 0.2 runs unchanged.

In Rust, only number types of your own change: `Real` in `oxi-ito-math` also needs
`sqrt` and `normal_cdf`.

# Moving from 0.1 to 0.2

In Python, only calls that name these arguments change:

- `price_many(swaps=...)` is now `price_many(instruments=...)`.
- `scenarios(swap=...)` is now `scenarios(instrument=...)`.

In Rust:

- `Schedule::backward` is replaced by a builder:

  ```rust
  // 0.1
  Schedule::backward(start, end, step, calendar, convention, end_of_month)?;
  // 0.2
  Schedule::builder(start, end, step)
      .with_calendar(calendar, convention)
      .with_end_of_month(end_of_month)
      .build()?;
  ```
- `Market::with_fixings` accepts any index: `OvernightIndex`, `TermIndex` or
  `RateIndex`. Calls written for 0.1 compile unchanged.
- `Market::with_quoted_curve` accepts `OisCurve` or the new `TermCurve`. Calls
  written for 0.1 compile unchanged.
- Unsuitable curve inputs, such as a swap of a few days, are refused by
  `OisCurve::new` instead of by the market.
- In `oxi-ito-math`, `LogLinear` is replaced by `Nodes`, which offers three
  interpolations. `LogLinear::new(times, values)` becomes
  `Nodes::new(Interpolation::FlatForward, times, values)`.
- `scenarios` takes a list of curves, because several can move together:
  `scenarios(&swap, &market, "ESTR", &rows)` becomes
  `scenarios(&swap, &market, &[("ESTR", &rows)])`.
- `price_many` accepts any `Instrument`. Calls written for 0.1 compile unchanged.
- `Schedule`s compare equal only if their steps are equal too.
- Curves reject the new `DayCount::ActualActualIsma`, which needs coupon periods.
