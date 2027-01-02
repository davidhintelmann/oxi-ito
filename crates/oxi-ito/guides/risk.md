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

For many scenarios, [`scenarios`](crate::scenarios) takes them in a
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
let values = scenarios(&swap, &base, &[("ESTR", &rows)])?;
assert_eq!(values[1], swap.price(&base)?.npv);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Name more curves in the list to move them together. Each needs the same number of
scenarios.

[`Scenarios`](crate::Scenarios) moves spot prices, volatilities and correlations as well,
all at once. [`ladder`](crate::ladder) values an instrument, or any of its Greeks, for every
pair of a spot price and a volatility shift.

For rates, [`Scenarios`](crate::Scenarios) also shifts whole curves and the volatilities of caps and
swaptions, and [`rate_ladder`](crate::rate_ladder) values anything for every pair of a move of rates
and a move of volatilities. Its example fits a Hull-White model again at every point.

Options without another method can be simulated in each scenario, by
[`Scenarios::values`](crate::Scenarios::values) with a
[`MonteCarloEngine`](crate::MonteCarloEngine). All scenarios then take the same random numbers,
so differences between them are far more exact than the values.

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

## Several curves

A curve can discount its quoted swaps on another one. Moving a quote of the second
then changes both, and sensitivities include that:

```
use oxi_ito::{Date, Market, OvernightIndex::Estr, TermIndex::Euribor6M, TermSwap};

let today = Date::new(2026, 3, 16)?;
let market = Market::new(today)
    .with_ois_curve(Estr, &[("1Y", 0.0201), ("10Y", 0.0256)])?
    .with_term_curve(Euribor6M, "ESTR", &[("DEP-6M", 0.0213), ("10Y", 0.0271)])?;
let swap = TermSwap::new(Euribor6M, today, "10Y".parse()?)?
    .with_fixed_rate(0.0271)?
    .with_discount_curve("ESTR");

// At its quote, the swap is worth zero however it is discounted.
let to_discounting = swap.quote_sensitivities(&market, "ESTR")?;
assert!(to_discounting.iter().all(|s| s.abs() < 1e-9));
let to_forecast = swap.quote_sensitivities(&market, "EURIBOR-6M")?;
assert!(to_forecast[1] > 8.0);
# Ok::<(), Box<dyn std::error::Error>>(())
```

With [`MonotoneCubic`](crate::Interpolation::MonotoneCubic), a limit on the curve's
slope can switch on or off as quotes move. Exactly at such a point the derivative
is that of one side.

## How it works

Curve building finds discount factors $x$ for which each instrument's implied
rate equals its quote, $g(x) = q$. Differentiating that equation gives

$$ \frac{\partial x}{\partial q} = \left( \frac{\partial g}{\partial x} \right)^{-1} $$

so the solver itself never has to be differentiated. For a curve that depends on
the quotes $r$ of a discount curve, $g(x, r) = q$ gives

$$ \frac{\partial x}{\partial r} = -\left( \frac{\partial g}{\partial x} \right)^{-1} \frac{\partial g}{\partial r} $$

The derivatives of $g$ come from [`Dual`](oxi_ito_math::Dual) numbers,
which run the same pricing code as plain numbers.
