# Tutorial

This walks through one €STR overnight indexed swap: building the curve, pricing,
scenarios and risk. Later sections cover other currencies and several curves.

## Build a market

A `Market` holds the evaluation date, curves and past fixings. There is no
global state, so the date is always given.

```python
from datetime import date

import numpy as np
import oxi_ito as oi

today = date(2009, 2, 5)
market = oi.Market(today).with_ois_curve(
    "ESTR",
    {"1Y": 0.01153, "2Y": 0.0151, "5Y": 0.02523, "10Y": 0.0338, "30Y": 0.03369},
    payment_lag=1,
)
```

Rates are decimals: `0.0338` is 3.38%. Read the curve one date at a time, or for
a whole array of dates:

```python
print(market.discount("ESTR", date(2014, 2, 5)))
print(market.discounts("ESTR", np.arange("2010", "2015", dtype="datetime64[Y]")))
```

## Price a swap

```python
swap = oi.OvernightSwap.from_tenor(
    "10Y", trade_date=today, fixed_rate=0.03, notional=1_000_000, payment_lag=1
)
value = swap.price(market)
print(value.npv, value.fair_rate)
assert abs(value.fair_rate - 0.0338) < 1e-10
```

## Move the market

Markets never change. Ask for a new one, and compare:

```python
moved = market.with_quote("ESTR", "10Y", 0.0339)
print(swap.price(moved).npv - value.npv)
```

For many scenarios at once, pass one row per scenario:

```python
base = np.array(list(market.quotes("ESTR").values()))
shifts = np.linspace(-0.01, 0.01, 201)
npvs = oi.scenarios(swap, market, "ESTR", base + shifts[:, None])
assert npvs.shape == (201,)
```

## Measure risk

Sensitivities are exact derivatives, with no bump size to choose:

```python
slopes = swap.quote_sensitivities(market, "ESTR")
for label, slope in slopes.items():
    print(f"{label:>4} {slope * 1e-4:12.2f} per basis point")
```

## Other currencies and conventions

Overnight indexes are `"ESTR"`, `"SOFR"`, `"SONIA"`, `"TONA"`, `"SARON"` and
`"CORRA"`. By default swaps pay yearly, with no payment lag, so give the terms of
the swaps you quote and trade:

```python
terms = {"payment_lag": 2, "step": "1Y"}
dollars = oi.Market(date(2026, 3, 16)).with_ois_curve(
    "SOFR", {"6M": 0.0365, "1Y": 0.0359, "2Y": 0.0351, "5Y": 0.0358}, **terms
)
standard = oi.OvernightSwap.from_tenor(
    "2Y", index="SOFR", trade_date=dollars.as_of, **terms
)
loan_style = oi.OvernightSwap.from_tenor(
    "2Y", index="SOFR", start=date(2026, 4, 1), **terms,
    averaging="simple", lookback=5,
)
print(standard.price(dollars).fair_rate, loan_style.price(dollars).fair_rate)
```

A lookback on a swap that starts within days needs rates already published, which
`market.with_fixings` adds.

`oi.Index` gives the dates and conventions of a rate, including EURIBOR, and
`market.rate` its fixing or forecast:

```python
print(oi.Index("EURIBOR-3M").value_date(date(2026, 3, 16)))
print(dollars.rate("SOFR", date(2026, 6, 15)))
```

## Use several curves

A EURIBOR swap forecasts its payments on a EURIBOR curve and is usually
discounted on €STR. Quotes can be swaps (`"10Y"`), deposits (`"DEP-6M"`), forward
rate agreements (`"FRA-1X7"`) and, for overnight rates and three-month EURIBOR,
futures (`"FUT-2026-06"`, quoted as a price):

```python
start = date(2026, 3, 16)
euros = (
    oi.Market(start)
    .with_ois_curve("ESTR", {"1Y": 0.0201, "5Y": 0.0229, "10Y": 0.0256}, payment_lag=1)
    .with_term_curve(
        "EURIBOR-6M",
        {"DEP-6M": 0.0213, "FRA-1X7": 0.0214, "2Y": 0.0223, "5Y": 0.0245, "10Y": 0.0271},
        discount_curve="ESTR",
    )
)
euribor_swap = oi.TermSwap.from_tenor(
    "7Y", index="EURIBOR-6M", trade_date=start, fixed_rate=0.025,
    notional=1_000_000, discount_curve="ESTR",
)
print(euribor_swap.price(euros).npv)
```

Moving an €STR quote also solves the EURIBOR curve again, so that its own quotes
still hold. Sensitivities include that effect:

```python
for curve in ("ESTR", "EURIBOR-6M"):
    print(curve, euribor_swap.quote_sensitivities(euros, curve))
```

A future's rate usually lies a little above the forward rate. Give the
difference as a convexity adjustment, from your own model or broker. It is zero if
left out:

```python
futures = oi.Market(start).with_ois_curve(
    "SOFR",
    {"1M": 0.0365, "FUT-2026-06": 96.42, "FUT-2026-09": 96.50, "2Y": 0.0342},
    convexity={"FUT-2026-06": 0.00001, "FUT-2026-09": 0.00003},
)
print(futures.discount("SOFR", date(2026, 12, 16)))
```

Both kinds of curve accept `interpolation`:

- `"flat_forward"`, the default: constant forward rates between quotes, so each
  quote has a local effect.
- `"linear_zero"`: zero rates on straight lines. Forward rates jump at quotes.
- `"monotone_cubic"`: smooth forward rates, but every quote moves the whole curve.

## Price a book

`price_many` uses every core and returns a NumPy array:

```python
book = [
    oi.OvernightSwap.from_tenor(f"{years}Y", trade_date=today, fixed_rate=0.03)
    for years in range(1, 31)
]
print(oi.price_many(book, market).sum())
```

Pricing releases the GIL, so your own threads also run in parallel. Set the
environment variable `RAYON_NUM_THREADS` to limit the threads that `price_many`
and `scenarios` use.

## Work with dates

Calendars, schedules and day counts are chosen by name. `help(oi.Calendar)`
lists the calendars:

```python
both = oi.Calendar("US+UK")  # open only when both are
print(both.holidays(date(2026, 1, 1), date(2026, 12, 31)))
print(both.advance(date(2026, 7, 2), "1D"))

coupons = oi.Schedule(
    date(2026, 1, 15), date(2029, 7, 15), "6M",
    calendar="TARGET", convention="modified_following",
)
print(coupons.dates)
print(oi.year_fraction(date(2026, 1, 15), date(2026, 7, 15), "30/360"))
```
