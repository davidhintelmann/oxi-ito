# Tutorial

This walks through one €STR overnight indexed swap: building the curve, pricing,
scenarios and risk. Later sections cover other currencies, several curves, bonds,
money market instruments and options.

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
    .with_ois_curve("ESTR", {"1Y": 0.0201, "5Y": 0.0229, "10Y": 0.0256, "20Y": 0.0272}, payment_lag=1)
    .with_term_curve(
        "EURIBOR-6M",
        {"DEP-6M": 0.0213, "FRA-1X7": 0.0214, "2Y": 0.0223, "5Y": 0.0245, "10Y": 0.0271,
         "20Y": 0.0285},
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

## Price caps and floors

A cap pays what a floating rate exceeds its strike by, in each of several periods. A floor pays
what the rate falls short of its strike by. The market needs volatilities of the rate:

```python
capped = euros.with_caplet_volatility(
    "EURIBOR-6M", {date(2027, 3, 16): 0.0072, date(2029, 3, 16): 0.0080, date(2036, 3, 16): 0.0074}
)
cap = oi.CapFloor.from_tenor(
    "5Y", index="EURIBOR-6M", trade_date=start, cap=0.03, notional=1_000_000,
    discount_curve="ESTR",
)
value = cap.price(capped)
print(value.npv, value.vega * 1e-4)
for caplet in value.caplets:
    print(caplet.start, caplet.forward, caplet.npv)
```

These volatilities are normal: they measure absolute moves of the rate, so 0.0080 is 80 basis
points in a year. Quotes of relative moves are `kind="lognormal"`, with a `shift` if rates can be
negative. Volatilities can also depend on the strike, as `{date: {strike: volatility}}`. Each one
belongs to the rate of one period. For volatilities of whole caps, as markets quote them, see
[below](#use-quotes-for-whole-caps).

Give `floor` for a floor, or both strikes for a collar, which is a cap bought and a floor sold. A list gives each period its own strike, as in `cap=[0.03, 0.03, 0.035, 0.035]` for two years
of 6-month periods.

On an overnight index, each period pays on the average of its rates:

```python
floor = oi.CapFloor.from_tenor(
    "2Y", index="ESTR", trade_date=start, floor=0.02, notional=1_000_000, payment_lag=1
)
averaged = euros.with_caplet_volatility("ESTR", 0.0075)
print(floor.price(averaged).npv, floor.quote_sensitivities(averaged, "ESTR"))
```

That average becomes known bit by bit, so its volatility falls to zero during each period. If your
volatilities already take this into account, pass `whole_periods=True`. Caps on SOFR typically pay
two business days after each period: pass `payment_lag=2`. Swaps usually pay after one day on €STR and
CORRA, none on SONIA, and two on SARON and TONA.

The volatility at which a cap has a given price:

```python
print(cap.implied_volatility(capped, value.npv))
print(cap.implied_volatility(capped, value.npv, kind="lognormal", shift=0.02))
```

This is the volatility as quoted for a whole cap. On overnight rates it ignores that the average
becomes known bit by bit, so it is lower than the volatility of the rate before each period. Pass
`whole_periods=False` for that one:

```python
price = floor.price(averaged).npv
print(floor.implied_volatility(averaged, price))
print(floor.implied_volatility(averaged, price, whole_periods=False))  # 0.0075
```

### Use quotes for whole caps

Markets quote one volatility for all periods of a cap. Give these quotes by length, and the
volatilities of single periods are solved from them:

```python
quoted = euros.with_cap_quotes(
    "EURIBOR-6M", {"1Y": 0.0062, "2Y": 0.0071, "5Y": 0.0078}, discount_curve="ESTR"
)
print(quoted.caplet_volatilities("EURIBOR-6M"))
print(cap.price(quoted).npv, cap.volatility_sensitivities(quoted))
```

A single number for a length is a quote at the money. For a smile, give a dictionary by strike, such
as `{"5Y": {0.02: 0.0081, "ATM": 0.0078, 0.04: 0.0083}}`. Other arguments describe the quoted caps,
and have the same names and defaults as in `CapFloor.from_tenor`.

The periods that a cap adds to the next shorter one share one volatility. Each cap therefore returns
its quote, also after a change of a curve, when volatilities are solved again. A quote that no
volatility fits is an error that names it. Others that differ a lot from their neighbours are used,
and you can list them:

```python
print(quoted.unusual_cap_quotes("EURIBOR-6M"))  # []
```

Unusual does not mean wrong: volatility can truly drop after a meeting of a central bank.

On overnight rates, a quote is taken to hold until the end of each period. This is documented for
SOFR only. [Sources](https://github.com/davidhintelmann/oxi-ito/blob/main/docs/SOURCES.md#check-a-quote-for-a-cap-on-overnight-rates)
says how to check it with a quote of your own. If quotes already allow for the rates that become known
during a period, pass `falling_quotes=True`.

## Price swaptions

A swaption is an option to enter a swap on one date. The market needs volatilities of swap rates, by
time to expiry and length of the swap:

```python
at_the_money = {
    "1Y": {"5Y": 0.0078, "10Y": 0.0075},
    "5Y": {"5Y": 0.0074, "10Y": 0.0071},
}
swaps = euros.with_swaption_volatility("EURIBOR-6M", at_the_money)
payer = oi.Swaption.from_tenors(
    "2Y", "7Y", index="EURIBOR-6M", trade_date=start, fixed_rate=0.03, notional=1_000_000,
    discount_curve="ESTR",
)
value = payer.price(swaps)
print(value.npv, value.forward, value.delta * 1e-4, value.vega * 1e-4)
```

The holder of this one can pay 3% for seven years, starting in two. Pass `receive_fixed=True` for the right
to receive it, and a negative `notional` if the option was sold. `payer.at_the_money(swaps)` has the
forward rate as its strike. For a swap with other terms, such as a spread, build the swap first:

```python
expiry, first_day = oi.Swaption.dates("2Y", index="EURIBOR-6M", trade_date=start)
later_swap = oi.TermSwap.from_tenor(
    "7Y", index="EURIBOR-6M", start=first_day, fixed_rate=0.03, spread=0.001,
    discount_curve="ESTR",
)
print(oi.Swaption(later_swap, expiry=expiry, settlement="cash").price(swaps).npv)
```

`settlement` is "delivery", "cash" for the value of the swap, or "par_yield" for the formula that was
usual in euros until November 2018. The first two have the same value.

Volatilities at other strikes are often quoted as differences to the one at the money, by the distance
of the strike from the forward rate in basis points:

```python
smiles = {"5Y": {"10Y": {"ATM-100": 0.0009, "ATM-50": 0.0004, "ATM+50": 0.0002, "ATM+100": 0.0005}}}
smiling = euros.with_swaption_volatility("EURIBOR-6M", at_the_money, smiles=smiles)
print(payer.price(smiling).volatility)
print(payer.quote_sensitivities(smiling, "ESTR"), payer.volatility_sensitivities(smiling))
```

Such a volatility moves with the forward rate. `quote_sensitivities` includes this, while `delta`
holds the volatility fixed.

Dealers often quote a premium that is paid when the swap starts. That is `value.forward_premium`. For
the volatility of a quoted one, discount it first:

```python
premium = value.forward_premium * swaps.discount("ESTR", payer.start)
print(payer.implied_volatility(swaps, premium))
```

## Model smiles with SABR

Quotes cover a few strikes. A SABR model draws a smooth smile through them, with four numbers: `alpha`
for its level, `nu` for its bend, `rho` for its tilt, and `beta`, which you choose. Fit one to a smile:

```python
quotes = {0.005: 0.0083, 0.015: 0.0076, 0.025: 0.0074, 0.035: 0.0077, 0.05: 0.0087}
fit = oi.fit_sabr(quotes, forward=0.026, years=5, beta=0.5, shift=0.03)
print(fit.model, fit.largest_error)
print(fit.model.smile(0.026, [0.01, 0.02, 0.03], 5))
```

Rates in the model cannot fall below `-shift`. With `beta=0` and normal volatilities there is no lower
limit.

Fit all smiles of a market, and price with the models:

```python
fitted = smiling.fit_sabr_swaptions("EURIBOR-6M", beta=0.5, shift=0.03, discount_curve="ESTR")
for swap_name, report in fitted.smiles.items():
    print(swap_name, report.model, report.largest_error)
print(payer.price(fitted.market).npv)
```

Quotes at the money are returned exactly. `fit_sabr_caps` does the same for caps. You can also give
models of your own to `with_swaption_volatility` and `with_caplet_volatility`, in place of numbers.
Sensitivities to volatility quotes are then those to `ALPHA`, `NU`, `RHO`, and `SHIFT`, which is
added to every volatility.

The formula behind SABR volatilities is an approximation. At low strikes and over long times it can
imply that some rates have a probability below zero, which would allow arbitrage. Each report says where.
A narrow range just above the lowest possible rate is usual, and matters only for strikes near it. In
this example the range is wide:

```python
low_rates = oi.Sabr(alpha=0.033, beta=0.5, nu=0.35, rho=-0.2)
print(low_rates.negative_probabilities(0.03, 15))  # lowest strike, highest strike, probability
```

With `grid=True`, for a model or a fit, volatilities come from the distribution of the rate instead. It has
no such strikes and is closer to the model, but takes about a millisecond for each rate. Over 10 years
and more, both are still some basis points off the model itself. Fitted parameters make up for that
near the quotes, but do not use them in another model.

## Move the whole curve with Hull-White

SABR describes one rate at a time. A Hull-White model moves the whole curve at random, so that options
on different swaps are valued together. It has a `volatility`, and a `reversion` that says how much less
rates far ahead move than those close by. Fit it to options that the market has volatilities for:

```python
hedges = [
    oi.Swaption.from_tenors(
        expiry, length, index="EURIBOR-6M", trade_date=start, discount_curve="ESTR"
    ).at_the_money(swaps)
    for expiry, length in [("1Y", "9Y"), ("3Y", "7Y"), ("5Y", "5Y")]
]
report = oi.fit_hull_white(hedges, swaps, reversion=0.03, volatility="by_expiry")
print(report.model, report.largest_error)
```

With `volatility="by_expiry"`, volatility changes on each expiry and all quotes are usually fitted
exactly. Without it there is one volatility, and the reversion is fitted too unless you give it.
`report.uncertainty(0.0001)` says how far parameters move if quotes are wrong by a basis point. That is
often a lot for the reversion, which is why many desks choose it.

The model then values options, with exact sensitivities:

```python
model = report.model
worth = model.price(payer, swaps)
print(worth.npv, worth.delta * 0.0001, worth.vega * 0.0001)
print(model.quote_sensitivities(payer, swaps, "ESTR"))
```

It has hardly any smile, so it fits one strike for each swap.

A `BermudanSwaption` can be exercised on several dates, each time into the rest of the swap. Fit the
model to `europeans`, which are the options with only one of the dates:

```python
later_swap = oi.TermSwap.from_tenor(
    "5Y", index="EURIBOR-6M", start=date(2027, 3, 18), fixed_rate=0.027, notional=1e6,
    discount_curve="ESTR",
)
bermudan = oi.BermudanSwaption.before_each_period(later_swap, days=2)
report = oi.fit_hull_white(bermudan.europeans, swaps, reversion=0.03, volatility="by_expiry")
worth = report.model.price(bermudan, swaps)
best = max(option.price(swaps).npv for option in bermudan.europeans)
print(worth.npv, "of which", worth.npv - best, "for the choice of date")
```

That part depends mostly on the reversion, so price with a few values of it.

The model also values bonds that can end early. `calls` has the prices at which the issuer can buy
the bond back, and `puts` those at which the holder can sell it back, without accrued interest:

```python
years = oi.Schedule(date(2025, 9, 15), date(2033, 9, 15), step="1Y")
plain = oi.Bond.fixed_rate(0.04, years, discount_curve="ESTR")
calls = {date(year, 9, 15): 100.0 for year in range(2028, 2033)}
callable_bond = oi.CallableBond(plain, calls=calls, notice_days=30)
worth = model.price(callable_bond, swaps)
print(worth.clean_price, worth.plain_clean_price, worth.duration, worth.convexity)
print(model.option_adjusted_spread(callable_bond, swaps, 101.0) * 10_000, "basis points")
```

The last line is the spread over the curve that a clean price of 101 offers, after allowing for the
calls. The model describes interest rates only: an issuer whose own credit improves calls earlier.

Futures pay gains every day, so their rates lie above forward rates. The model says by how much, for
`RateFuture` and for curves that are solved from futures:

```python
december = oi.RateFuture("ESTR", "2028-12")
print(model.futures_convexity(december, swaps) * 10_000, "basis points")
```

## Stress options on interest rates

`scenarios` also moves whole curves and volatilities of rates. Entry `i` of every list makes up
scenario `i`:

```python
stressed = oi.scenarios(
    payer, swaps,
    curve_shifts={"ESTR": [0.0, 0.01, 0.01], "EURIBOR-6M": [0.0, 0.01, 0.01]},
    swaption_volatility_shifts={"EURIBOR-6M": [0.0, 0.0, 0.002]},
)
print(stressed - stressed[0])
```

For caps and floors, use `caplet_volatility_shifts`. `swaption_volatility_quotes` and
`caplet_volatility_quotes` replace quotes one by one instead.

`rate_ladder` does this for every pair of a move of rates and a move of volatility. All curves of the
market move unless you name some with `curves`:

```python
rate_shifts = np.array([-0.01, -0.005, 0.0, 0.005, 0.01])
print(oi.rate_ladder(payer, swaps, rate_shifts, [-0.001, 0.0, 0.001]).round())
print(oi.rate_ladder(cap, quoted, rate_shifts, measure="delta").round())
```

Volatilities at each strike and quotes for whole caps stay as they are when rates move. Swaption
volatilities given by distance from the forward rate move with it.

Bermudan swaptions and callable bonds need a `model`. Give a function that fits one, and it is fitted
again in every scenario, so that moves of volatility count:

```python
def fit(market):
    return oi.fit_hull_white(
        bermudan.europeans, market, reversion=0.03, volatility="by_expiry"
    )

print(oi.rate_ladder(bermudan, swaps, rate_shifts, [0.0, 0.001], model=fit).round())
print(oi.rate_ladder(callable_bond, swaps, rate_shifts, model=model).round(2))  # one model
```

## Price options

An option names its underlying. The market holds the spot price, how the underlying
grows and its volatility:

```python
shares = rates.with_underlying(
    "ACME", 100.0, discount_curve="SOFR", dividend_yield=0.01, volatility=0.25
)
call = oi.EuropeanOption("ACME", "call", strike=105, expiry=date(2027, 3, 19), quantity=10)
worth = call.price(shares)
print(worth.npv, worth.delta, worth.gamma)
print(worth.vega * 0.01, "per point of volatility")
print(worth.theta / 365, "per day")
print(call.quote_sensitivities(shares, "SOFR"))
```

`with_spot` and `with_volatility` return a new market, as `with_quote` does.
Volatility can differ by expiry:

```python
by_expiry = shares.with_volatility(
    "ACME", {date(2026, 6, 19): 0.31, date(2026, 12, 18): 0.28, date(2027, 6, 18): 0.27}
)
print(by_expiry.volatility("ACME", date(2027, 3, 19)))
print(call.price(by_expiry.with_spot("ACME", 98.0)).npv)
```

It can also differ by strike. Each expiry has its own strikes, joined by straight lines
in variance, or by a smooth curve with `strikes="cubic"`:

```python
smiles = shares.with_volatility("ACME", {
    date(2026, 12, 18): {80: 0.33, 100: 0.28, 120: 0.25},
    date(2027, 6, 18): {70: 0.34, 100: 0.27, 130: 0.24},
})
print(call.price(smiles).npv)
print(call.volatility_sensitivities(smiles))   # one entry per quote
print(smiles.volatility_arbitrage("ACME"))     # empty: these quotes are consistent
```

Beyond the first and last strike, the smile goes on for a while and levels off.

Quotes from a real market can contradict each other, because some are old or far from the
last trade. `with_arbitrage_removed` changes them as little as possible until they agree:

```python
wrong = smiles.with_volatility_quote("ACME", "2027-06-18 100", 0.20)
print(wrong.volatility_arbitrage("ACME"))
repaired = wrong.with_arbitrage_removed("ACME")
before, after = (m.volatility_quotes("ACME") for m in (wrong, repaired))
print({label: after[label] - before[label] for label in before})
```

A large change is a reason to look at the quote.

Greeks keep the volatility at the option's strike as it is when the spot price moves, unless
the volatility is a `Heston` model.

For a model of your own, give a function of the years to expiry and the strike:

```python
def skew(years, strike):
    return 0.25 + 0.01 * years - 0.1 * np.log(strike / 100)

print(call.price(shares.with_volatility("ACME", skew)).npv)
```

`implied_volatility` finds the volatility behind a price, for one option bought:

```python
print(call.implied_volatility(shares, 9.5))
```

For option chains, `black_price` and its inverse `black_volatility` work on NumPy
arrays. They take a forward instead of a spot price:

```python
expiry = date(2027, 3, 19)
strikes = np.arange(80.0, 125.0, 5.0)
kinds = np.where(strikes < 100, "put", "call")
years = oi.year_fraction(shares.as_of, expiry, "ACT/365F")
market_inputs = (shares.forward("ACME", expiry), strikes)
prices = oi.black_price(
    kinds, *market_inputs, 0.25, years, shares.discount("SOFR", expiry)
)
implied = oi.black_volatility(
    kinds, prices, *market_inputs, years, shares.discount("SOFR", expiry)
)
assert np.allclose(implied, 0.25)
```

Prices that no volatility gives come back as NaN.

### Let the volatility itself be random

In a `Heston` model the variance of the price moves at random, usually up when the price falls.
That explains smiles at all expiries with five numbers. Variances are squares of volatilities per
year: 0.04 is 20%.

```python
model = oi.Heston(
    initial_variance=0.06,
    mean_reversion=1.5,
    long_term_variance=0.07,
    volatility_of_variance=0.6,
    correlation=-0.7,
)
random = shares.with_volatility("ACME", model)
print(call.price(random).npv)
print(random.volatility("ACME", date(2027, 3, 19), 80), "at a strike of 80")
print(call.volatility_sensitivities(random))   # one entry per parameter
```

Sudden moves are added by `jumps`, which makes it the model of Bates:

```python
crashes = oi.Jumps(per_year=0.2, mean=-0.15, deviation=0.1)
jumpy = random.with_volatility("ACME", oi.Heston(
    initial_variance=0.05,
    mean_reversion=1.5,
    long_term_variance=0.06,
    volatility_of_variance=0.5,
    correlation=-0.6,
    jumps=crashes,
))
print(call.price(jumpy).npv)
```

`fit_heston` finds the model that fits the volatilities in a market best, by strike or by delta:

```python
quoted = shares.with_volatility("ACME", {
    date(2026, 6, 19): {80: 0.36, 90: 0.315, 100: 0.275, 110: 0.25, 120: 0.24},
    date(2026, 12, 18): {70: 0.36, 85: 0.315, 100: 0.278, 115: 0.252, 130: 0.24},
    date(2027, 12, 17): {60: 0.345, 80: 0.305, 100: 0.279, 120: 0.26, 150: 0.245},
})
fit = quoted.fit_heston("ACME")
print(fit.model)
print(fit.error, fit.largest_error)            # 0.001 is 0.1 percentage points
for quote in fit.quotes[:3]:
    print(quote)
print(call.price(fit.market).npv, call.price(quoted).npv)
```

Different parameters can give nearly the same volatilities, most of all mean reversion and the
volatility of variance. The report shows how far each could be off if quotes were only right
within, say, 0.2 percentage points, and which ones cannot be told apart:

```python
print(fit.uncertainty(0.002))
print(fit.correlations["MEAN REVERSION", "VOLATILITY OF VARIANCE"])   # near 1: only together
print(fit.at_limits)                           # empty: no limit is in the way
```

If a parameter is uncertain, fix it or keep it in a range, so that it does not jump from one day
to the next:

```python
steady = quoted.fit_heston("ACME", limits={"mean_reversion": 2.0, "correlation": (-0.9, 0.0)})
print(steady.model, steady.error)
```

`weights="vega"` lets errors count about as they change prices, and a function of expiry and
strike gives weights of your own. `jumps=True` fits short expiries better, with three more
parameters to determine. `start=yesterday.model` saves time.

Options with barriers or early exercise are valued by finite differences in the price and its
variance, without being told to. `MonteCarlo`, described [below](#use-simulation), values
averages, highest and lowest prices, whole paths and several underlyings:

```python
early = oi.AmericanOption("ACME", "put", strike=100, expiry=date(2027, 3, 19))
print(early.price(random))
knocked = oi.BarrierOption("ACME", "call", "out", strike=100, expiry=date(2027, 3, 19), upper=130)
print(knocked.price(random).npv)

months = [date(2026, m, 15) for m in range(4, 13)]
average = oi.AsianOption("ACME", "call", strike=100, expiry=months[-1], dates=months)
value = oi.MonteCarlo().price(average, random)
print(value.npv, value.standard_error)
```

Keep in mind:

- European options, digital options and variance swaps are worth exactly what the model says.
  Finite differences and simulation, which other options need, do not take jumps and raise an
  `UnsupportedError`.
- With cash dividends, the model describes the price without the known value of those up to an
  option's expiry, as volatilities by strike do.
- Greeks belong to the model too. Delta keeps the variance as it is, so the smile moves with the
  spot price. Vega is for one shift in the square roots of both variances, as
  `with_volatility_shift` makes it.
- Without `MonteCarlo`, options on several underlyings and those paid in another currency only
  take a volatility at their strike or forward from the model.
- Finite differences are within 0.005 for a price of 100, or 0.01 for American and barrier
  options. They are less exact if the variance is mostly near zero, which is when `2 *
  mean_reversion * long_term_variance / volatility_of_variance**2` is below about 0.2, and
  strongly correlated with the price. In an extreme case (0.04 and -0.9), they are 0.01 off after
  a year and up to 0.05 after four. Compare a finer grid then. Simulated deltas with early exercise
  can be 0.02 off in such models.

### Match every quote and still let volatility move

A model with five parameters misses some quotes, while local volatility matches all of them but
lets volatility move only with the price. `with_random_variance` joins both (stochastic local
volatility). European options keep the value that the quotes give them, and the model says how
volatility moves:

```python
quoted = shares.with_volatility("ACME", {
    date(2026, 6, 19): {80: 0.36, 90: 0.315, 100: 0.275, 110: 0.25, 120: 0.24},
    date(2026, 12, 18): {70: 0.36, 85: 0.315, 100: 0.278, 115: 0.252, 130: 0.24},
    date(2027, 12, 17): {60: 0.345, 80: 0.305, 100: 0.279, 120: 0.26, 150: 0.245},
}, strikes="cubic")
model = quoted.fit_heston("ACME").model
mixed = quoted.with_random_variance("ACME", model, mixing=0.6)
print(call.price(mixed).npv, call.price(quoted).npv)      # the same

for mixing in (0.0, 0.5, 1.0):
    trial = quoted.with_random_variance("ACME", model, mixing=mixing)
    print(mixing, knocked.price(trial).npv)
```

`mixing` is the share of the model's volatility of variance to use. 0 is local volatility, and 1
takes nearly all moves of volatility from the model. European options do not depend on it, so
choose it by the quotes of barrier options or touches.

Options with barriers or early exercise use finite differences by themselves. `MonteCarlo` takes
all others. Its steps add an error of about 0.01 for a price of 100, which more `steps_per_year`
reduce. Use `strikes="cubic"` with it, as here: straight lines bend at every quote, which simulated
steps follow less well, and values can then be 0.02 to 0.05 too high. The error is also much larger if the model hardly fits the quotes and its variance is mostly
close to zero. To check, simulate a European option and compare it with its price.

## Price other kinds of options

American options can be exercised on any day, as most options on single shares can.
`implied_volatility` turns their prices into volatilities:

```python
american = oi.AmericanOption("ACME", "put", strike=110, expiry=date(2027, 3, 19))
print(american.price(shares).npv, american.implied_volatility(shares, 15.0))
```

A digital option pays an amount, or the underlying, if the price ends beyond the strike.
Its value follows the slope of a smile, as that of a narrow call spread would:

```python
digital = oi.DigitalOption("ACME", "call", strike=110, expiry=date(2027, 3, 19), payout=100)
print(digital.price(shares).npv, digital.price(smiles).npv)
```

A barrier option starts or ends when the price touches a level. Give a `lower` barrier, an
`upper` one, or both. A rebate is paid if the option ends, or never starts:

```python
knock_out = oi.BarrierOption(
    "ACME", "call", "out", strike=100, expiry=date(2027, 3, 19), lower=80, rebate=2
)
at_the_close = oi.BarrierOption(
    "ACME", "call", "out", strike=100, expiry=date(2027, 3, 19), lower=80, rebate=2,
    watched="daily",
)
print(knock_out.price(shares).npv, at_the_close.price(shares).npv)
```

A touch option pays if a barrier is touched, or if none is:

```python
stays_inside = oi.TouchOption(
    "ACME", "no_touch", expiry=date(2026, 9, 18), lower=75, upper=130, payout=100
)
print(stays_inside.price(shares).npv)
```

An Asian option pays on the average price over some dates. Tell the market about the prices
on dates that have passed:

```python
expiry = date(2026, 12, 18)
last_weeks = oi.Calendar("NYSE").business_days(date(2026, 11, 2), expiry)
asian = oi.AsianOption("ACME", "call", strike=100, expiry=expiry, dates=last_weeks)
print(asian.price(shares).npv)

monthly = [date(2026, 2, 27), date(2026, 3, 31), date(2026, 4, 30)]
running = oi.AsianOption("ACME", "call", strike=100, expiry=monthly[-1], dates=monthly)
print(running.price(shares.with_past_prices("ACME", {date(2026, 2, 27): 97.2})).npv)
```

A lookback option pays on the highest or lowest price. Without a strike, a call buys at the
lowest price and a put sells at the highest. `extreme` is the best price so far:

```python
new = oi.LookbackOption("ACME", "call", expiry=expiry)
old = oi.LookbackOption("ACME", "call", expiry=expiry, extreme=91.5, watched="daily")
print(new.price(shares).npv, old.price(shares).npv)
```

A variance swap pays the variance of daily returns less the square of its strike. Its fair
strike follows from the options at all strikes:

```python
days = oi.Calendar("NYSE").business_days(shares.as_of, expiry)
swap = oi.VarianceSwap("ACME", strike=0.28, dates=days, vega_notional=10_000)
print(swap.fair_strike(smiles), swap.price(smiles).npv)
```

Later on, `with_past_prices` supplies the closes so far, and `realised_volatility` shows
what they add up to.

Options cannot tell you everything about variance. What a cap is worth depends on how much
variance itself moves, and a crash realises more variance than options pay for. You can put
in your own numbers for both, or replace the options by a level quoted in the market:

```python
capped = oi.VarianceSwap("ACME", strike=0.28, dates=days, cap=0.7, volatility_of_variance=1.0)
crash = oi.VarianceSwap("ACME", strike=0.28, dates=days, jumps=(-0.2, 0.1))
quoted = oi.VarianceSwap("ACME", strike=0.28, dates=days, quoted_volatility=0.29)
print([s.fair_strike(smiles) for s in (swap, capped, crash, quoted)])
```

`jumps=(-0.2, 0.1)` means a fall by a fifth, once in ten years on average.

Keep in mind:

- Asian options use one strike of a smile for each date, and lookback options one in all.
  Local volatility (below) uses the whole smile. For lookbacks that can matter a lot.
- A variance swap uses the whole smile, and is sensitive to its far ends.
- On a share with cash dividends, the fall on an ex-date does not count as variance. For an
  index, where it usually does, pass `dividends="included"`.
- Barrier and touch options use one volatility, that of the strike or the barrier. With a
  pronounced smile, market prices differ, and local volatility (below) is a better guide.
- They do not know past prices. If a barrier was touched before today, a knock-in is now
  a `EuropeanOption` and a knock-out is over.
- Barriers watched daily are approximate, most of all when the price is within a day's
  move of one. `finite_differences=oi.FiniteDifferences()` looks at the real days instead.

## Combine several underlyings

Options on several underlyings need the correlations between them, which belong to the
market. Correlations that contradict each other are an error:

```python
three = shares
for name, spot, volatility in [("BOLT", 80.0, 0.35), ("CORE", 120.0, 0.2)]:
    three = three.with_underlying(name, spot, discount_curve="SOFR", volatility=volatility)
three = three.with_correlations(
    {("ACME", "BOLT"): 0.6, ("ACME", "CORE"): 0.5, ("BOLT", "CORE"): 0.3}
)
```

A basket pays on a weighted sum of prices, a spread option on the difference between two, and
a rainbow option on the best or the worst:

```python
year = date(2027, 3, 19)
basket = oi.BasketOption(
    {"ACME": 0.4, "BOLT": 0.25, "CORE": 0.35}, "call", strike=100, expiry=year
)
spread = oi.SpreadOption("CORE", "ACME", "call", strike=10, expiry=year)
worst = oi.RainbowOption("ACME", "BOLT", "put", pick="worst", strike=75, expiry=year)

value = basket.price(three)
print(value.npv, value.delta["ACME"], value.correlation["ACME", "BOLT"])
print(oi.price_many([basket, spread, worst], three))
```

An option can also be paid in another currency at a fixed rate, which is called a quanto. The
market then needs the exchange rate, with its volatility and its correlation with the
underlying:

```python
both = shares.with_ois_curve("ESTR", {"1Y": 0.0201, "5Y": 0.0229})
both = both.with_fx("EURUSD", 1.17, base_curve="ESTR", quote_curve="SOFR", volatility=0.075)
both = both.with_correlation("ACME", "EURUSD", -0.2)

# One euro for each dollar that ACME is above 100.
in_euros = oi.EuropeanOption(
    "ACME", "call", strike=100, expiry=year, paid_in="EUR", fx="EURUSD"
)
print(in_euros.price(both).npv, in_euros.quanto_risk(both).fx_vega)
```

`AmericanOption` and `BarrierOption` take the same arguments. `fx_rate` is the fixed rate, in
units of the currency paid for one of the underlying's.

Keep in mind:

- Baskets and spreads are approximations. For prices near 100 and standard deviations up to
  60% at expiry, they are within 0.0005 of an independent method. `method="kirk"` and
  `"bjerksund-stensland"` are much faster for spreads, and usually within a few hundredths.
- Each underlying has one volatility: at its forward for baskets and spreads, and at the
  strike for rainbows. `volatility_strikes` changes that. No such choice captures a whole
  smile.
- Underlyings with cash dividends need volatilities by strike here.
- Correlations are hard to observe and change over time, so look at `value.correlation`.

## Use finite differences

Some options have no formula and are valued on a grid of prices and dates. A Bermudan
option, which can be exercised on some dates, is one:

```python
quarterly = [date(2026, 6, 19), date(2026, 9, 18), date(2026, 12, 18), date(2027, 3, 19)]
bermudan = oi.BermudanOption("ACME", "put", strike=110, exercise_dates=quarterly)
print(bermudan.price(shares).npv)
```

Give an underlying `cash_dividends` by ex-dividend date, and the price is expected to drop
by each amount on its date. All its options then use a grid by themselves:

```python
paying = rates.with_underlying(
    "ACME", 100.0, discount_curve="SOFR", volatility=0.25,
    cash_dividends={date(2026, 5, 14): 0.8, date(2026, 8, 13): 0.8, date(2026, 11, 12): 0.8},
)
print(oi.AmericanOption("ACME", "call", strike=95, expiry=date(2026, 12, 18)).price(paying).npv)
```

The exceptions are variance swaps, and Asian options with volatilities by strike, which
still have a formula.

For a payoff of your own, write a function of an array of prices. It is called a few
times for each value, not once per price, so it costs little: a put written this way takes
less than 10% longer than the built-in one on the same grid. Name the prices at which it bends or
jumps in `bends`. A payoff of straight lines between them then has exactly the value of a
built-in option:

```python
def butterfly(prices):
    return np.maximum(10 - np.abs(prices - 100), 0)

option = oi.PayoffOption(
    "ACME", butterfly, expiry=date(2026, 12, 18), bends=[90, 100, 110], exercise="american"
)
print(option.price(shares).npv)
```

`exercise` can also be a list of dates.

Any option takes `finite_differences`, which sets the size of the grid and can turn on
**local volatility**. Volatility then depends on the price and the date in the one way
that agrees with the whole surface, by Dupire's formula. This matters for barriers, whose
value depends on more than one strike:

```python
smooth = shares.with_volatility("ACME", {
    date(2026, 12, 18): {80: 0.33, 100: 0.28, 120: 0.25},
    date(2027, 6, 18): {70: 0.34, 100: 0.27, 130: 0.24},
}, strikes="cubic")
terms = {"strike": 100, "expiry": date(2027, 3, 19), "lower": 80}
one_volatility = oi.BarrierOption("ACME", "call", "out", **terms)
local = oi.BarrierOption(
    "ACME", "call", "out", finite_differences=oi.FiniteDifferences(local_volatility=True), **terms
)
print(one_volatility.price(smooth).npv, local.price(smooth).npv)
```

Keep in mind:

- With the default 200 prices and 200 steps, values of options up to about a year are within
  a few thousandths for a price of 100. `FiniteDifferences(prices=800, steps=800)` is about
  ten times more accurate and about ten times slower.
- Local volatility needs quotes without arbitrage, and is an error otherwise. See
  `with_arbitrage_removed` above. Use `strikes="cubic"`, because straight lines bend at every
  quote, and a sharp bend can put prices there a point of volatility off. In simulation, even
  slight bends make values 0.02 to 0.05 too high near quotes for a price of 100.
- With cash dividends, volatilities by strike are read as options are quoted: by Black's
  formula on the forward. One volatility for all strikes is that of the share price
  itself, which gives slightly higher option values.

## Use simulation

`MonteCarlo` values an option as the average of what it pays on many simulated paths. Every
value has a standard error, which says how far it may be off by chance:

```python
option = oi.EuropeanOption("ACME", "call", strike=105, expiry=date(2026, 12, 18))
value = oi.MonteCarlo(paths=65_536, seed=1).price(option, shares)
print(value.npv, value.standard_error, option.price(shares).npv)
```

You can ask for an accuracy instead. The number of paths then doubles until it is reached, up
to `paths`:

```python
print(oi.MonteCarlo(standard_error=0.001, paths=2**22).price(option, shares))
```

Keep in mind:

- A seed always gives the same value, to the last bit, on every platform and for any number
  of threads. Use another seed for an independent value.
- Paths come from Sobol points, whose error is many times smaller than that of random numbers.
  Their value is within one standard error two times out of three and within two about 9 times
  out of 10. `method="random"` uses random numbers.
- The standard error covers chance only. With `local_volatility=True` or a `Heston` model, the length of the steps
  adds an error, usually below 0.01 for a price of 100. `steps_per_year` reduces it.
- Barriers and lookback prices must be watched daily or on given dates.

Some options have no other method. Without a strike, an Asian option takes the average as the
strike of the price at expiry. A rainbow option can depend on more than two prices:

```python
simulate = oi.MonteCarlo()
average_strike = oi.AsianOption("ACME", "call", expiry=last_weeks[-1], dates=last_weeks)
print(simulate.price(average_strike, shares).npv)

best = oi.RainbowOption.of_many(
    ["ACME", "BOLT", "CORE"], "call", pick="best", strike=100, expiry=year
)
print(simulate.price(best, three).npv)
```

Barriers, touches and lookbacks can be watched on dates of your choice, by simulation or by
finite differences:

```python
quarters = [date(2026, 6, 18), date(2026, 9, 18), date(2026, 12, 18), year]
watched = oi.BarrierOption(
    "ACME", "call", "out", strike=100, expiry=year, lower=80, watched=quarters
)
print(simulate.price(watched, shares).npv, watched.price(shares).npv)
```

With `local_volatility=True`, baskets take the whole smile of every underlying into account:

```python
print(oi.MonteCarlo(local_volatility=True, paths=16_384).price(basket, three).npv)
```

`PathOption` pays by a function of your own on whole paths. It gets an array with a row for each
path and a column for each date, and returns one amount for each path:

```python
def cliquet(prices):
    """Pays each quarter's return, between 0 and 5%, on 100."""
    returns = prices[:, 1:] / prices[:, :-1] - 1
    return 100 * np.clip(returns, 0, 0.05).sum(axis=1)

own = oi.PathOption("ACME", cliquet, dates=[shares.as_of, *quarters], expiry=year)
print(simulate.price(own, shares).npv)
```

With a list of underlyings, the array has a third axis for them, in the order of the list. The
function gets up to 1,024 paths at once, so write it with NumPy operations on the whole array.
It then takes less than twice as long as a built-in option.

`greeks=True` also finds Greeks, each with its own standard error:

```python
value = oi.MonteCarlo(greeks=True).price(basket, three)
print(value.greeks.delta, value.greek_errors.delta, value.greeks.rho)
```

They are exact up to chance for payoffs that do not jump. For digital, barrier and touch options
and all of `PathOption`, they are less exact, most of all gamma: use more paths, and look at
`greek_errors`. There is no theta. For that, or for any other change, value the option in the
other market with the same seed, so that both values have the same chance in them.

## Price currency options

`with_fx` adds a pair at its spot rate, with a discount curve for each currency. The
name gives the calendars, the spot date and the way its options are quoted:

```python
currencies = rates.with_ois_curve("ESTR", {"1Y": 0.0201, "5Y": 0.0229}).with_fx(
    "EURUSD", 1.17, base_curve="ESTR", quote_curve="SOFR"
)
pair = oi.FxPair("EURUSD")
expiry = pair.expiry_date(currencies.as_of, "6M")
delivery = pair.spot_date(expiry)
print(expiry, delivery, currencies.forward("EURUSD", delivery))
```

Volatilities are quoted by delta: at the money, and a risk reversal and butterfly for
each delta. Butterflies are read as brokers quote them, as one volatility that prices
a call and a put together. If yours are averages of the two volatilities less the one
at the money, add `butterfly="smile"`.

```python
smile = currencies.with_fx_smile("EURUSD", {
    "1M": {"ATM": 0.0725, "25RR": -0.0045, "25BF": 0.0017, "10RR": -0.0082, "10BF": 0.0055},
    "6M": {"ATM": 0.0750, "25RR": -0.0065, "25BF": 0.0021, "10RR": -0.0118, "10BF": 0.0074},
    "1Y": {"ATM": 0.0765, "25RR": -0.0070, "25BF": 0.0023, "10RR": -0.0130, "10BF": 0.0082},
})
strike = smile.strike_for_delta("EURUSD", "put", 0.25, expiry)
put = oi.EuropeanOption("EURUSD", "put", strike=strike, expiry=expiry, quantity=1_000_000)
print(put.price(smile).npv, "USD")
print(put.volatility_sensitivities(smile))
```

`strike_for_delta` and `quoted_delta` use the pair's usual delta: from a spot trade up to
one year and from a forward after that, less the premium if it is paid in the base
currency. `FxPair.delta_convention` names it, and `delta_convention` or `convention`
replaces it.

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

Or let `curve_shifts` move every quote of a curve, which also turns the price of a future the right
way:

```python
parallel = {name: shifts[:, 0] for name in ("ESTR", "EURIBOR-6M")}
assert np.allclose(oi.scenarios(euribor_swap, euros, curve_shifts=parallel), together)
```

## Stress a book of options

`scenarios` also moves spot prices, volatilities and correlations. Entry `i` of every
array makes up scenario `i`. Here shares fall while volatility rises, and then they also
move more closely together:

```python
fall = np.array([0.0, -0.1, -0.2, -0.2])
rise = np.array([0.0, 0.05, 0.12, 0.12])
stressed = oi.scenarios(
    basket,
    three,
    spots={"ACME": 100 * (1 + fall), "BOLT": 80 * (1 + fall)},
    volatility_shifts={"ACME": rise, "BOLT": rise},
    correlations={("ACME", "BOLT"): [0.6, 0.6, 0.6, 0.7]},
)
print(stressed - stressed[0])
```

A shift is added to every quoted volatility. `volatility_quotes` replaces the quotes one by
one, and curves can move in the same call.

`ladder` values one instrument for every pair of a spot price and a volatility shift:

```python
spots, volatility_shifts = np.linspace(80, 120, 9), [-0.05, 0.0, 0.05]
grid = oi.ladder(call, smiles, "ACME", spots, volatility_shifts)
assert grid.shape == (9, 3)
deltas = oi.ladder(call, smiles, "ACME", spots, measure="delta")
print(np.column_stack([spots, grid[:, 1], deltas]).round(3))
```

For a whole book, add up the ladders of its options:

```python
shares_book = [
    oi.EuropeanOption("ACME", "call", strike=k, expiry=date(2026, 12, 18), quantity=q)
    for k, q in ((90, 10), (100, -25), (110, 15))
]
print(sum(oi.ladder(o, smiles, "ACME", spots, volatility_shifts) for o in shares_book))
```

Both also simulate, for options that need it. Every scenario then takes the same random numbers,
so the differences between scenarios are far more exact than the values:

```python
quarters_only = oi.AsianOption(
    "ACME", "call", strike=100, expiry=date(2026, 12, 18),
    dates=[date(2026, 6, 19), date(2026, 9, 18), date(2026, 12, 18)],
)
engine = oi.MonteCarlo(paths=16_384)
moves = {"spots": {"ACME": [100, 101]}, "volatility_shifts": {"ACME": [0.0, 0.01]}}
before, after = oi.scenarios(quarters_only, smiles, **moves, simulation=engine)
print(after - before)
print(oi.ladder(quarters_only, smiles, "ACME", spots, simulation=engine).round(3))
```

An engine with `standard_error` instead takes as many paths as each scenario needs, which makes
differences less exact. Set `paths` for scenarios.

In both, the volatility at each strike stays as it is when the spot price moves. A smile by
delta moves with the price instead, as currency dealers quote it.

Pricing releases the GIL, so your own threads also run in parallel. Set the
environment variable `RAYON_NUM_THREADS` to limit the threads that `price_many`,
`scenarios`, `ladder` and `rate_ladder` use.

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

Options that can be exercised early are first simulated on other paths, which show when
exercise is better than waiting. The value is what that rule earns on new paths. No rule earns
more than the best one, so the true value is a little higher. `upper_bound=True` shows by how
much at most:

```python
quarters = [date(2026, 6, 19), date(2026, 9, 18), date(2026, 12, 18), year]
bermudan = oi.RainbowOption.of_many(
    ["ACME", "BOLT", "CORE"], "put", pick="worst", strike=100, expiry=year, exercise=quarters
)
value = oi.MonteCarlo(upper_bound=True).price(bermudan, three)
print(value.npv, value.upper_bound)
```

With `exercise="american"`, the option can be exercised on about `steps_per_year` days a year.
For a share at 100, that is typically worth 0.01 to 0.05 less than every day. For one
underlying, `option.price(market)` is faster and more accurate.
