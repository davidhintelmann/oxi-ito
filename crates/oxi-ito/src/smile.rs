// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from D. Reiswich and U. Wystup, "FX volatility
// smile construction" (2009): https://hdl.handle.net/10419/40186. Interpolation
// between expiries and strikes follows QuantLib's BlackVolatilitySurfaceDelta.

//! Volatility smiles quoted by delta.

use oxi_ito_math::{Dual, Factored, Reach, Real, Spline};
use oxi_ito_time::Date;

use crate::black::black;
use crate::bootstrap::WIDTH;
use crate::{DeltaConvention, Error, OptionKind, Result};

/// Volatilities quoted for one expiry: at the money, and for each delta the risk
/// reversal and butterfly.
///
/// The risk reversal is the volatility of the call less that of the put. See
/// [`Volatility::by_delta`](crate::Volatility::by_delta) for the butterfly.
#[derive(Debug, Clone, PartialEq)]
pub struct DeltaSmile {
    pub(crate) expiry: Date,
    pub(crate) convention: DeltaConvention,
    pub(crate) at_forward: bool,
    pub(crate) at_the_money: f64,
    /// Delta, risk reversal and butterfly.
    pub(crate) wings: Vec<(f64, f64, f64)>,
}

impl DeltaSmile {
    /// Quotes for an expiry. `wings` holds a delta, risk reversal and butterfly at
    /// a time, starting with the largest delta: `(0.25, -0.006, 0.002)`.
    ///
    /// "At the money" is the strike at which a call and a put have opposite
    /// deltas, unless [`with_forward_at_the_money`](Self::with_forward_at_the_money)
    /// is used.
    pub fn new(
        expiry: Date,
        convention: DeltaConvention,
        at_the_money: f64,
        wings: &[(f64, f64, f64)],
    ) -> Self {
        Self {
            expiry,
            convention,
            at_forward: false,
            at_the_money,
            wings: wings.to_vec(),
        }
    }

    /// Takes the forward as the strike that is at the money.
    pub fn with_forward_at_the_money(mut self) -> Self {
        self.at_forward = true;
        self
    }
}

/// What a quoted butterfly means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Butterfly {
    /// As brokers quote it, also called the market strangle: added to the
    /// volatility at the money, it prices a call and a put together, both struck
    /// at the delta that this single volatility gives.
    Broker,
    /// The average of the call's and the put's volatility, less the one at the
    /// money.
    Smile,
}

/// The butterflies of the smiles themselves.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Solved<'a> {
    /// The same as those quoted.
    AsQuoted,
    /// Found by [`DeltaSurface::solve`].
    Fixed(&'a [f64]),
    /// The same, to be given derivatives.
    Moving(&'a [f64]),
}

/// The expiries and conventions of a surface, without its quotes.
#[derive(Debug, Clone)]
pub(crate) struct DeltaSurface {
    pub(crate) rows: Vec<Row>,
    /// Largest delta first.
    pub(crate) levels: Vec<f64>,
    pub(crate) butterfly: Butterfly,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Row {
    pub(crate) expiry: Date,
    convention: DeltaConvention,
    at_forward: bool,
}

impl DeltaSurface {
    /// Splits quotes from their description. Quotes run by expiry: at the money,
    /// then the risk reversal and butterfly of each delta.
    pub(crate) fn new(smiles: &[DeltaSmile]) -> Result<(Self, Vec<f64>)> {
        let Some(first) = smiles.first() else {
            return Err(Error::invalid("give a smile for at least one expiry"));
        };
        let levels: Vec<f64> = first.wings.iter().map(|w| w.0).collect();
        let in_range = levels.iter().all(|&d| d > 0.0 && d < 0.5);
        if levels.is_empty()
            || levels.len() > WIDTH
            || !in_range
            || levels.windows(2).any(|w| w[0] <= w[1])
        {
            return Err(Error::invalid(format!(
                "deltas must lie between 0 and 0.5 and start with the largest, got {levels:?}"
            )));
        }
        let mut quotes = Vec::new();
        for smile in smiles {
            if !smile.wings.iter().map(|w| w.0).eq(levels.iter().copied()) {
                return Err(Error::invalid(format!(
                    "every expiry needs the same deltas, but {} has others",
                    smile.expiry
                )));
            }
            quotes.push(smile.at_the_money);
            quotes.extend(smile.wings.iter().flat_map(|w| [w.1, w.2]));
        }
        let rows = smiles.iter().map(|s| Row {
            expiry: s.expiry,
            convention: s.convention,
            at_forward: s.at_forward,
        });
        let surface = Self {
            rows: rows.collect(),
            levels,
            butterfly: Butterfly::Broker,
        };
        Ok((surface, quotes))
    }

    /// Quotes for each expiry.
    pub(crate) fn width(&self) -> usize {
        1 + 2 * self.levels.len()
    }

    /// Volatilities of one expiry from the lowest strike to the highest, given its
    /// quotes and the butterflies of the smile itself.
    fn nodes<T: Real>(&self, quotes: &[T], butterflies: &[T]) -> Vec<T> {
        let side =
            |i: usize, sign: f64| quotes[0] + butterflies[i] + quotes[1 + 2 * i] * (0.5 * sign);
        let n = self.levels.len();
        let puts = (0..n).rev().map(|i| side(i, -1.0));
        let calls = (0..n).map(|i| side(i, 1.0));
        puts.chain([quotes[0]]).chain(calls).collect()
    }

    /// The smile through the volatilities at an expiry, by strike over forward.
    fn smile<T: Real>(&self, row: Row, nodes: Vec<T>, years: f64, kept: T) -> Result<Spline<T>> {
        let n = self.levels.len();
        let mut strikes = Vec::with_capacity(nodes.len());
        for (i, &volatility) in nodes.iter().enumerate() {
            if volatility.value() <= 0.0 {
                return Err(Error::invalid(format!(
                    "the quotes up to {} give a volatility of {}",
                    row.expiry,
                    volatility.value()
                )));
            }
            let deviation = volatility * years.sqrt();
            let strike = |kind, level| row.convention.strike(kind, level, deviation, kept);
            let x = match i {
                _ if i < n => strike(OptionKind::Put, self.levels[n - 1 - i])?,
                _ if i > n => strike(OptionKind::Call, self.levels[i - n - 1])?,
                _ if row.at_forward => T::from(0.0),
                _ => row.convention.neutral(deviation),
            };
            strikes.push(x.exp());
        }
        if strikes.windows(2).any(|w| w[0].value() >= w[1].value()) {
            return Err(Error::invalid(format!(
                "the quotes up to {} put the strikes of its deltas out of order",
                row.expiry
            )));
        }
        let root = years.sqrt();
        Ok(Spline::cubic(strikes, nodes).with_tails(Reach::Height(root)))
    }

    /// How far the smile misprices each quoted strangle, per unit of forward and
    /// of the square root of time.
    fn gaps<T: Real>(
        &self,
        row: Row,
        quotes: &[T],
        butterflies: &[T],
        years: f64,
        kept: T,
    ) -> Result<Vec<T>> {
        let smile = self.smile(row, self.nodes(quotes, butterflies), years, kept)?;
        let (root, one) = (years.sqrt(), T::from(1.0));
        let mut gaps = Vec::with_capacity(self.levels.len());
        for (i, &level) in self.levels.iter().enumerate() {
            let single = (quotes[0] + quotes[2 + 2 * i]) * root;
            if single.value() <= 0.0 {
                return Err(Error::invalid(format!(
                    "the quotes up to {} give a strangle a volatility below zero",
                    row.expiry
                )));
            }
            let mut gap = T::from(0.0);
            for kind in [OptionKind::Put, OptionKind::Call] {
                let strike = row.convention.strike(kind, level, single, kept)?.exp();
                let own = smile.value(strike) * root;
                // Prices per unit of strike, times the strike.
                gap += black(kind, one / strike, 1.0, own, strike)
                    - black(kind, one / strike, 1.0, single, strike);
            }
            gaps.push(gap / root);
        }
        Ok(gaps)
    }

    /// Derivatives of the mispricing with respect to the smile's butterflies.
    fn jacobian(
        &self,
        row: Row,
        quotes: &[f64],
        butterflies: &[f64],
        years: f64,
        kept: f64,
    ) -> Result<(Vec<f64>, Factored)> {
        let lift = |x: &f64| Dual::<WIDTH>::from(*x);
        let quotes: Vec<_> = quotes.iter().map(lift).collect();
        let moving: Vec<_> = (0..butterflies.len())
            .map(|i| Dual::variable(butterflies[i], i))
            .collect();
        let gaps = self.gaps(row, &quotes, &moving, years, kept.into())?;
        let n = gaps.len();
        let cells = gaps.iter().flat_map(|g| g.slopes()[..n].to_vec()).collect();
        let factored = Factored::new(n, cells).ok_or_else(|| no_smile(row))?;
        Ok((gaps.iter().map(|g| g.value()).collect(), factored))
    }

    /// The butterflies of the smile that reprices every quoted strangle.
    pub(crate) fn solve(
        &self,
        i: usize,
        quotes: &[f64],
        years: f64,
        kept: f64,
    ) -> Result<Vec<f64>> {
        let row = self.rows[i];
        let mut found: Vec<f64> = (0..self.levels.len()).map(|j| quotes[2 + 2 * j]).collect();
        for _ in 0..50 {
            let (gaps, factored) = self.jacobian(row, quotes, &found, years, kept)?;
            let right: Vec<[f64; 1]> = gaps.iter().map(|&g| [g]).collect();
            let steps = factored.solve(&right);
            let largest = steps.iter().fold(0.0f64, |m, s| m.max(s[0].abs()));
            if !largest.is_finite() {
                break;
            }
            // Long steps could leave the range in which a smile exists.
            let share = (0.02 / largest).min(1.0);
            for (x, step) in found.iter_mut().zip(&steps) {
                *x -= share * step[0];
            }
            if largest < 1e-10 {
                return Ok(found);
            }
        }
        Err(no_smile(row))
    }

    /// Solved butterflies with derivatives, from one more Newton step.
    fn lifted<T: Real>(
        &self,
        i: usize,
        quotes: &[T],
        solved: &[f64],
        years: f64,
        kept: T,
    ) -> Result<Vec<T>> {
        let row = self.rows[i];
        let plain: Vec<f64> = quotes.iter().map(|q| q.value()).collect();
        let (_, factored) = self.jacobian(row, &plain, solved, years, kept.value())?;
        let fixed: Vec<T> = solved.iter().map(|&b| T::from(b)).collect();
        let gaps = self.gaps(row, quotes, &fixed, years, kept)?;
        // The inverse, one column at a time.
        let n = solved.len();
        let mut result = fixed;
        for (column, &gap) in gaps.iter().enumerate() {
            let unit: Vec<[f64; 1]> = (0..n).map(|r| [f64::from(u8::from(r == column))]).collect();
            for (x, weight) in result.iter_mut().zip(factored.solve(&unit)) {
                *x += -gap * weight[0];
            }
        }
        Ok(result)
    }

    /// The smile for any expiry up to the last one, or after it with the last
    /// volatilities.
    ///
    /// Total variance at each delta is linear in time. The convention is that of
    /// the next quoted expiry.
    pub(crate) fn at<T: Real>(
        &self,
        expiry: Date,
        years: impl Fn(Date) -> f64,
        quotes: &[T],
        solved: Solved,
        kept: &dyn Fn(Date) -> Result<T>,
    ) -> Result<Spline<T>> {
        let (width, n) = (self.width(), self.levels.len());
        let nodes = |i: usize| -> Result<Vec<T>> {
            let own = &quotes[i * width..(i + 1) * width];
            let butterflies = match solved {
                Solved::Moving(solved) => {
                    let date = self.rows[i].expiry;
                    self.lifted(
                        i,
                        own,
                        &solved[i * n..(i + 1) * n],
                        years(date),
                        kept(date)?,
                    )?
                }
                Solved::Fixed(solved) => {
                    let own = &solved[i * n..(i + 1) * n];
                    own.iter().map(|&b| T::from(b)).collect()
                }
                Solved::AsQuoted => (0..n).map(|j| own[2 + 2 * j]).collect(),
            };
            Ok(self.nodes(own, &butterflies))
        };
        let last = self.rows.len() - 1;
        let after = self.rows.partition_point(|r| r.expiry < expiry).min(last);
        let row = self.rows[after];
        let mut own = nodes(after)?;
        if after > 0 && expiry < row.expiry {
            let before = nodes(after - 1)?;
            let (t0, t1) = (years(self.rows[after - 1].expiry), years(row.expiry));
            let t = years(expiry);
            for (x, y) in own.iter_mut().zip(before) {
                let (w0, w1) = (y * y * t0, *x * *x * t1);
                *x = ((w0 + (w1 - w0) * ((t - t0) / (t1 - t0))) / t).sqrt();
            }
        }
        self.smile(row, own, years(expiry), kept(expiry)?)
    }
}

fn no_smile(row: Row) -> Error {
    Error::NoConvergence(format!(
        "no smile matches the butterflies quoted up to {}; check them, or whether they are \
         those of the smile instead of brokers' strangles",
        row.expiry
    ))
}
