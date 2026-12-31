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

# Other currencies and conventions

By default swaps pay yearly, with no payment lag, and compound each day's rate.
Give the terms of the swaps you quote and trade:

```
use oxi_ito::{Date, Market, OisCurve, OvernightAccrual, OvernightIndex::Corra, OvernightSwap};

let today = Date::new(2026, 3, 16)?;
let half_year = "6M".parse()?;
let quoted = OisCurve::new(Corra, vec!["1Y".parse()?, "2Y".parse()?])?
    .with_step(half_year)
    .with_payment_lag(1)?;
let market = Market::new(today).with_quoted_curve("CORRA", quoted, vec![0.0225, 0.0231])?;

let swap = OvernightSwap::new(Corra, today, "2Y".parse()?)?
    .with_step(half_year)?
    .with_payment_lag(1)?;
assert!((swap.price(&market)?.fair_rate.unwrap() - 0.0231).abs() < 1e-10);

// Averaged, using each rate five business days later. Starting sooner would need
// rates published before today.
let averaged = OvernightSwap::starting(Corra, Date::new(2026, 4, 1)?, "1Y".parse()?)?
    .with_accrual(OvernightAccrual::simple().with_lookback(5)?);
assert!(averaged.price(&market)?.fair_rate.is_some());
# Ok::<(), Box<dyn std::error::Error>>(())
```

# Bonds

Conversions between price and yield need only a settlement date. Values on a curve
need a market, like swaps:

```
use oxi_ito::{Bond, Calendar, Convention, Date, Market, OvernightIndex::Sofr, Schedule};

let (start, end) = (Date::new(2024, 11, 15)?, Date::new(2034, 11, 15)?);
let bond = Bond::fixed_rate(0.0425, Schedule::builder(start, end, "6M".parse()?).build()?)?
    .with_calendar(Calendar::UsGovernmentBond, Convention::Following)
    .with_discount_curve("SOFR");

let today = Date::new(2026, 3, 16)?;
let settlement = bond.settlement_date(today)?;
let price = bond.clean_price_at(0.041, settlement)?;
assert!((bond.yield_at(price, settlement)? - 0.041).abs() < 1e-10);

let market = Market::new(today).with_ois_curve(Sofr, &[("1Y", 0.036), ("10Y", 0.038)])?;
let spread = bond.z_spread(&market, price, Some(2))?;
let value = bond.with_z_spread(spread, Some(2))?.price(&market)?;
assert!((value.clean_price - price).abs() < 1e-9);
# Ok::<(), Box<dyn std::error::Error>>(())
```

`FloatingRateBond`, `Deposit`, `Fra` and `RateFuture` are priced the same way.

# Options

An option names its underlying. The market holds the
[`Underlying`](crate::Underlying) and its [`Volatility`](crate::Volatility):

```
use oxi_ito::{Date, EuropeanOption, Market, OptionKind::Put, OvernightIndex::{Estr, Sofr}};
use oxi_ito::{FxPair, Underlying, Volatility};

let today = Date::new(2026, 3, 16)?;
let market = Market::new(today)
    .with_ois_curve(Sofr, &[("1Y", 0.036), ("5Y", 0.0358)])?
    .with_ois_curve(Estr, &[("1Y", 0.0201), ("5Y", 0.0229)])?
    // Euros priced in dollars, with a curve for each.
    .with_underlying("EURUSD", Underlying::fx("EURUSD".parse()?, 1.17, "ESTR", "SOFR")?)
    .with_volatility("EURUSD", Volatility::flat(0.075)?)?;

let expiry = "EURUSD".parse::<FxPair>()?.expiry_date(today, "1Y".parse()?)?;
let put = EuropeanOption::new("EURUSD", Put, 1.15, expiry)?
    .with_quantity(1_000_000.0)?;
let value = put.price(&market)?;
assert!(value.delta < 0.0 && value.vega > 0.0);
let to_rates = put.quote_sensitivities(&market, "ESTR")?;
assert!(to_rates[0] > 0.0); // more interest on euros, lower forward
# Ok::<(), Box<dyn std::error::Error>>(())
```

[`AmericanOption`](crate::AmericanOption), [`DigitalOption`](crate::DigitalOption),
[`BarrierOption`](crate::BarrierOption) and [`TouchOption`](crate::TouchOption) are
priced the same way, and so are options on averages ([`AsianOption`](crate::AsianOption))
and extremes ([`LookbackOption`](crate::LookbackOption)), and
[`VarianceSwap`](crate::VarianceSwap). [`BermudanOption`](crate::BermudanOption), and
[`PayoffOption`](crate::PayoffOption) with a payoff of your own, use finite differences,
as do all options on an underlying
[with cash dividends](crate::Underlying::with_cash_dividends). The
[`FiniteDifferenceEngine`](crate::FiniteDifferenceEngine) also offers local volatility.

The [`MonteCarloEngine`](crate::MonteCarloEngine) values all of these except variance swaps by
simulation, with a standard error. Some options need it, such as those on several underlyings
that can be exercised early, and a [`PathOption`](crate::PathOption) with a payoff of your own
on whole paths.

Volatility can also move at random, by a [`Heston`](crate::Heston) model that you give,
[fit to quotes](crate::HestonCalibration) or
[scale to a surface](crate::Market::with_random_variance).

Options on several underlyings are [`BasketOption`](crate::BasketOption),
[`SpreadOption`](crate::SpreadOption) and [`RainbowOption`](crate::RainbowOption), for the
best or worst of two. They need correlations from
[`with_correlations`](crate::Market::with_correlations). So do European, American and
barrier options that are [paid in another currency](crate::EuropeanOption::paid_in) at a
fixed rate.

Volatility can differ by expiry, by strike or, as currency options are quoted, by
delta: see [`by_strike`](crate::Volatility::by_strike) and
[`by_delta`](crate::Volatility::by_delta). `volatility_sensitivities` gives the exact
derivative with respect to each volatility quote.
[`volatility_arbitrage`](crate::Market::volatility_arbitrage) checks that the quotes
are consistent.

[`black_price`](crate::black_price) and [`black_volatility`](crate::black_volatility)
work on plain numbers, without a market.

Next: [scenarios and sensitivities](crate::guide::risk).
