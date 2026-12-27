# Coming from QuantLib-Python

oxi-ito uses its own names. Two ideas differ most:

- **No global evaluation date.** The date belongs to a `Market`.
- **No handles or observers.** Instead of changing a quote in place, ask the
  market for a new version and price against that.

| QuantLib-Python | oxi-ito |
|---|---|
| `Settings.instance().evaluationDate = d` | `Market(d)` |
| `ql.Date(5, 2, 2009)` | `datetime.date(2009, 2, 5)` |
| `ql.Period("10Y")` | `"10Y"` |
| `ql.TARGET()`, `ql.UnitedStates(ql.UnitedStates.SOFR)` | `Calendar("TARGET")`, `Calendar("US-SOFR")` |
| `ql.UnitedStates(ql.UnitedStates.FederalReserve)` | `Calendar("US-FED")` |
| `ql.JointCalendar(a, b)` | `Calendar("US+UK")` |
| `calendar.advance(d, ql.Period("3M"), ql.ModifiedFollowing)` | `calendar.advance(d, "3M", convention="modified_following")` |
| `ql.MakeSchedule(...)`, `ql.Schedule(...)` | `Schedule(start, end, "6M", calendar="TARGET", ...)` |
| `ql.Thirty360(ql.Thirty360.BondBasis).yearFraction(a, b)` | `year_fraction(a, b, "30/360")` |
| `ql.Estr(handle)`, `ql.Sofr(handle)`, `ql.Tonar(handle)` | `"ESTR"`, `"SOFR"`, `"TONA"` |
| `ql.Euribor3M(handle)` | `"EURIBOR-3M"` |
| `index.valueDate(d)`, `index.maturityDate(d)` | `Index("EURIBOR-3M").value_date(d)`, `.maturity_date(d)` |
| `index.fixing(d)` | `market.rate("EURIBOR-3M", d)` |
| `ql.FlatForward(d, r, dc)` | `market.with_flat_curve(name, r, reference=d, day_count="ACT/365F")` |
| `ql.OISRateHelper(...)` with `ql.PiecewiseLogLinearDiscount(...)` | `market.with_ois_curve("ESTR", {"1Y": r1, "10Y": r10})` |
| `quote.setValue(r)` | `market = market.with_quote("ESTR", "10Y", r)` |
| `handle.linkTo(curve)` | pass a different market |
| `index.addFixing(d, r)` | `market.with_fixings("ESTR", {d: r})` |
| `curve.discount(d)` | `market.discount("ESTR", d)` |
| `ql.MakeOIS(ql.Period("10Y"), index, k)` | `OvernightSwap.from_tenor("10Y", trade_date=today, fixed_rate=k)` |
| `averagingMethod=ql.RateAveraging.Simple` | `averaging="simple"` |
| `lookbackDays=5, applyObservationShift=True` | `lookback=5, observation_shift=True` |
| `lockoutDays=2` | `lockout=2` |
| `paymentFrequency=ql.Semiannual` | `step="6M"` |
| `swap.NPV()` | `swap.price(market).npv` |
| `swap.fairRate()`, `swap.fairSpread()` | `.fair_rate`, `.fair_spread` |
| `swap.fixedLegBPS()`, `swap.overnightLegBPS()` | `.fixed_leg_bps`, `.overnight_leg_bps` |
| `RuntimeError` | `OxiItoError` and its subclasses |

## The same trade in both

```text
# QuantLib-Python
ql.Settings.instance().evaluationDate = ql.Date(5, 2, 2009)
swap = ql.MakeOIS(ql.Period("10Y"), ql.Estr(handle), 0.03)
swap.NPV()
quote.setValue(0.0340)
swap.NPV()

# oxi-ito
swap = oi.OvernightSwap.from_tenor("10Y", trade_date=date(2009, 2, 5), fixed_rate=0.03)
swap.price(market).npv
swap.price(market.with_quote("ESTR", "10Y", 0.0340)).npv
```

## Not available yet

Overnight indexed swaps are the only priced instrument so far. Deposits, futures,
term-rate swaps, bonds and options come later. So do caps, floors and spreads
inside the compounding of overnight rates.
