# oxi-ito

Fast, thread-safe derivatives pricing for Python, written in Rust. It is a port
of [QuantLib](https://github.com/lballabio/QuantLib), and is independent of and
not endorsed by the QuantLib project.

```python
from datetime import date
import oxi_ito as oi

today = date(2009, 2, 5)
market = oi.Market(today).with_ois_curve(
    "ESTR", {"1Y": 0.01153, "5Y": 0.02523, "10Y": 0.0338}
)
swap = oi.OvernightSwap.from_tenor("10Y", trade_date=today, fixed_rate=0.03, notional=1e6)

value = swap.price(market)
print(value.npv, value.fair_rate)

# Markets never change; ask for a new one instead.
moved = market.with_quote("ESTR", "10Y", 0.0340)
print(swap.price(moved).npv - value.npv)

# Exact derivatives, no bumping.
print(swap.quote_sensitivities(market, "ESTR"))
```

Pricing releases the GIL, and every object can be shared between threads.

**Status:** pre-alpha. It prices overnight indexed swaps in EUR, USD, GBP, JPY,
CHF and CAD, EURIBOR swaps, caps, floors, European and Bermudan swaptions, bonds with and without calls,
deposits, forward rate agreements and futures, on
several curves at once, and European, American, barrier, Asian, basket and other options on
shares and currencies, with volatility smiles, SABR and Hull-White models, local volatility, Heston models, payoffs written
in Python and simulation.
