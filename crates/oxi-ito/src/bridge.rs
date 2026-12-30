// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation of the Brownian bridge, as described by R. E. Caflisch,
// W. Morokoff and A. Owen, "Valuation of mortgage-backed securities using Brownian
// bridges to reduce effective dimension" (1997).

/// The order in which a Brownian motion is drawn: its end first, then the middle, and so
/// on. Most of what matters for a payoff then depends on the first few draws, which are
/// those that Sobol points spread best.
#[derive(Debug, Clone)]
pub(crate) struct Bridge {
    steps: Vec<Build>,
    /// One over the square root of the length of each step.
    scales: Vec<f64>,
}

/// How one point follows from those next to it that were drawn before.
#[derive(Debug, Clone, Copy)]
struct Build {
    at: usize,
    /// The nearest points before and after, with their weights.
    before: Option<(usize, f64)>,
    after: Option<(usize, f64)>,
    deviation: f64,
}

impl Bridge {
    /// For a motion watched at times that increase from above zero.
    pub(crate) fn new(times: &[f64]) -> Self {
        let count = times.len();
        let time = |i: Option<usize>| i.map_or(0.0, |i| times[i]);
        let mut steps = Vec::with_capacity(count);
        // Points from the first to the one before the second are missing, and the second
        // is known.
        let mut gaps = std::collections::VecDeque::new();
        if count > 0 {
            steps.push(Build {
                at: count - 1,
                before: None,
                after: None,
                deviation: times[count - 1].sqrt(),
            });
            gaps.push_back((0, count - 1));
        }
        while let Some((first, end)) = gaps.pop_front() {
            if first == end {
                continue;
            }
            let before = first.checked_sub(1);
            let (start, stop) = (time(before), times[end]);
            // The point closest to the middle in time.
            let middle = 0.5 * (start + stop);
            let above = first + times[first..end].partition_point(|&t| t < middle);
            let at = match above {
                a if a == first => first,
                a if a == end => end - 1,
                a if times[a] - middle < middle - times[a - 1] => a,
                a => a - 1,
            };
            let (left, right) = (times[at] - start, stop - times[at]);
            steps.push(Build {
                at,
                before: before.map(|b| (b, right / (left + right))),
                after: Some((end, left / (left + right))),
                deviation: (left * right / (left + right)).sqrt(),
            });
            gaps.push_back((first, at));
            gaps.push_back((at + 1, end));
        }
        let scales = (0..count)
            .map(|i| (times[i] - time(i.checked_sub(1))).sqrt().recip())
            .collect();
        Self { steps, scales }
    }

    /// Number of steps.
    pub(crate) fn len(&self) -> usize {
        self.steps.len()
    }

    /// Turns independent normal draws into those of each step. Both hold the draws of
    /// `width` paths for one step after another.
    pub(crate) fn build(&self, draws: &[f64], moves: &mut [f64], width: usize) {
        for (k, step) in self.steps.iter().enumerate() {
            let z = &draws[k * width..(k + 1) * width];
            // The points around lie before and after this one.
            let (low, rest) = moves.split_at_mut(step.at * width);
            let (own, high) = rest.split_at_mut(width);
            for (x, z) in own.iter_mut().zip(z) {
                *x = step.deviation * z;
            }
            if let Some((i, weight)) = step.before {
                for (x, y) in own.iter_mut().zip(&low[i * width..(i + 1) * width]) {
                    *x += weight * y;
                }
            }
            if let Some((i, weight)) = step.after {
                let i = i - step.at - 1;
                for (x, y) in own.iter_mut().zip(&high[i * width..(i + 1) * width]) {
                    *x += weight * y;
                }
            }
        }
        for i in (0..self.scales.len()).rev() {
            let (low, rest) = moves.split_at_mut(i * width);
            let own = &mut rest[..width];
            if i > 0 {
                for (x, y) in own.iter_mut().zip(&low[(i - 1) * width..]) {
                    *x = (*x - y) * self.scales[i];
                }
            } else {
                own.iter_mut().for_each(|x| *x *= self.scales[0]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_independent_and_of_unit_size() {
        // The matrix that takes draws to steps must be orthogonal.
        for times in [
            vec![0.7],
            vec![0.1, 1.0],
            vec![0.01, 0.5, 0.52, 0.9, 1.4, 5.0, 5.1],
            (1..40).map(|i| f64::from(i * i)).collect(),
        ] {
            let n = times.len();
            let bridge = Bridge::new(&times);
            // Path i has draw i equal to one and the others zero.
            let mut draws = vec![0.0; n * n];
            (0..n).for_each(|i| draws[i * n + i] = 1.0);
            let mut moves = vec![0.0; n * n];
            bridge.build(&draws, &mut moves, n);
            for i in 0..n {
                for j in 0..n {
                    let product: f64 = (0..n).map(|k| moves[i * n + k] * moves[j * n + k]).sum();
                    let expected = f64::from(u8::from(i == j));
                    assert!((product - expected).abs() < 1e-12, "{i} {j}: {product}");
                }
            }
            // The end depends on the first draw only.
            let end = |k: usize| -> f64 {
                let start = |i: usize| if i > 0 { times[i - 1] } else { 0.0 };
                (0..n)
                    .map(|i| moves[i * n + k] * (times[i] - start(i)).sqrt())
                    .sum()
            };
            assert!((end(0) - times[n - 1].sqrt()).abs() < 1e-12);
            assert!((1..n).all(|k| end(k).abs() < 1e-12));
        }
    }
}
