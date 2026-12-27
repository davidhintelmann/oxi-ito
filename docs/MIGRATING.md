# Moving from 0.1 to 0.2

Python code written for 0.1 needs no changes.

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
- Curves reject the new `DayCount::ActualActualIsma`, which needs coupon periods.
