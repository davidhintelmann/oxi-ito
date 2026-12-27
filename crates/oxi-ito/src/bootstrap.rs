// SPDX-License-Identifier: BSD-3-Clause
// Ported from QuantLib v1.44.1: ql/termstructures/yield/oisratehelper.cpp,
// ql/termstructures/yield/ratehelpers.cpp,
// ql/termstructures/yield/overnightindexfutureratehelper.cpp
// Copyright (C) 2009, 2012 Roland Lichters
// Copyright (C) 2009, 2012 Ferdinando Ametrano
// Copyright (C) 2000, 2001, 2002, 2003 RiskMap srl
// Copyright (C) 2003, 2004, 2005, 2006, 2007, 2008 StatPro Italia srl
// Copyright (C) 2007, 2008, 2009, 2015 Ferdinando Ametrano
// Copyright (C) 2007, 2009 Roland Lichters
// Copyright (C) 2015 Maddalena Zanzi
// Copyright (C) 2015 Paolo Mazzocchi
// Copyright (C) 2018 Matthias Lungwitz
// Copyright (C) 2018 Roy Zywina
// Copyright (C) 2019, 2020 Eisuke Tani
// The solving loop and the derivative step are independent implementations.

use std::sync::{Arc, OnceLock};

use oxi_ito_math::{Dual, Factored, Interpolation, Nodes, Real, SolverError, brent};
use oxi_ito_time::{Convention, Date, DayCount, Schedule, Tenor, TimeUnit};

use crate::curve::View;
use crate::market::Fixings;
use crate::plan::{Clock, Interest, SwapPlan, payment_date};
use crate::spec::Common;
use crate::term_swap::TermPlan;
use crate::{
    CurveInput, CurveSpec, DiscountCurve, Error, OisCurve, OvernightAccrual, OvernightSwap,
    RateIndex, Result, TermCurve, TermSwap,
};

/// Quote directions carried at once when differentiating.
pub(crate) const WIDTH: usize = 8;

/// A curve's nodes, carrying derivatives for successive groups of quotes.
pub(crate) type Blocks = Vec<Nodes<Dual<WIDTH>>>;

/// Largest continuously compounded forward rate the solver looks for.
const MAX_RATE: f64 = 1.0;

/// Steps allowed when solving for all nodes at once.
const MAX_STEPS: usize = 50;

/// What an instrument pays, as far as its fair rate is concerned.
#[derive(Debug)]
enum Rate {
    /// Simple interest between two times.
    Simple {
        from: f64,
        to: f64,
        years: f64,
    },
    /// Compounded overnight interest, some of it perhaps already fixed.
    Overnight {
        interest: Interest,
        years: f64,
    },
    OvernightSwap(SwapPlan),
    TermSwap(TermPlan),
}

impl Rate {
    /// The rate the curves imply for this instrument.
    fn implied<T: Real>(&self, curve: &View<T>, discount: &View<T>) -> Result<T> {
        match self {
            Self::Simple { from, to, years } => {
                Ok((curve.discount(*from)? / curve.discount(*to)? - 1.0) / *years)
            }
            Self::Overnight { interest, years } => Ok(interest.value(curve)? / *years),
            Self::OvernightSwap(plan) => {
                let legs = plan.legs(curve, discount)?;
                Ok(legs.overnight / legs.annuity)
            }
            Self::TermSwap(plan) => {
                let legs = plan.legs(curve, discount)?;
                Ok(legs.floating / legs.fixed_annuity)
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
    /// Convexity adjustment, for instruments quoted as a price.
    future: Option<f64>,
}

impl Pillar {
    /// The quote the curves imply.
    fn implied<T: Real>(&self, curve: &View<T>, discount: Option<&View<T>>) -> Result<T> {
        let rate = self.rate.implied(curve, discount.unwrap_or(curve))?;
        Ok(match self.future {
            None => rate,
            Some(convexity) => (-rate - convexity + 1.0) * 100.0,
        })
    }
}

/// The dates of a curve's instruments. Independent of quote values, so it is
/// shared by every snapshot that differs only in quotes.
#[derive(Debug)]
pub(crate) struct CurvePlan {
    clock: Clock,
    interpolation: Interpolation,
    pillars: Vec<Pillar>,
}

/// The clock of every curve built from quotes.
pub(crate) fn quoted_clock(as_of: Date) -> Clock {
    Clock {
        reference: as_of,
        day_count: DayCount::Actual365Fixed,
    }
}

/// Everything needed to work out an instrument's dates.
struct Dates<'a> {
    index: RateIndex,
    as_of: Date,
    fixings: Option<&'a Fixings>,
    clock: Clock,
    discount: Clock,
}

impl CurvePlan {
    /// `discount` is the clock of the curve that discounts the quoted swaps, if
    /// that is another curve.
    pub(crate) fn new(
        spec: &CurveSpec,
        as_of: Date,
        fixings: Option<&Fixings>,
        discount: Option<Clock>,
    ) -> Result<Self> {
        let clock = quoted_clock(as_of);
        let dates = Dates {
            index: spec.index(),
            as_of,
            fixings,
            clock,
            discount: discount.unwrap_or(clock),
        };
        let Common {
            inputs,
            convexity,
            interpolation,
            ..
        } = spec.common();
        let mut pillars = Vec::with_capacity(inputs.len());
        for (quote, (&input, &convexity)) in inputs.iter().zip(convexity).enumerate() {
            let (time, rate) = dates.pillar(spec, input)?;
            pillars.push(Pillar {
                quote,
                label: input.to_string(),
                time,
                rate,
                future: matches!(input, CurveInput::Future { .. }).then_some(convexity),
            });
        }
        pillars.sort_by(|a, b| a.time.total_cmp(&b.time));
        if let Some(w) = pillars.windows(2).find(|w| w[0].time == w[1].time) {
            return Err(Error::invalid(format!(
                "quotes {:?} and {:?} end on the same date",
                w[0].label, w[1].label
            )));
        }
        Ok(Self {
            clock,
            interpolation: *interpolation,
            pillars,
        })
    }

    /// Solves for the discount factors that reproduce the quotes.
    fn solve(&self, quotes: &[f64], discount: Option<&DiscountCurve>) -> Result<Nodes<f64>> {
        let view = discount.map(View::Constant);
        let mut nodes = Nodes::start(self.interpolation);
        for p in &self.pillars {
            let target = quotes[p.quote];
            let last_time = nodes.times().last().copied().unwrap_or(0.0);
            let last_log = nodes.logs().last().copied().unwrap_or(0.0);
            let reach = MAX_RATE * (p.time - last_time);
            nodes.push_log(p.time, last_log).map_err(Error::invalid)?;
            let root = brent(
                |log| {
                    nodes.set_last_log(log);
                    Ok(p.implied(&View::Nodes(&nodes), view.as_ref())? - target)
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
        if self.interpolation.is_local() {
            Ok(nodes)
        } else {
            self.solve_together(nodes, quotes, discount)
        }
    }

    /// Newton's method on every node at once, for interpolations in which later
    /// nodes affect earlier times.
    fn solve_together(
        &self,
        start: Nodes<f64>,
        quotes: &[f64],
        discount: Option<&DiscountCurve>,
    ) -> Result<Nodes<f64>> {
        let build = |logs: Vec<f64>| {
            Nodes::from_logs(self.interpolation, start.times().to_vec(), logs)
                .map_err(Error::invalid)
        };
        let constant = discount.map(View::Constant);
        // Errors in the quotes, and the largest of them.
        let misfit = |nodes: &Nodes<f64>| -> Result<(Vec<[f64; 1]>, f64)> {
            let view = View::Nodes(nodes);
            let one = |p: &Pillar| Ok([quotes[p.quote] - p.implied(&view, constant.as_ref())?]);
            let errors: Vec<_> = self.pillars.iter().map(one).collect::<Result<_>>()?;
            let worst = errors.iter().fold(0.0f64, |a, e| a.max(e[0].abs()));
            Ok((errors, worst))
        };
        let mut nodes = build(start.logs().to_vec())?;
        let (mut errors, mut worst) = misfit(&nodes)?;
        for _ in 0..MAX_STEPS {
            let step = self.factored(&nodes, discount)?.solve(&errors);
            let mut share = 1.0;
            loop {
                let moved = step.iter().zip(&nodes.logs()[1..]);
                let moved = moved.map(|(s, log)| log + share * s[0]);
                let next = build(std::iter::once(0.0).chain(moved).collect())?;
                let (new_errors, new_worst) = misfit(&next)?;
                // Below this, rounding decides which misfit is smaller.
                if new_worst <= worst.max(1e-11) || share < 1e-3 {
                    (nodes, errors, worst) = (next, new_errors, new_worst);
                    break;
                }
                share /= 2.0;
            }
            let largest = step.iter().fold(0.0f64, |a, s| a.max(s[0].abs()));
            if share == 1.0 && largest < 1e-13 {
                return Ok(nodes);
            }
        }
        Err(Error::NoConvergence(format!(
            "the {} curve did not settle after {MAX_STEPS} steps; quotes are missed by up to {worst}",
            self.interpolation
        )))
    }

    /// Derivatives of each implied quote with respect to each log discount
    /// factor, ready for solving.
    fn factored(&self, nodes: &Nodes<f64>, discount: Option<&DiscountCurve>) -> Result<Factored> {
        let size = self.pillars.len();
        let mut cells = vec![0.0; size * size];
        let discount = discount.map(View::<Dual<WIDTH>>::Constant);
        for first in (0..size).step_by(WIDTH) {
            let place = |i: usize, &log: &f64| match i.checked_sub(first + 1) {
                Some(k) if k < WIDTH => Dual::variable(log, k),
                _ => Dual::from(log),
            };
            let logs = nodes.logs().iter().enumerate();
            let logs = logs.map(|(i, log)| place(i, log)).collect();
            let lifted = Nodes::from_logs(self.interpolation, nodes.times().to_vec(), logs);
            let lifted = lifted.map_err(Error::invalid)?;
            // With a local interpolation, earlier instruments cannot depend on
            // these nodes.
            let from = if self.interpolation.is_local() {
                first
            } else {
                0
            };
            for (i, p) in self.pillars.iter().enumerate().skip(from) {
                let implied = p.implied(&View::Nodes(&lifted), discount.as_ref())?;
                let count = WIDTH.min(size - first);
                let row = &mut cells[i * size + first..][..count];
                row.copy_from_slice(&implied.slopes()[..count]);
            }
        }
        Factored::new(size, cells)
            .ok_or_else(|| Error::NoConvergence("the quotes do not determine the curve".to_owned()))
    }
}

impl Dates<'_> {
    /// When an instrument last reads the curve, and what it pays.
    fn pillar(&self, spec: &CurveSpec, input: CurveInput) -> Result<(f64, Rate)> {
        let index = self.index;
        let calendar = index.calendar();
        let spot = || Ok::<_, Error>(calendar.add_business_days(self.as_of, index.spot_days())?);
        match input {
            CurveInput::Overnight | CurveInput::TomorrowNext => {
                let wait = i32::from(input == CurveInput::TomorrowNext);
                let start = calendar.add_business_days(self.as_of, wait)?;
                Ok(self.simple(start, calendar.add_business_days(start, 1)?))
            }
            CurveInput::Deposit(tenor) => {
                let start = spot()?;
                Ok(self.simple(start, index.loan_date(start, tenor)?))
            }
            CurveInput::Fra { start, .. } => {
                let start = index.loan_date(spot()?, Tenor::new(start as i32, TimeUnit::Months))?;
                Ok(self.simple(start, index.maturity_date(start)?))
            }
            CurveInput::Future { year, month } => self.future(year, month),
            CurveInput::Swap(tenor) => match spec {
                CurveSpec::Ois(spec) => self.overnight_swap(spec, tenor),
                CurveSpec::Term(spec) => self.term_swap(spec, tenor),
            },
        }
    }

    fn simple(&self, start: Date, end: Date) -> (f64, Rate) {
        let (from, to) = (self.clock.time(start), self.clock.time(end));
        let years = self.index.day_count().year_fraction(start, end);
        (to, Rate::Simple { from, to, years })
    }

    fn future(&self, year: i32, month: u32) -> Result<(f64, Rate)> {
        let start = third_wednesday(year, month)?;
        match self.index {
            RateIndex::Term(index) => {
                if start < self.as_of {
                    return Err(Error::invalid(format!(
                        "the {index} future of {start} has expired"
                    )));
                }
                Ok(self.simple(start, self.index.maturity_date(start)?))
            }
            RateIndex::Overnight(index) => {
                let end = future_end(year, month)?;
                if end <= self.as_of {
                    return Err(Error::invalid(format!(
                        "the {index} future of {start} has expired"
                    )));
                }
                let (interest, years) = Interest::single(
                    index,
                    (start, end, end),
                    OvernightAccrual::default(),
                    self.as_of,
                    self.fixings,
                    self.clock,
                )?;
                let last = index.calendar().adjust(end, Convention::Following)?;
                Ok((self.clock.time(last), Rate::Overnight { interest, years }))
            }
        }
    }

    fn overnight_swap(&self, spec: &OisCurve, tenor: Tenor) -> Result<(f64, Rate)> {
        let swap = OvernightSwap::new(spec.index(), self.as_of, tenor)?
            .with_step(spec.step)?
            .with_accrual(spec.accrual)
            .with_payment_lag(spec.payment_lag)?;
        let end = last_date(swap.schedule())?;
        let last = payment_date(spec.index(), end, spec.payment_lag)?;
        let plan = SwapPlan::new(&swap, self.as_of, self.fixings, self.clock, self.discount)?;
        Ok((self.clock.time(last), Rate::OvernightSwap(plan)))
    }

    fn term_swap(&self, spec: &TermCurve, tenor: Tenor) -> Result<(f64, Rate)> {
        let swap = TermSwap::new(spec.index(), self.as_of, tenor)?
            .with_fixed_step(spec.fixed_step)?
            .with_fixed_day_count(spec.fixed_day_count)?;
        let end = self.clock.time(last_date(swap.fixed_schedule())?);
        let plan = TermPlan::new(&swap, self.as_of, self.fixings, self.clock, self.discount)?;
        Ok((end.max(plan.last_forecast()), Rate::TermSwap(plan)))
    }
}

fn last_date(schedule: &Schedule) -> Result<Date> {
    let last = schedule.dates().last().copied();
    last.ok_or_else(|| Error::invalid("empty schedule"))
}

/// The usual start of the months covered by an interest rate future.
pub(crate) fn third_wednesday(year: i32, month: u32) -> Result<Date> {
    let fifteenth = Date::new(year, month, 15)?;
    // Weekdays count from Monday, so Wednesday is 2.
    let wait = (2 + 7 - fifteenth.weekday()) % 7;
    Ok(fifteenth.add_days(wait as i32)?)
}

/// End of the three months covered by a future on an overnight rate.
pub(crate) fn future_end(year: i32, month: u32) -> Result<Date> {
    if month > 9 {
        third_wednesday(year + 1, month - 9)
    } else {
        third_wednesday(year, month + 3)
    }
}

/// A solved curve, with derivatives worked out on first use.
#[derive(Debug)]
pub(crate) struct BuiltCurve {
    plan: Arc<CurvePlan>,
    curve: DiscountCurve,
    /// The curve that discounts the quoted swaps, if that is another curve.
    discount: Option<DiscountCurve>,
    factored: OnceLock<Result<Factored>>,
    /// Derivatives with respect to this curve's own quotes.
    own: OnceLock<Result<Blocks>>,
    /// The same for each curve it depends on, by name.
    others: Vec<(String, OnceLock<Result<Blocks>>)>,
}

impl BuiltCurve {
    /// `others` names the quoted curves that `discount` depends on, itself
    /// included.
    pub(crate) fn new(
        plan: Arc<CurvePlan>,
        quotes: &[f64],
        discount: Option<DiscountCurve>,
        others: Vec<String>,
    ) -> Result<Self> {
        let nodes = plan.solve(quotes, discount.as_ref())?;
        let Clock {
            reference,
            day_count,
        } = plan.clock;
        Ok(Self {
            curve: DiscountCurve::from_interpolation(reference, day_count, nodes),
            plan,
            discount,
            factored: OnceLock::new(),
            own: OnceLock::new(),
            others: others.into_iter().map(|n| (n, OnceLock::new())).collect(),
        })
    }

    pub(crate) fn curve(&self) -> &DiscountCurve {
        &self.curve
    }

    fn nodes(&self) -> Result<&Nodes<f64>> {
        let nodes = self.curve.nodes();
        nodes.ok_or_else(|| Error::invalid("a solved curve has nodes"))
    }

    /// Turns the change in each implied quote that is still to be made up into
    /// changes of the nodes.
    ///
    /// Differentiates the solved equations, `implied(nodes) = quote`, instead of
    /// the solver, so slopes are exact.
    fn lift(&self, changes: &[[f64; WIDTH]]) -> Result<Nodes<Dual<WIDTH>>> {
        let nodes = self.nodes()?;
        let factored = self
            .factored
            .get_or_init(|| self.plan.factored(nodes, self.discount.as_ref()));
        let slopes = factored.as_ref().map_err(Clone::clone)?.solve(changes);
        let lifted = nodes.logs()[1..].iter().zip(slopes);
        let lifted = lifted.map(|(&log, slope)| Dual::new(log, slope));
        let logs = std::iter::once(Dual::from(0.0)).chain(lifted).collect();
        Nodes::from_logs(nodes.kind(), nodes.times().to_vec(), logs).map_err(Error::invalid)
    }

    /// Derivatives of the nodes with respect to the curve's own quotes.
    pub(crate) fn own(&self) -> Result<&Blocks> {
        let blocks = self.own.get_or_init(|| {
            let pillars = &self.plan.pillars;
            let firsts = (0..pillars.len()).step_by(WIDTH);
            let block = |first| {
                let unit =
                    |p: &Pillar| std::array::from_fn(|k| f64::from(u8::from(p.quote == first + k)));
                self.lift(&pillars.iter().map(unit).collect::<Vec<_>>())
            };
            firsts.map(block).collect()
        });
        blocks.as_ref().map_err(Clone::clone)
    }

    /// Derivatives of the nodes with respect to the quotes of another curve,
    /// given those of the curve used for discounting.
    pub(crate) fn through(&self, name: &str, discount: &Blocks) -> Result<&Blocks> {
        let found = self.others.iter().find(|(n, _)| n == name);
        let (_, cell) = found.ok_or_else(|| Error::MissingCurve(name.to_owned()))?;
        let blocks = cell.get_or_init(|| {
            let block = |moved| {
                let (own, moved) = (View::Constant(&self.curve), View::Nodes(moved));
                let drift = |p: &Pillar| {
                    let implied = p.implied::<Dual<WIDTH>>(&own, Some(&moved))?;
                    Ok(implied.slopes().map(|s| -s))
                };
                let pillars = self.plan.pillars.iter();
                self.lift(&pillars.map(drift).collect::<Result<Vec<_>>>()?)
            };
            discount.iter().map(block).collect()
        });
        blocks.as_ref().map_err(Clone::clone)
    }
}
