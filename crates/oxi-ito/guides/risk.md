# Scenarios

A market never changes. Moving a quote gives a new market, and the old one stays
valid:

```
use oxi_ito::{Date, Market, OvernightIndex::Estr, OvernightSwap};

let today = Date::new(2009, 2, 5)?;
let quotes = [("1Y", 0.01153), ("5Y", 0.02523), ("10Y", 0.0338)];
let base = Market::new(today).with_ois_curve(Estr, &quotes)?;
let swap = OvernightSwap::new(Estr, today, "10Y".parse()?)?
    .with_notional(1e6)?
    .with_fixed_rate(0.0338)?;

let moved = base.with_quote("ESTR", "10Y", 0.0339)?;
let change = swap.price(&moved)?.npv - swap.price(&base)?.npv;
assert!(change > 800.0 && change < 900.0);
# Ok::<(), Box<dyn std::error::Error>>(())
```

For many scenarios on one curve, [`scenarios`](crate::scenarios) takes them in a
single slice, one after another:

```
use oxi_ito::{Date, Market, OvernightIndex::Estr, OvernightSwap, scenarios};

# let today = Date::new(2009, 2, 5)?;
# let quotes = [("1Y", 0.01153), ("5Y", 0.02523), ("10Y", 0.0338)];
# let base = Market::new(today).with_ois_curve(Estr, &quotes)?;
# let swap = OvernightSwap::new(Estr, today, "10Y".parse()?)?.with_notional(1e6)?;
let shifts = [-0.001, 0.0, 0.001];
let rows: Vec<f64> = shifts
    .iter()
    .flat_map(|shift| quotes.map(|(_, rate)| rate + shift))
    .collect();
let values = scenarios(&swap, &base, "ESTR", &rows)?;
assert_eq!(values[1], swap.price(&base)?.npv);
# Ok::<(), Box<dyn std::error::Error>>(())
```

# Sensitivities

[`quote_sensitivities`](crate::OvernightSwap::quote_sensitivities) returns the
exact derivative of the value with respect to every quote. No step size is
involved, so there is no rounding or curvature error from one.

```
use oxi_ito::{Date, Market, OvernightIndex::Estr, OvernightSwap};

# let today = Date::new(2009, 2, 5)?;
# let quotes = [("1Y", 0.01153), ("5Y", 0.02523), ("10Y", 0.0338)];
# let base = Market::new(today).with_ois_curve(Estr, &quotes)?;
# let swap = OvernightSwap::new(Estr, today, "10Y".parse()?)?
#     .with_notional(1e6)?
#     .with_fixed_rate(0.0338)?;
let slopes = swap.quote_sensitivities(&base, "ESTR")?;
let per_basis_point: Vec<f64> = slopes.iter().map(|s| s * 1e-4).collect();

// An at-market 10-year swap depends only on the 10-year quote.
assert!(per_basis_point[0].abs() < 1e-6);
assert!(per_basis_point[2] > 800.0);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## How it works

Curve building finds discount factors $x$ for which each instrument's implied
rate equals its quote, $g(x) = q$. Differentiating that equation gives

$$ \frac{\partial x}{\partial q} = \left( \frac{\partial g}{\partial x} \right)^{-1} $$

so the solver itself never has to be differentiated. The derivatives of $g$ come
from [`Dual`](oxi_ito_math::Dual) numbers, which run the same pricing code as
plain numbers.
