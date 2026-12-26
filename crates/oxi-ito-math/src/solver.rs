// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, written from the description in R. P. Brent,
// "Algorithms for Minimization Without Derivatives" (1973), chapter 4.
// QuantLib's solver was not used as a source.

use std::fmt;

/// Why no root was found.
#[derive(Debug, Clone, PartialEq)]
pub enum SolverError<E> {
    /// The function has the same sign at both ends.
    NotBracketed {
        /// Function value at the lower end.
        low: f64,
        /// Function value at the upper end.
        high: f64,
    },
    /// The iteration limit was reached.
    TooManySteps,
    /// The function returned NaN or an infinity.
    NotFinite,
    /// The function itself failed.
    Function(E),
}

impl<E: fmt::Display> fmt::Display for SolverError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBracketed { low, high } => {
                write!(f, "no sign change: f(low) = {low}, f(high) = {high}")
            }
            Self::TooManySteps => f.write_str("iteration limit reached"),
            Self::NotFinite => f.write_str("function value is not finite"),
            Self::Function(e) => write!(f, "{e}"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for SolverError<E> {}

/// Finds a root of `f` between `low` and `high` to within `accuracy`.
///
/// Combines bisection, which always converges, with secant and inverse
/// quadratic steps when they stay inside the bracket and shrink fast enough.
///
/// ```
/// let root = oxi_ito_math::brent(|x| Ok::<_, String>(x * x - 2.0), 0.0, 2.0, 1e-14)?;
/// assert!((root - 2f64.sqrt()).abs() < 1e-13);
/// # Ok::<(), oxi_ito_math::SolverError<String>>(())
/// ```
pub fn brent<E>(
    mut f: impl FnMut(f64) -> Result<f64, E>,
    low: f64,
    high: f64,
    accuracy: f64,
) -> Result<f64, SolverError<E>> {
    let mut eval = |x: f64| {
        let y = f(x).map_err(SolverError::Function)?;
        if y.is_finite() {
            Ok(y)
        } else {
            Err(SolverError::NotFinite)
        }
    };
    // `best` is the current estimate, `other` the opposite end of the bracket,
    // and `previous` the estimate one step earlier.
    let (mut previous, mut f_previous) = (low, eval(low)?);
    let (mut best, mut f_best) = (high, eval(high)?);
    if f_previous == 0.0 {
        return Ok(previous);
    }
    if f_best != 0.0 && (f_previous > 0.0) == (f_best > 0.0) {
        return Err(SolverError::NotBracketed {
            low: f_previous,
            high: f_best,
        });
    }
    let (mut other, mut f_other) = (previous, f_previous);
    let mut step = best - previous;
    let mut step_before = step;

    for _ in 0..200 {
        if f_other.abs() < f_best.abs() {
            (previous, f_previous) = (best, f_best);
            std::mem::swap(&mut best, &mut other);
            std::mem::swap(&mut f_best, &mut f_other);
        }
        let tolerance = 2.0 * f64::EPSILON * best.abs() + 0.5 * accuracy;
        let half = 0.5 * (other - best);
        if half.abs() <= tolerance || f_best == 0.0 {
            return Ok(best);
        }

        let mut trial = half;
        let mut trial_before = half;
        if step_before.abs() >= tolerance && f_previous.abs() > f_best.abs() {
            let s = f_best / f_previous;
            // The interpolated step is `num / den`.
            let (num, den) = if previous == other {
                (2.0 * half * s, 1.0 - s)
            } else {
                let (q, r) = (f_previous / f_other, f_best / f_other);
                (
                    s * (2.0 * half * q * (q - r) - (best - previous) * (r - 1.0)),
                    (q - 1.0) * (r - 1.0) * (s - 1.0),
                )
            };
            let (num, den) = if num > 0.0 { (num, -den) } else { (-num, den) };
            let inside = 2.0 * num < 3.0 * half * den - (tolerance * den).abs();
            let shrinking = num < (0.5 * step_before * den).abs();
            if inside && shrinking {
                trial = num / den;
                trial_before = step;
            }
        }
        step = trial;
        step_before = trial_before;

        (previous, f_previous) = (best, f_best);
        best += if step.abs() > tolerance {
            step
        } else {
            tolerance.copysign(half)
        };
        f_best = eval(best)?;
        if (f_best > 0.0) == (f_other > 0.0) {
            (other, f_other) = (previous, f_previous);
            step = best - previous;
            step_before = step;
        }
    }
    Err(SolverError::TooManySteps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn count(f: impl Fn(f64) -> f64, low: f64, high: f64) -> (f64, u32) {
        let mut calls = 0;
        let root = brent(
            |x| {
                calls += 1;
                Ok::<_, String>(f(x))
            },
            low,
            high,
            1e-14,
        );
        (root.unwrap(), calls)
    }

    #[test]
    fn solves_standard_problems() {
        let (root, calls) = count(|x| x.cos() - x, 0.0, 1.0);
        assert!((root - 0.739_085_133_215_160_6).abs() < 1e-14);
        assert!(calls < 15, "{calls} calls");
        let (root, calls) = count(|x| (x - 1.0).powi(9), -3.0, 7.5);
        assert!((root - 1.0).abs() < 1e-2);
        assert!(calls < 200, "{calls} calls");
        assert_eq!(count(|x| x, 0.0, 1.0).0, 0.0);
        assert_eq!(count(|x| x, -1.0, 0.0).0, 0.0);
    }

    #[test]
    fn reports_failures() {
        let bad = brent(|x| Ok::<_, String>(x * x + 1.0), -1.0, 1.0, 1e-10);
        assert!(matches!(bad, Err(SolverError::NotBracketed { .. })));
        let nan = brent(|_| Ok::<_, String>(f64::NAN), -1.0, 1.0, 1e-10);
        assert_eq!(nan, Err(SolverError::NotFinite));
        let own = brent(|_| Err::<f64, _>("no"), -1.0, 1.0, 1e-10);
        assert_eq!(own, Err(SolverError::Function("no")));
    }

    proptest! {
        #[test]
        fn finds_cubic_roots(root in -5.0f64..5.0, a in 0.1f64..4.0) {
            let f = |x: f64| (x - root) * ((x - root) * (x - root) + a);
            let (found, calls) = count(f, -10.0, 11.0);
            prop_assert!((found - root).abs() < 1e-12);
            prop_assert!(calls < 60);
        }
    }
}
