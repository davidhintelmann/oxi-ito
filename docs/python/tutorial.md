# Tutorial

This walks through one €STR overnight indexed swap: building the curve, pricing,
scenarios and risk. Later sections cover other currencies, several curves, bonds
and money market instruments.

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

## Price a bond

Conversions between price and yield need no market. This US Treasury bond uses the
Treasury's own rule, simple interest up to the next coupon:

```python
schedule = oi.Schedule(date(2024, 11, 15), date(2034, 11, 15), "6M")
treasury = oi.Bond.fixed_rate(
    0.0425, schedule, calendar="US-GOVT", compounding="simple_then_compounded",
    face=1_000_000, discount_curve="SOFR",
)
settlement = treasury.settlement_date(date(2026, 3, 16))  # the next business day
clean = treasury.clean_price_at(0.041, settlement)
print(clean, treasury.accrued(settlement), treasury.yield_at(clean, settlement))
print(treasury.risk_at(0.041, settlement).modified_duration)
```

`price` values the bond on a curve instead. The Z-spread is the constant to add to
the curve to reach a quoted price:

```python
rates = oi.Market(date(2026, 3, 16)).with_ois_curve(
    "SOFR", {"1Y": 0.0359, "5Y": 0.0358, "10Y": 0.0382}
)
value = treasury.price(rates)
print(value.clean_price, value.accrued, value.npv)
spread = treasury.z_spread(rates, clean)
print(treasury.with_z_spread(spread).price(rates).clean_price)
```

Settings differ by market. Check them for the bond you trade:

- **Settlement:** one business day by default. Give `settlement_days=2` for most
  euro area bonds.
- **Ex-dividend period:** `ex_coupon_days=6` with `calendar="UK"` for gilts. Accrued
  interest is then negative in the last days before a coupon.
- **Zero-coupon bonds:** `Bond.zero_coupon(maturity, frequency=2)` for US and UK
  strips.

A `FloatingRateBond` takes an index and a spread:

```python
note = oi.FloatingRateBond(
    "SOFR", oi.Schedule(date(2026, 4, 15), date(2028, 4, 15), "3M", calendar="US-GOVT"),
    spread=0.004, lookback=5, calendar="US-GOVT",
)
print(note.price(rates).clean_price)
```

A lookback on a first period that starts within days needs published rates.

## Price deposits, forward rate agreements and futures

```python
deposit = oi.Deposit.from_tenor(
    "3M", index="ESTR", trade_date=start, fixed_rate=0.021, notional=1_000_000
)
fra = oi.Fra(
    "EURIBOR-6M", trade_date=start, months=1, fixed_rate=0.02, notional=1_000_000,
    discount_curve="ESTR",
)
print(deposit.price(euros).npv, fra.price(euros).settlement_amount)

# Ten SOFR futures sold at 96.40. Each contract is worth 2,500 per point, which is
# a notional of 1,000,000.
sold = oi.RateFuture("SOFR", "2026-06", notional=-10_000_000, traded_price=96.40)
print(sold.price(rates).price, sold.price(rates).npv)
```

All of these also have `quote_sensitivities`.

## Price a book

`price_many` uses every core and returns a NumPy array:

```python
book = [
    oi.OvernightSwap.from_tenor(f"{years}Y", trade_date=today, fixed_rate=0.03)
    for years in range(1, 31)
]
print(oi.price_many(book, market).sum())
```

A book can mix every kind of instrument, as long as the market has their curves:

```python
mixed = [euribor_swap, deposit, fra]
print(oi.price_many(mixed, euros))
```

## Move several curves together

`scenarios` also takes a dictionary with one array for each curve. Row `i` of each
array makes up scenario `i`. Here every quote moves up in parallel, first on both
curves and then on €STR alone:

```python
shifts = np.linspace(-0.01, 0.01, 21)[:, None]
rows = {
    name: np.array(list(euros.quotes(name).values())) + shifts
    for name in ("ESTR", "EURIBOR-6M")
}
together = oi.scenarios(euribor_swap, euros, rows)
discounting = oi.scenarios(euribor_swap, euros, "ESTR", rows["ESTR"])
print(together[-1] - together[0], discounting[-1] - discounting[0])
```

Add up the sensitivities to get the first-order effect of the same move:

```python
total = sum(
    sum(euribor_swap.quote_sensitivities(euros, name).values())
    for name in ("ESTR", "EURIBOR-6M")
)
small = {name: row[10] + np.array([[-1e-6], [1e-6]]) for name, row in rows.items()}
down, up = oi.scenarios(euribor_swap, euros, small)
assert abs((up - down) / 2e-6 - total) < 1e-5 * abs(total)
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
