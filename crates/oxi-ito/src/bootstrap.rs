// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/termstructures/yield/oisratehelper.cpp and
// DepositRateHelper in ql/termstructures/yield/ratehelpers.cpp
// Copyright (C) 2009, 2012 Roland Lichters
// Copyright (C) 2009, 2012 Ferdinando Ametrano
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2003, 2004, 2005, 2006, 2007, 2008 StatPro Italia srl
// Copyright (C) 2007, 2008, 2009, 2015 Ferdinando Ametrano
// Copyright (C) 2007, 2009 Roland Lichters
// Copyright (C) 2015 Maddalena Zanzi
// Copyright (C) 2015 Paolo Mazzocchi
// Copyright (C) 2018 Matthias Lungwitz
// The solving loop and the derivative step are independent implementations.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;
use std::sync::OnceLock;

use oxi_ito_math::{Dual, LogLinear, Real, SolverError, brent};
use oxi_ito_time::{Date, DayCount, Tenor, TimeUnit};

use crate::curve::View;
use crate::market::Fixings;
use crate::plan::{Clock, SwapPlan, payment_date};
use crate::swap::check_days;
use crate::{DiscountCurve, Error, OvernightAccrual, OvernightIndex, OvernightSwap, Result};

/// Quote directions carried at once when differentiating.
pub(crate) const WIDTH: usize = 8;

/// Largest continuously compounded forward rate the solver looks for.
const MAX_RATE: f64 = 1.0;

/// An instrument whose quoted rate helps define a curve.
///
/// Written as `ON`, `TN` or a swap tenor such as `10Y`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CurveInput {
    /// Deposit from today to the next business day.
    Overnight,
    /// Deposit from the next business day to the one after.
    TomorrowNext,
    /// Overnight indexed swap starting spot.
    Swap(Tenor),
}

impl fmt::Display for CurveInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overnight => f.write_str("ON"),
            Self::TomorrowNext => f.write_str("TN"),
            Self::Swap(tenor) => write!(f, "{tenor}"),
        }
    }
}

impl FromStr for CurveInput {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        match text.to_ascii_uppercase().as_str() {
            "ON" => Ok(Self::Overnight),
            "TN" => Ok(Self::TomorrowNext),
            _ => Ok(Self::Swap(text.parse()?)),
        }
    }
}

/// Describes a curve built from overnight indexed swap quotes.
#[derive(Debug, Clone, PartialEq)]
pub struct OisCurve {
    index: OvernightIndex,
    inputs: Vec<CurveInput>,
    payment_lag: i32,
    step: Tenor,
    accrual: OvernightAccrual,
}

impl OisCurve {
    /// A curve for `index` from the given instruments, in any order.
    pub fn new(index: OvernightIndex, inputs: Vec<CurveInput>) -> Result<Self> {
        if inputs.is_empty() {
            return Err(Error::invalid("a curve needs at least one quote"));
        }
        let mut seen = BTreeSet::new();
        for label in inputs.iter().map(ToString::to_string) {
            if !seen.insert(label.clone()) {
                return Err(Error::invalid(format!("quote {label:?} appears twice")));
            }
        }
        Ok(Self {
            index,
            inputs,
            payment_lag: 0,
            step: Tenor::new(1, TimeUnit::Years),
            accrual: OvernightAccrual::default(),
        })
    }

    /// Sets the payment lag of the quoted swaps, in business days.
    pub fn with_payment_lag(mut self, days: i32) -> Result<Self> {
        self.payment_lag = check_days("payment lag", days)?;
        Ok(self)
    }

    /// Sets the time between payments of the quoted swaps; yearly by default.
    pub fn with_step(mut self, step: Tenor) -> Self {
        self.step = step;
        self
    }

    /// Sets how the quoted swaps observe and average overnight rates.
    pub fn with_accrual(mut self, accrual: OvernightAccrual) -> Self {
        self.accrual = accrual;
        self
    }

    /// The index the curve forecasts.
    pub fn index(&self) -> OvernightIndex {
        self.index
    }

    /// The instruments, in quote order.
    pub fn inputs(&self) -> &[CurveInput] {
        &self.inputs
    }
}

#[derive(Debug)]
enum Rate {
    Deposit { from: f64, to: f64, years: f64 },
    Swap(SwapPlan),
}

impl Rate {
    /// The rate the curve implies for this instrument.
    fn implied<T: Real>(&self, curve: &View<T>) -> Result<T> {
        match self {
            Self::Deposit { from, to, years } => {
                Ok((curve.discount(*from)? / curve.discount(*to)? - 1.0) / *years)
            }
            Self::Swap(plan) => {
                let legs = plan.legs(curve, curve)?;
                Ok(legs.overnight / legs.annuity)
            }
        }
    }
}

#[derive(Debug)]
struct Pillar {
    /// Position of its quote.
    quote: usize,
    label: String,
    time: f64,
    rate: Rate,
}

/// The dates of a curve's instruments. Independent of quote values, so it is
/// shared by every snapshot that differs only in quotes.
#[derive(Debug)]
pub(crate) struct CurvePlan {
    clock: Clock,
    pillars: Vec<Pillar>,
}

impl CurvePlan {
    pub(crate) fn new(spec: &OisCurve, as_of: Date, fixings: Option<&Fixings>) -> Result<Self> {
        let clock = Clock {
            reference: as_of,
            day_count: DayCount::Actual365Fixed,
        };
        let mut pillars = Vec::with_capacity(spec.inputs.len());
        for (quote, input) in spec.inputs.iter().enumerate() {
            let (date, rate) = match *input {
                CurveInput::Overnight => deposit(spec.index, as_of, 0, clock)?,
                CurveInput::TomorrowNext => deposit(spec.index, as_of, 1, clock)?,
                CurveInput::Swap(tenor) => {
                    let swap = OvernightSwap::new(spec.index, as_of, tenor)?
                        .with_step(spec.step)?
                        .with_accrual(spec.accrual)
                        .with_payment_lag(spec.payment_lag)?;
                    let end = *swap
                        .schedule()
                        .dates()
                        .last()
                        .ok_or_else(|| Error::invalid("empty schedule"))?;
                    let last = payment_date(spec.index, end, spec.payment_lag)?;
                    let plan = SwapPlan::new(&swap, as_of, fixings, clock, clock)?;
                    (last, Rate::Swap(plan))
                }
            };
            pillars.push(Pillar {
                quote,
                label: input.to_string(),
                time: clock.time(date),
                rate,
            });
        }
        pillars.sort_by(|a, b| a.time.total_cmp(&b.time));
        if let Some(w) = pillars.windows(2).find(|w| w[0].time == w[1].time) {
            return Err(Error::invalid(format!(
                "quotes {:?} and {:?} end on the same date",
                w[0].label, w[1].label
            )));
        }
        Ok(Self { clock, pillars })
    }

    /// Solves for the discount factors that reproduce the quotes.
    pub(crate) fn solve(&self, quotes: &[f64]) -> Result<LogLinear<f64>> {
        let mut nodes = self.first_node::<f64>()?;
        for p in &self.pillars {
            let target = quotes[p.quote];
            let last_time = nodes.times().last().copied().unwrap_or(0.0);
            let last_log = nodes.logs().last().copied().unwrap_or(0.0);
            let reach = MAX_RATE * (p.time - last_time);
            nodes.push_log(p.time, last_log).map_err(Error::invalid)?;
            let root = brent(
                |log| {
                    nodes.set_last_log(log);
                    Ok(p.rate.implied(&View::Nodes(&nodes))? - target)
                },
                last_log - reach,
                last_log + reach,
                1e-15,
            )
            .map_err(|e| match e {
                SolverError::Function(e) => e,
                other => Error::NoConvergence(format!(
                    "cannot fit the {:?} quote of {target}: {other}",
                    p.label
                )),
            })?;
            nodes.set_last_log(root);
        }
        Ok(nodes)
    }

    fn first_node<T: Real>(&self) -> Result<LogLinear<T>> {
        LogLinear::start(0.0, T::from(1.0)).map_err(Error::invalid)
    }

    pub(crate) fn curve(&self, nodes: LogLinear<f64>) -> DiscountCurve {
        DiscountCurve::from_interpolation(self.clock.reference, self.clock.day_count, nodes)
    }

    /// Derivatives of each log discount factor with respect to each quote.
    ///
    /// Differentiates the solved equations, `implied(nodes) = quote`, instead
    /// of the solver: one linear step per pillar gives the exact slope.
    fn jacobian(&self, solved: &LogLinear<f64>) -> Result<Vec<Vec<Dual<WIDTH>>>> {
        let logs = &solved.logs()[1..];

        // How strongly each pillar's rate depends on its own node.
        let mut own = Vec::with_capacity(logs.len());
        let mut nodes = self.first_node::<Dual<WIDTH>>()?;
        for (p, &log) in self.pillars.iter().zip(logs) {
            nodes
                .push_log(p.time, Dual::variable(log, 0))
                .map_err(Error::invalid)?;
            own.push(p.rate.implied(&View::Nodes(&nodes))?.derivative(0));
            nodes.set_last_log(Dual::from(log));
        }

        let mut blocks = Vec::new();
        for first in (0..logs.len()).step_by(WIDTH) {
            let mut nodes = self.first_node::<Dual<WIDTH>>()?;
            for ((p, &log), own) in self.pillars.iter().zip(logs).zip(&own) {
                nodes
                    .push_log(p.time, Dual::from(log))
                    .map_err(Error::invalid)?;
                let drift = p.rate.implied(&View::Nodes(&nodes))?.slopes();
                let slope = std::array::from_fn(|k| {
                    let moved = f64::from(u8::from(p.quote == first + k));
                    (moved - drift[k]) / own
                });
                nodes.set_last_log(Dual::new(log, slope));
            }
            blocks.push(nodes.logs().to_vec());
        }
        Ok(blocks)
    }
}

/// A money-market deposit for one business day.
fn deposit(index: OvernightIndex, as_of: Date, lag: i32, clock: Clock) -> Result<(Date, Rate)> {
    let calendar = index.calendar();
    let start = calendar.add_business_days(as_of, lag)?;
    let end = calendar.add_business_days(start, 1)?;
    let rate = Rate::Deposit {
        from: clock.time(start),
        to: clock.time(end),
        years: index.day_count().year_fraction(start, end),
    };
    Ok((end, rate))
}

/// A solved curve, with derivatives worked out on first use.
#[derive(Debug)]
pub(crate) struct BuiltCurve {
    plan: std::sync::Arc<CurvePlan>,
    nodes: LogLinear<f64>,
    curve: DiscountCurve,
    jacobian: OnceLock<Result<Vec<Vec<Dual<WIDTH>>>>>,
}

impl BuiltCurve {
    pub(crate) fn new(plan: std::sync::Arc<CurvePlan>, quotes: &[f64]) -> Result<Self> {
        let nodes = plan.solve(quotes)?;
        Ok(Self {
            curve: plan.curve(nodes.clone()),
            nodes,
            plan,
            jacobian: OnceLock::new(),
        })
    }

    pub(crate) fn curve(&self) -> &DiscountCurve {
        &self.curve
    }

    pub(crate) fn quote_count(&self) -> usize {
        self.plan.pillars.len()
    }

    /// The curve's nodes carrying derivatives for successive groups of quotes.
    pub(crate) fn lifted(
        &self,
    ) -> Result<impl Iterator<Item = Result<LogLinear<Dual<WIDTH>>>> + '_> {
        let blocks = self
            .jacobian
            .get_or_init(|| self.plan.jacobian(&self.nodes))
            .as_ref()
            .map_err(Clone::clone)?;
        Ok(blocks.iter().map(|logs| {
            let mut nodes = self.plan.first_node()?;
            for (&time, &log) in self.nodes.times().iter().zip(logs).skip(1) {
                nodes.push_log(time, log).map_err(Error::invalid)?;
            }
            Ok(nodes)
        }))
    }
}

/// Reads the unit so that a swap tenor in business days is refused early.
pub(crate) fn check_input(input: CurveInput) -> Result<CurveInput> {
    match input {
        CurveInput::Swap(t) if t.unit() == TimeUnit::Days || t.count() <= 0 => Err(Error::invalid(
            format!("{t} is not a swap tenor; use weeks, months or years"),
        )),
        ok => Ok(ok),
    }
}
