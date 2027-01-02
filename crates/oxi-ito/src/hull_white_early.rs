// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Bermudan swaptions and callable bonds under a Hull-White model.

use oxi_ito_math::{Dual, Real};
use oxi_ito_time::DayCount;

use crate::bootstrap::WIDTH;
use crate::curve::View;
use crate::engine::{DiscountingEngine, PricingEngine, clock, gradient};
use crate::exponentials::Flow;
use crate::hull_white::{
    HullWhiteOption, ModelClock, Prepared, PreparedSwap, model_clock, sealed::Prepare,
};
use crate::stopping::{Choice, Decisions, Passage, Policy};
use crate::{
    BermudanSwaption, Bond, CallableBond, CallableBondValue, HullWhite, HullWhiteValue, Market,
    Result,
};

/// Something that can be exercised on several dates, with its date arithmetic done.
pub(crate) struct Early {
    /// In order of time.
    choices: Vec<EarlyChoice>,
    /// Paid in any case, apart from what an exercise changes.
    certain: BondPayments,
    count: f64,
}

enum EarlyChoice {
    Swap(PreparedSwap),
    /// What changes if a bond ends early.
    End {
        /// Years until the decision.
        decided: f64,
        by_holder: bool,
        change: BondPayments,
    },
}

/// Fixed payments on the curve of a bond.
#[derive(Default)]
struct BondPayments {
    /// Time on the curve, time of the model, and amount.
    payments: Vec<(f64, f64, f64)>,
    /// For its spread over the curve.
    bond: Option<Bond>,
}

impl BondPayments {
    /// Payments with loadings as seen after `from` years.
    fn flows<T: Real>(
        &self,
        clock: &ModelClock<T>,
        from: f64,
        discount: &View<T>,
    ) -> Result<Vec<Flow<T>>> {
        let Some(bond) = &self.bond else {
            return Ok(Vec::new());
        };
        let one = |&(time, pay, amount): &(f64, f64, f64)| {
            let factor = bond.spread_over(discount.discount(time)?, time)?;
            let pay = pay - clock.offset;
            Ok(Flow::new(factor * amount, clock.reach(pay - from), pay))
        };
        self.payments.iter().map(one).collect()
    }
}

impl EarlyChoice {
    fn time(&self) -> f64 {
        match self {
            Self::Swap(swap) => swap.expiry,
            Self::End { decided, .. } => *decided,
        }
    }
}

impl Early {
    fn decisions<T: Real>(
        &self,
        clock: &ModelClock<T>,
        variance: impl Fn(&[T]) -> T,
        views: &[View<T>; 2],
    ) -> Result<Decisions<T>> {
        let last = self.choices.last().map_or(0.0, EarlyChoice::time);
        let one = |choice: &EarlyChoice| {
            let time = choice.time();
            let (by_receiver, mut flows) = match choice {
                EarlyChoice::Swap(swap) => (true, swap.flows(clock, views)?),
                EarlyChoice::End {
                    decided,
                    by_holder,
                    change,
                } => (*by_holder, change.flows(clock, *decided, &views[1])?),
            };
            // Counted from the discount factor to the last date, the variable has no drift.
            let base = clock.reach(last - time);
            for flow in &mut flows {
                flow.loading += -base;
            }
            Ok(Choice {
                time,
                by_receiver,
                flows,
            })
        };
        let choices = self.choices.iter().map(one).collect::<Result<_>>()?;
        Decisions::new(choices, |from, to| Passage {
            decay: (clock.reversion * (from - to)).exp(),
            added: variance(&clock.added(from, to)),
        })
    }
}

impl HullWhite {
    /// The sum of squared volatilities with their weights, for volatilities with derivatives.
    fn varied<T: Real>(volatilities: &[T], weights: &[T]) -> T {
        let mut total = T::from(0.0);
        for (&volatility, &weight) in volatilities.iter().zip(weights) {
            total += weight * volatility * volatility;
        }
        total
    }

    /// What to do on each date.
    pub(crate) fn policy<I: HullWhiteOption>(
        &self,
        early: &Early,
        clock: &ModelClock<f64>,
        option: &I,
        market: &Market,
    ) -> Result<(Decisions<f64>, Policy)> {
        let views = option.constants(market)?;
        let decisions = early.decisions(clock, |w| self.variance(w), &views)?;
        let policy = Policy::best(&decisions)?;
        Ok((decisions, policy))
    }

    pub(crate) fn early_value<I: HullWhiteOption>(
        &self,
        early: &Early,
        clock: &ModelClock<f64>,
        policy: &Policy,
        option: &I,
        market: &Market,
    ) -> Result<HullWhiteValue> {
        let mut value = HullWhiteValue::default();
        let paid = (early.certain).flows(clock, 0.0, &option.constants(market)?[1])?;
        for flow in &paid {
            value.npv += flow.amount;
            value.delta += flow.moves[0];
            value.gamma += flow.moves[1];
        }
        let worth = policy.worth;
        // One direction for the reversion and one for all volatilities.
        let varied: Vec<_> = (self.volatilities().iter())
            .map(|v| Dual::<2>::variable(*v, 1))
            .collect();
        let moving = clock.with_reversion(Dual::variable(self.reversion(), 0));
        let views = option.constants(market)?;
        let decisions = early.decisions(&moving, |w| Self::varied(&varied, w), &views)?;
        let slopes = policy.value(&decisions);
        Ok(HullWhiteValue {
            npv: (value.npv + worth.npv) * early.count,
            delta: (value.delta + worth.delta) * early.count,
            gamma: (value.gamma + worth.gamma) * early.count,
            vega: slopes.derivative(1) * early.count,
            by_reversion: slopes.derivative(0) * early.count,
        })
    }

    pub(crate) fn early_slopes<I: HullWhiteOption>(
        &self,
        early: &Early,
        (still, moving): (ModelClock<f64>, ModelClock<Dual<WIDTH>>),
        option: &I,
        market: &Market,
        curve: &str,
    ) -> Result<Vec<f64>> {
        let (decisions, policy) = self.policy(early, &still, option, market)?;
        let shares = policy.shares(&decisions);
        gradient(market, curve, option.names(), |views| {
            let moved = early.decisions(&moving, |w| self.variance(w), views)?;
            let mut total = moved.weighted(&shares);
            for flow in early.certain.flows(&moving, 0.0, &views[1])? {
                total += flow.amount;
            }
            Ok(total * early.count)
        })
    }

    pub(crate) fn early_vegas<I: HullWhiteOption>(
        &self,
        early: &Early,
        (still, moving): (ModelClock<f64>, ModelClock<Dual<WIDTH>>),
        option: &I,
        market: &Market,
    ) -> Result<Vec<f64>> {
        let (_, policy) = self.policy(early, &still, option, market)?;
        let volatilities = self.volatilities();
        let mut slopes = Vec::with_capacity(volatilities.len() + WIDTH);
        for block in 0..volatilities.len().div_ceil(WIDTH) {
            let varied = volatilities.iter().enumerate().map(|(i, &v)| {
                if i / WIDTH == block {
                    Dual::<WIDTH>::variable(v, i % WIDTH)
                } else {
                    v.into()
                }
            });
            let varied: Vec<_> = varied.collect();
            let views = option.constants(market)?;
            let decisions = early.decisions(&moving, |w| Self::varied(&varied, w), &views)?;
            slopes.extend(policy.value(&decisions).slopes().map(|s| s * early.count));
        }
        slopes.truncate(volatilities.len());
        Ok(slopes)
    }

    /// Values a callable bond. Without Greeks, vega and the derivative by the reversion are zero.
    pub(crate) fn callable(
        &self,
        callable: &CallableBond,
        market: &Market,
        greeks: bool,
    ) -> Result<CallableBondValue> {
        let bond = callable.bond();
        let plain = DiscountingEngine.price(bond, market)?;
        let curve = market.curve(bond.curves()?[1])?;
        let mut value = HullWhiteValue::default();
        // What calls and puts add to the value, per 100 of face value.
        let mut added = 0.0;
        if let Some(plan) = callable.prepare(market)?
            && let Some((early, clock)) = plan.as_early(self)
        {
            let (_, policy) = self.policy(early, &clock, callable, market)?;
            added = policy.worth.npv;
            if greeks {
                value = self.early_value(early, &clock, &policy, callable, market)?;
            }
        }
        let settled = curve.time(plain.settlement);
        let factor = bond.spread_over(curve.discount_at(settled)?, settled)?;
        let dirty_price = plain.dirty_price + added / factor;
        Ok(CallableBondValue {
            settlement: plain.settlement,
            npv: plain.npv + added * bond.face() / 100.0,
            clean_price: dirty_price - plain.accrued,
            dirty_price,
            accrued: plain.accrued,
            plain_clean_price: plain.clean_price,
            delta: value.delta,
            gamma: value.gamma,
            vega: value.vega,
            by_reversion: value.by_reversion,
        })
    }
}

impl Prepare for BermudanSwaption {
    fn names(&self) -> [&str; 2] {
        [self.swap().index().name(), self.swap().discount_curve()]
    }

    #[allow(private_interfaces)]
    fn prepare(&self, market: &Market) -> Result<Option<Prepared>> {
        let mut choices = Vec::with_capacity(self.europeans().len());
        let mut count = 0.0;
        for european in self.europeans() {
            let swap = european.prepare(market)?.and_then(Prepared::into_swap);
            if let Some(swap) = swap {
                count = swap.notional;
                choices.push(EarlyChoice::Swap(swap));
            }
        }
        let early = Early {
            choices,
            certain: BondPayments::default(),
            count,
        };
        let curve = clock(market.curve(self.swap().discount_curve())?);
        Ok(Some(Prepared::early(market.as_of(), curve, early)))
    }
}

impl Prepare for CallableBond {
    fn names(&self) -> [&str; 2] {
        // A missing name is reported before any curve is looked up.
        let name = self.bond().discount_curve().unwrap_or_default();
        [name, name]
    }

    #[allow(private_interfaces)]
    fn prepare(&self, market: &Market) -> Result<Option<Prepared>> {
        let bond = self.bond();
        let curve = clock(market.curve(bond.curves()?[1])?);
        let model = model_clock(curve);
        let payments = |list: Vec<(oxi_ito_time::Date, f64)>| BondPayments {
            payments: (list.into_iter())
                .map(|(date, amount)| (curve.time(date), model.time(date), amount))
                .collect(),
            bond: Some(bond.clone()),
        };
        let mut choices = Vec::new();
        for right in self.rights(market)? {
            // The price and accrued interest replace everything after this date.
            let mut change = bond.held_on(right.date)?;
            change.iter_mut().for_each(|paid| paid.1 = -paid.1);
            let price = right.price + bond.accrued(right.date)?;
            change.push((bond.payment_date(right.date)?, price));
            choices.push(EarlyChoice::End {
                decided: DayCount::Actual365Fixed.year_fraction(market.as_of(), right.decided),
                by_holder: right.by_holder,
                change: payments(change),
            });
        }
        let early = Early {
            choices,
            certain: payments(bond.held_on(curve.reference)?),
            count: bond.face() / 100.0,
        };
        Ok(Some(Prepared::early(market.as_of(), curve, early)))
    }
}
