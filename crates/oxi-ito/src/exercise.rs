// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation of the regression of F. A. Longstaff and E. S. Schwartz, "Valuing
// American options by simulation: a simple least-squares approach" (2001).

//! When to exercise an option early, learnt from simulated paths.

use oxi_ito_math::ln;

use crate::simulation::Moments;

/// Fewer paths than this for each function in a fit do not show when to exercise.
const PATHS_PER_FUNCTION: usize = 5;
const FEWEST: usize = 20;

/// Values further than this many standard deviations out are moved in, because polynomials
/// know nothing about what lies beyond the paths they were fitted to.
const EDGE: f64 = 5.0;

/// Variances far below this, a volatility of about 3%, are all alike.
const LEAST: f64 = 1e-3;

/// Average and one over the standard deviation.
#[derive(Debug, Clone, Copy)]
struct Scale {
    mean: f64,
    density: f64,
}

impl Scale {
    fn of(moments: Moments) -> Self {
        let mean = moments.mean;
        let deviation = (moments.squares / moments.count).sqrt();
        Self {
            mean,
            density: if deviation > 1e-12 * mean.abs().max(1e-300) {
                deviation.recip()
            } else {
                0.0
            },
        }
    }

    fn apply(self, values: &mut [f64]) {
        for x in values {
            *x = ((*x - self.mean) * self.density).clamp(-EDGE, EDGE);
        }
    }
}

/// Functions of the prices that a value is made of. The first is one everywhere.
///
/// They are products of the logarithms of the prices, and powers of what exercise pays. If
/// only the order of the prices matters and not which underlying has which, products use the
/// highest price first, and then the next. A random variance counts like a further price, with
/// the logarithm of a little more, because it can be zero.
#[derive(Debug, Clone)]
pub(crate) struct Shape {
    /// How many prices there are. Variances come after them.
    underlyings: usize,
    variances: usize,
    sorted: bool,
    /// Each product is an earlier one times a logarithm.
    products: Vec<(usize, usize)>,
}

impl Shape {
    pub(crate) fn new(underlyings: usize, variances: usize, sorted: bool) -> Self {
        let n = underlyings + variances;
        let degree = match n {
            1 => 5,
            // Whether to exercise depends much more sharply on a variance close to zero.
            2 if variances == 1 => 6,
            2 => 4,
            3 | 4 => 3,
            5..=12 => 2,
            _ => 1,
        };
        let mut products = Vec::new();
        // Products of one degree, with the last logarithm in each.
        let mut last = vec![(0, 0)];
        for _ in 0..degree {
            let mut next = Vec::new();
            for &(product, least) in &last {
                for factor in least..n {
                    products.push((product, factor));
                    next.push((products.len(), factor));
                }
            }
            last = next;
        }
        Self {
            underlyings,
            variances,
            sorted: sorted && underlyings > 1,
            products,
        }
    }

    /// Place of the first power of what exercise pays.
    fn amount(&self) -> usize {
        1 + self.products.len()
    }

    fn len(&self) -> usize {
        self.amount() + 3 + if self.sorted { 2 * self.underlyings } else { 0 }
    }

    /// Logarithms of prices, first in the order of size if that is what matters.
    fn logarithms(&self, prices: &[&[f64]]) -> Vec<Vec<f64>> {
        let log = |own: &&[f64]| own.iter().map(|&p| ln(p.max(1e-300))).collect();
        let (prices, variances) = prices.split_at(self.underlyings);
        let mut plain: Vec<Vec<f64>> = prices.iter().map(log).collect();
        let log = |own: &&[f64]| own.iter().map(|&v| ln(v + LEAST)).collect();
        let variances: Vec<Vec<f64>> = variances.iter().map(log).collect();
        if !self.sorted {
            plain.extend(variances);
            return plain;
        }
        let mut all = plain.clone();
        let mut one = vec![0.0; plain.len()];
        for path in 0..plain[0].len() {
            for (x, own) in one.iter_mut().zip(&plain) {
                *x = own[path];
            }
            one.sort_unstable_by(|a, b| b.total_cmp(a));
            for (own, x) in all.iter_mut().zip(&one) {
                own[path] = *x;
            }
        }
        all.extend(variances);
        all.extend(plain);
        all
    }

    /// Averages and squares of what is to be scaled, from some paths on one day.
    pub(crate) fn moments(&self, prices: &[&[f64]], amounts: &[f64]) -> Vec<Moments> {
        let logarithms = self.logarithms(prices);
        let all = logarithms.iter().map(|x| Moments::of(x));
        all.chain([Moments::of(amounts)]).collect()
    }

    /// The value of every function for all paths, one function after another.
    pub(crate) fn columns(&self, scales: &Scales, prices: &[&[f64]], amounts: &[f64]) -> Vec<f64> {
        let width = amounts.len();
        let mut logarithms = self.logarithms(prices);
        for (own, scale) in logarithms.iter_mut().zip(&scales.logarithms) {
            scale.apply(own);
        }
        let mut all = vec![1.0; self.len() * width];
        let mut multiply = |at: usize, from: usize, by: &[f64]| {
            let (low, high) = all.split_at_mut(at * width);
            let from = &low[from * width..(from + 1) * width];
            for ((x, a), b) in high[..width].iter_mut().zip(from).zip(by) {
                *x = a * b;
            }
        };
        for (i, &(product, factor)) in self.products.iter().enumerate() {
            multiply(i + 1, product, &logarithms[factor]);
        }
        let first = self.amount();
        let mut scaled = amounts.to_vec();
        scales.amount.apply(&mut scaled);
        multiply(first, 0, &scaled);
        multiply(first + 1, first, &scaled);
        multiply(first + 2, first + 1, &scaled);
        if self.sorted {
            for (i, own) in logarithms[self.underlyings + self.variances..]
                .iter()
                .enumerate()
            {
                multiply(first + 3 + 2 * i, 0, own);
                multiply(first + 4 + 2 * i, first + 3 + 2 * i, own);
            }
        }
        all
    }
}

/// How the functions of one day are scaled.
#[derive(Debug, Clone)]
pub(crate) struct Scales {
    logarithms: Vec<Scale>,
    amount: Scale,
}

impl Scales {
    /// From the moments of all paths on one day.
    pub(crate) fn of(moments: &[Moments]) -> Self {
        let mut all: Vec<Scale> = moments.iter().map(|&x| Scale::of(x)).collect();
        let amount = all.pop();
        Self {
            logarithms: all,
            amount: amount.unwrap_or(Scale {
                mean: 0.0,
                density: 0.0,
            }),
        }
    }
}

/// Sums over paths from which a fit follows.
#[derive(Debug, Clone)]
pub(crate) struct Sums {
    count: usize,
    /// Products of each two functions, for the second no later than the first.
    squares: Vec<f64>,
    /// Products of each function with what the paths pay.
    targets: Vec<f64>,
}

impl Sums {
    pub(crate) fn of(columns: &[f64], targets: &[f64]) -> Self {
        let width = targets.len();
        if width == 0 {
            return Self {
                count: 0,
                squares: Vec::new(),
                targets: Vec::new(),
            };
        }
        let dot = |a: &[f64], b: &[f64]| {
            // Eight sums at once, which is faster and always done in the same way.
            let mut sums = [0.0; 8];
            for (a, b) in a.chunks(8).zip(b.chunks(8)) {
                for ((x, a), b) in sums.iter_mut().zip(a).zip(b) {
                    *x += a * b;
                }
            }
            sums.iter().sum::<f64>()
        };
        let mut squares = Vec::new();
        for (i, own) in columns.chunks(width).enumerate() {
            squares.extend(columns.chunks(width).take(i + 1).map(|x| dot(own, x)));
        }
        Self {
            count: width,
            squares,
            targets: columns.chunks(width).map(|x| dot(x, targets)).collect(),
        }
    }

    pub(crate) fn join(&mut self, other: Self) {
        if self.count == 0 {
            *self = other;
        } else if other.count > 0 {
            self.count += other.count;
            (self.squares.iter_mut().zip(other.squares)).for_each(|(x, y)| *x += y);
            (self.targets.iter_mut().zip(other.targets)).for_each(|(x, y)| *x += y);
        }
    }

    /// The weight of each function, or nothing if there are too few paths. Columns beyond those
    /// of the functions average zero whatever the prices are. They take away chance from the
    /// fit, and their weights are not needed.
    pub(crate) fn weights(&self, shape: &Shape) -> Option<Vec<f64>> {
        if self.count < FEWEST {
            return None;
        }
        let total = self.targets.len();
        let mut all: Vec<usize> = if self.count < PATHS_PER_FUNCTION * total {
            vec![0, shape.amount()]
        } else {
            (0..shape.len()).collect()
        };
        all.extend(shape.len()..total);
        let mut weights = vec![0.0; shape.len()];
        for (&i, x) in all.iter().zip(self.solve(&all)) {
            if let Some(weight) = weights.get_mut(i) {
                *weight = x;
            }
        }
        Some(weights)
    }

    /// Solves the normal equations for some of the functions by Cholesky's method. The one
    /// that adds most comes next, and those that add nothing are left out.
    fn solve(&self, which: &[usize]) -> Vec<f64> {
        let n = which.len();
        let at = |i: usize, j: usize| {
            let (i, j) = (which[i].max(which[j]), which[i].min(which[j]));
            self.squares[i * (i + 1) / 2 + j]
        };
        let scales: Vec<f64> = (0..n)
            .map(|i| at(i, i).sqrt())
            .map(|x| if x > 0.0 { x.recip() } else { 0.0 })
            .collect();
        let mut left: Vec<f64> = scales
            .iter()
            .map(|&x| if x > 0.0 { 1.0 } else { 0.0 })
            .collect();
        // Each column holds the factor for every function, by its place in `which`.
        let mut factors: Vec<Vec<f64>> = Vec::new();
        let mut order: Vec<usize> = Vec::new();
        let mut found: Vec<f64> = Vec::new();
        while order.len() < n {
            let free = (0..n).filter(|i| !order.contains(i));
            let Some(next) = free.reduce(|a, b| if left[b] > left[a] { b } else { a }) else {
                break;
            };
            if left[next] < 1e-10 {
                break;
            }
            let root = left[next].sqrt();
            let mut column = vec![0.0; n];
            for (i, x) in column.iter_mut().enumerate() {
                if order.contains(&i) {
                    continue;
                }
                let known: f64 = factors.iter().map(|f| f[i] * f[next]).sum();
                *x = (at(i, next) * scales[i] * scales[next] - known) / root;
                left[i] -= *x * *x;
            }
            let known: f64 = factors.iter().zip(&found).map(|(f, y)| f[next] * y).sum();
            found.push((self.targets[which[next]] * scales[next] - known) / root);
            factors.push(column);
            order.push(next);
        }
        let mut result = vec![0.0; n];
        for k in (0..order.len()).rev() {
            let later: f64 = (k + 1..order.len())
                .map(|m| factors[k][order[m]] * result[order[m]])
                .sum();
            result[order[k]] = (found[k] - later) / factors[k][order[k]];
        }
        result.iter().zip(&scales).map(|(x, s)| x * s).collect()
    }
}

/// What is known about one day.
#[derive(Debug, Clone)]
pub(crate) enum Fit {
    /// Too few paths to say, so the option is kept.
    Keep,
    /// On the market date, the value of keeping the option.
    Now(f64),
    /// Weights of the functions that give the value of keeping it.
    Later(Scales, Vec<f64>),
}

/// When to exercise.
#[derive(Debug, Clone)]
pub(crate) struct Rule {
    pub(crate) shape: Shape,
    /// For every day but the last.
    pub(crate) fits: Vec<Fit>,
    /// Whether exercise can cost something, so that it may also be best where it pays nothing.
    pub(crate) signed: bool,
    /// How much what is paid moves with each price on the day of exercise, relative to the
    /// forward. Those prices average their forwards, so taking them away removes chance only.
    /// Empty if the averages are not known.
    pub(crate) slopes: Vec<f64>,
}

/// Fits `targets` by a constant and a multiple of each control, and gives the constant first.
pub(crate) fn fit_controls(controls: &[Vec<f64>], targets: &[f64]) -> Vec<f64> {
    let mut columns = vec![1.0; targets.len()];
    controls.iter().for_each(|own| columns.extend(own));
    let which: Vec<usize> = (0..=controls.len()).collect();
    Sums::of(&columns, targets).solve(&which)
}

impl Rule {
    /// Whether exercise is worth a thought.
    pub(crate) fn counts(&self, amount: f64) -> bool {
        self.signed || amount > 0.0
    }

    /// Whether to exercise on each of some paths. `later` is the value at expiry of one unit
    /// paid on the day.
    pub(crate) fn exercises(
        &self,
        day: usize,
        prices: &[&[f64]],
        amounts: &[f64],
        later: f64,
    ) -> Vec<bool> {
        match &self.fits[day] {
            Fit::Keep => vec![false; amounts.len()],
            Fit::Now(kept) => (amounts.iter())
                .map(|&x| self.counts(x) && x * later >= *kept)
                .collect(),
            Fit::Later(scales, weights) => {
                let which: Vec<usize> = (0..amounts.len())
                    .filter(|&i| self.counts(amounts[i]))
                    .collect();
                let mut result = vec![false; amounts.len()];
                if which.is_empty() {
                    return result;
                }
                let (prices, amounts) = gather(&which, prices, amounts);
                let prices: Vec<&[f64]> = prices.iter().map(Vec::as_slice).collect();
                let columns = self.shape.columns(scales, &prices, &amounts);
                let mut kept = vec![0.0; which.len()];
                for (weight, column) in weights.iter().zip(columns.chunks(which.len())) {
                    if *weight != 0.0 {
                        kept.iter_mut()
                            .zip(column)
                            .for_each(|(x, c)| *x += weight * c);
                    }
                }
                for ((&path, amount), kept) in which.iter().zip(&amounts).zip(&kept) {
                    result[path] = amount * later >= *kept;
                }
                result
            }
        }
    }
}

/// Prices and amounts of some paths only.
pub(crate) fn gather(
    which: &[usize],
    prices: &[&[f64]],
    amounts: &[f64],
) -> (Vec<Vec<f64>>, Vec<f64>) {
    let pick = |from: &[f64]| which.iter().map(|&i| from[i]).collect::<Vec<_>>();
    (prices.iter().map(|own| pick(own)).collect(), pick(amounts))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value made of the functions themselves is found again, although some of the functions
    /// say the same.
    #[test]
    fn fits_recover_their_functions() {
        for (n, sorted) in [(1, false), (2, false), (3, true)] {
            let prices: Vec<Vec<f64>> = (0..n)
                .map(|i| {
                    let one = |k: usize| 80.0 + ((k * (37 + 11 * i)) % 101) as f64 * 0.4;
                    (0..2000).map(one).collect()
                })
                .collect();
            let prices: Vec<&[f64]> = prices.iter().map(Vec::as_slice).collect();
            let amounts: Vec<f64> = prices[0].iter().map(|p| 130.0 - p).collect();
            let shape = Shape::new(n, 0, sorted);
            let scales = Scales::of(&shape.moments(&prices, &amounts));
            let columns = shape.columns(&scales, &prices, &amounts);
            let mut targets = vec![0.0; 2000];
            for (k, column) in columns.chunks(2000).enumerate() {
                let weight = 1.0 + 0.1 * k as f64;
                (targets.iter_mut().zip(column)).for_each(|(x, c)| *x += weight * c);
            }
            let mut sums = Sums::of(&[], &[]);
            for start in [0, 1000] {
                let part: Vec<f64> = (columns.chunks(2000))
                    .flat_map(|c| c[start..start + 1000].to_vec())
                    .collect();
                sums.join(Sums::of(&part, &targets[start..start + 1000]));
            }
            let weights = sums.weights(&shape).unwrap_or_default();
            for path in 0..2000 {
                let found = weights.iter().zip(columns.chunks(2000));
                let found: f64 = found.map(|(w, c)| w * c[path]).sum();
                let error = (found - targets[path]).abs();
                assert!(error < 1e-4, "{n} {path}: {error}");
            }
        }
    }

    #[test]
    fn few_paths_give_simple_rules_or_none() {
        let shape = Shape::new(1, 0, false);
        let fit = |count: usize| {
            let prices: Vec<f64> = (0..count).map(|i| 90.0 + i as f64 / 10.0).collect();
            let amounts: Vec<f64> = prices.iter().map(|p| 100.0 - p).collect();
            let scales = Scales::of(&shape.moments(&[&prices], &amounts));
            let columns = shape.columns(&scales, &[&prices], &amounts);
            Sums::of(&columns, &amounts).weights(&shape)
        };
        assert!(fit(19).is_none());
        let used = |w: Option<Vec<f64>>| w.map(|w| w.iter().filter(|x| **x != 0.0).count());
        assert!(used(fit(30)).is_some_and(|n| n <= 2));
        assert!(fit(100).is_some());
    }
}
