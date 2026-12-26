Price a swap in three steps: describe the market, describe the trade, then ask
for a value.

# 1. Describe the market

A [`Market`](crate::Market) holds the evaluation date, curves and past fixings.
Nothing is global, so the date is always given.

```
use oxi_ito::{Date, Market, OvernightIndex};

let today = Date::new(2009, 2, 5)?;
let market = Market::new(today).with_ois_curve(
    OvernightIndex::Estr,
    &[("1Y", 0.01153), ("2Y", 0.0151), ("5Y", 0.02523), ("10Y", 0.0338)],
)?;

let in_five_years = Date::new(2014, 2, 5)?;
let discount = market.curve("ESTR")?.discount(in_five_years)?;
assert!(discount > 0.87 && discount < 0.89);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Quotes are decimals: `0.0338` is 3.38%. Labels are swap tenors, or `ON` and
`TN` for overnight and tomorrow-next deposits. The curve takes the index's name.

# 2. Describe the trade

```
# use oxi_ito::{Date, OvernightIndex, OvernightSwap, Side};
# let today = Date::new(2009, 2, 5)?;
let swap = OvernightSwap::new(OvernightIndex::Estr, today, "10Y".parse()?)?
    .with_side(Side::PayFixed)
    .with_notional(1_000_000.0)?
    .with_fixed_rate(0.03)?;

// Starts two business days after the trade date.
assert_eq!(swap.schedule().dates()[0].to_string(), "2009-02-09");
# Ok::<(), Box<dyn std::error::Error>>(())
```

# 3. Ask for a value

```
# use oxi_ito::{Date, Market, OvernightIndex, OvernightSwap};
# let today = Date::new(2009, 2, 5)?;
# let market = Market::new(today).with_ois_curve(
#     OvernightIndex::Estr,
#     &[("1Y", 0.01153), ("2Y", 0.0151), ("5Y", 0.02523), ("10Y", 0.0338)],
# )?;
# let swap = OvernightSwap::new(OvernightIndex::Estr, today, "10Y".parse()?)?
#     .with_notional(1_000_000.0)?
#     .with_fixed_rate(0.03)?;
let value = swap.price(&market)?;

assert!(value.npv > 0.0); // paying 3% when the market pays 3.38%
assert!((value.fair_rate.unwrap() - 0.0338).abs() < 1e-10);
# Ok::<(), Box<dyn std::error::Error>>(())
```

# Swaps that have already started

A period under way needs the overnight rates already published. If one is
missing, the error names its date.

```
use oxi_ito::{Calendar, Date, Error, Market, OvernightIndex::Estr, OvernightSwap};

let today = Date::new(2009, 2, 5)?;
let market = Market::new(today).with_ois_curve(Estr, &[("1Y", 0.0115), ("5Y", 0.0252)])?;
let start = Date::new(2009, 2, 2)?;
let swap = OvernightSwap::starting(Estr, start, "2Y".parse()?)?;
assert!(matches!(swap.price(&market), Err(Error::MissingFixing { date, .. }) if date == start));

let market = market.with_fixings(Estr, &[
    (start, 0.0119),
    (Date::new(2009, 2, 3)?, 0.0118),
    (Date::new(2009, 2, 4)?, 0.0121),
])?;
assert!(swap.price(&market).is_ok());
# Ok::<(), Box<dyn std::error::Error>>(())
```

Next: [scenarios and sensitivities](crate::guide::risk).
