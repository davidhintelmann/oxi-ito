// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/pricingengines/swap/discountingswapengine.cpp
// Copyright (C) 2007, 2009 StatPro Italia srl
// Copyright (C) 2011 Ferdinando Ametrano

use oxi_ito_math::{Dual, Real};

use crate::bootstrap::{Blocks, WIDTH};
use crate::curve::View;
use crate::plan::{Clock, Legs, SwapPlan};
use crate::{DiscountCurve, Market, OvernightSwap, Result, Side};

/// A way of valuing instruments of type `I`.
///
/// Engines keep no market data, so one engine can serve many threads.
pub trait PricingEngine<I> {
    /// What the engine computes.
    type Output;

    /// Values the instrument in the given market.
    fn price(&self, instrument: &I, market: &Market) -> Result<Self::Output>;
}

/// The value of an [`OvernightSwap`] and its legs.
///
/// Leg values carry the sign seen by the holder: paid legs are negative for
/// positive rates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SwapValue {
    /// Net present value.
    pub npv: f64,
    /// Fixed rate at which the swap is worth zero. `None` once every payment
    /// has been made.
    pub fair_rate: Option<f64>,
    /// Overnight spread at which the swap is worth zero.
    pub fair_spread: Option<f64>,
    /// Value of the fixed leg.
    pub fixed_leg_npv: f64,
    /// Value of the overnight leg, including the spread.
    pub overnight_leg_npv: f64,
    /// Change in the fixed leg for a fixed rate one basis point higher.
    pub fixed_leg_bps: f64,
    /// Change in the overnight leg for a spread one basis point higher.
    pub overnight_leg_bps: f64,
}

/// Values swaps by discounting projected cash flows.
///
/// # Model
///
/// Future overnight rates are read from the index's curve, and every payment
/// is discounted on the swap's discount curve:
///
/// $$ V = \pm N \sum_i P(t_i) \left[ \prod_{d} (1 + r_d \tau_d) - 1 + (s - K)\\,\tau_i \right] $$
///
/// for daily compounding, or $\sum_d r_d \tau_d$ in place of the product less one
/// for simple averaging. [`OvernightAccrual`](crate::OvernightAccrual) describes
/// lookback, lockout and observation shift. Here $P$ is the discount factor at
/// payment, $r_d$ the overnight rates of
/// period $i$, $s$ the spread and $K$ the fixed rate.
///
/// # Assumptions
///
/// - Overnight rates before the market date come from fixings, and a missing
///   one is an error. Today's rate is used if present and forecast otherwise.
/// - Payments on or before the discount curve's reference date are excluded.
/// - No convexity correction is made for the payment lag.
///
/// # Method
///
/// The product of future overnight rates telescopes to a ratio of two discount
/// factors, so the cost of a standard swap does not depend on the number of days. Simple
/// averaging needs every daily rate, as do the days on which a lookback or a
/// lockout applies a rate for a length other than its own.
///
/// # References
///
/// ISDA 2021 Interest Rate Derivatives Definitions, compounding and averaging
/// of overnight rates.
///
/// # QuantLib counterpart
///
/// `DiscountingSwapEngine` with `includeSettlementDateFlows = false` and
/// `CompoundingOvernightIndexedCouponPricer` or
/// `ArithmeticAveragedOvernightIndexedCouponPricer`.
///
/// # Tolerance
///
/// Matches QuantLib 1.44.1 within 1e-8 per 100 notional on bootstrapped curves
/// and 1e-11 on its cached flat-curve case.
///
/// # Example
///
/// ```
/// use oxi_ito::{Date, Market, OvernightIndex, OvernightSwap};
///
/// let today = Date::new(2009, 2, 5)?;
/// let quotes = [("1Y", 0.0115), ("5Y", 0.0252), ("10Y", 0.0338)];
/// let market = Market::new(today).with_ois_curve(OvernightIndex::Estr, &quotes)?;
///
/// let swap = OvernightSwap::new(OvernightIndex::Estr, today, "10Y".parse()?)?
///     .with_notional(1e6)?
///     .with_fixed_rate(0.03)?;
/// let value = swap.price(&market)?;
/// assert!((value.fair_rate.unwrap() - 0.0338).abs() < 1e-10);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct DiscountingEngine;

impl PricingEngine<OvernightSwap> for DiscountingEngine {
    type Output = SwapValue;

    fn price(&self, swap: &OvernightSwap, market: &Market) -> Result<SwapValue> {
        let forecast = market.curve(swap.index().name())?;
        let discount = market.curve(swap.discount_curve())?;
        let plan = plan(swap, market, forecast, discount)?;
        let legs = plan.legs::<f64>(&View::Constant(forecast), &View::Constant(discount))?;
        Ok(value(swap, legs))
    }
}

pub(crate) fn clock(curve: &DiscountCurve) -> Clock {
    Clock {
        reference: curve.reference(),
        day_count: curve.day_count(),
    }
}

pub(crate) fn plan(
    swap: &OvernightSwap,
    market: &Market,
    forecast: &DiscountCurve,
    discount: &DiscountCurve,
) -> Result<SwapPlan> {
    SwapPlan::new(
        swap,
        market.as_of(),
        market.fixings(swap.index().into()),
        clock(forecast),
        clock(discount),
    )
}

/// Holder's sign on the fixed leg.
fn fixed_sign(swap: &OvernightSwap) -> f64 {
    match swap.side() {
        Side::PayFixed => -1.0,
        Side::ReceiveFixed => 1.0,
    }
}

/// Net present value in any number type.
pub(crate) fn npv<T: Real>(swap: &OvernightSwap, legs: Legs<T>) -> T {
    let net = legs.annuity * (swap.fixed_rate() - swap.spread()) - legs.overnight;
    net * (fixed_sign(swap) * swap.notional())
}

fn value(swap: &OvernightSwap, legs: Legs<f64>) -> SwapValue {
    let scale = fixed_sign(swap) * swap.notional();
    let Legs { annuity, overnight } = legs;
    let fair_rate = (annuity > 0.0).then(|| overnight / annuity + swap.spread());
    SwapValue {
        npv: npv(swap, legs),
        fair_rate,
        fair_spread: (annuity > 0.0).then(|| swap.fixed_rate() - overnight / annuity),
        fixed_leg_npv: scale * swap.fixed_rate() * annuity,
        overnight_leg_npv: -scale * (overnight + swap.spread() * annuity),
        fixed_leg_bps: scale * annuity * 1e-4,
        overnight_leg_bps: -scale * annuity * 1e-4,
    }
}

/// Derivatives of `value` with respect to each quote of `curve`. `value` is
/// given views of the two named curves.
pub(crate) fn gradient(
    market: &Market,
    curve: &str,
    names: [&str; 2],
    value: impl Fn(&View<Dual<WIDTH>>, &View<Dual<WIDTH>>) -> Result<Dual<WIDTH>>,
) -> Result<Vec<f64>> {
    let count = market.quote_count(curve)?;
    let mut sides: Vec<(Option<&Blocks>, &DiscountCurve)> = Vec::with_capacity(2);
    for name in names {
        sides.push((market.lifted(name, curve)?, market.curve(name)?));
    }
    let mut result = Vec::with_capacity(count + WIDTH);
    for block in 0..count.div_ceil(WIDTH) {
        let [forecast, discount] = [sides[0], sides[1]].map(|(lifted, plain)| match lifted {
            Some(blocks) => View::Nodes(&blocks[block]),
            None => View::Constant(plain),
        });
        result.extend(value(&forecast, &discount)?.slopes());
    }
    result.truncate(count);
    Ok(result)
}

impl OvernightSwap {
    /// Exact derivatives of the NPV with respect to each quote of a curve.
    ///
    /// Entries are per unit of quote, in quote order; multiply by 1e-4 for a
    /// rate one basis point higher. The curve must have been built from quotes.
    /// It is followed wherever the swap uses it: for forecasting, for
    /// discounting, or as the curve on which the forecast curve's own swaps are
    /// discounted.
    pub fn quote_sensitivities(&self, market: &Market, curve: &str) -> Result<Vec<f64>> {
        let names = [self.index().name(), self.discount_curve()];
        let plan = plan(
            self,
            market,
            market.curve(names[0])?,
            market.curve(names[1])?,
        )?;
        gradient(market, curve, names, |forecast, discount| {
            Ok(npv(self, plan.legs(forecast, discount)?))
        })
    }
}
