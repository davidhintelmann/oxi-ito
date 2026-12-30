// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation of the method of C. G. J. Jacobi (1846) for the eigenvalues
// of a symmetric matrix.

use crate::hypot;
/// Eigenvalues of a symmetric matrix, largest first, each with its eigenvector of length 1.
///
/// The matrix is given row by row, and only its symmetric part counts.
///
/// ```
/// use oxi_ito_math::symmetric_eigen;
///
/// let found = symmetric_eigen(&[2.0, 1.0, 1.0, 2.0]);
/// assert!((found[0].0 - 3.0).abs() < 1e-15 && (found[1].0 - 1.0).abs() < 1e-15);
/// ```
///
/// # Panics
///
/// If the number of entries is not a square.
pub fn symmetric_eigen(matrix: &[f64]) -> Vec<(f64, Vec<f64>)> {
    let n = matrix.len().isqrt();
    assert_eq!(n * n, matrix.len(), "the matrix must be square");
    let mut a: Vec<f64> = (0..n * n)
        .map(|k| 0.5 * (matrix[k] + matrix[(k % n) * n + k / n]))
        .collect();
    // Each row becomes an eigenvector.
    let mut vectors: Vec<Vec<f64>> = (0..n)
        .map(|i| (0..n).map(|j| f64::from(u8::from(i == j))).collect())
        .collect();
    let total: f64 = a.iter().map(|x| x * x).sum();
    for _ in 0..60 {
        let mut left = 0.0;
        for i in 0..n {
            left += a[i * n + i + 1..(i + 1) * n]
                .iter()
                .map(|x| x * x)
                .sum::<f64>();
        }
        if left <= 1e-32 * total {
            break;
        }
        for p in 0..n {
            for q in p + 1..n {
                let across = a[p * n + q];
                if across == 0.0 {
                    continue;
                }
                // The rotation by which the entry vanishes, by the smaller of two angles.
                let ratio = (a[q * n + q] - a[p * n + p]) / (2.0 * across);
                let tangent = ratio.signum() / (ratio.abs() + hypot(ratio, 1.0));
                let cosine = hypot(tangent, 1.0).recip();
                let sine = tangent * cosine;
                for k in 0..n {
                    let (x, y) = (a[k * n + p], a[k * n + q]);
                    a[k * n + p] = cosine * x - sine * y;
                    a[k * n + q] = sine * x + cosine * y;
                }
                for k in 0..n {
                    let (x, y) = (a[p * n + k], a[q * n + k]);
                    a[p * n + k] = cosine * x - sine * y;
                    a[q * n + k] = sine * x + cosine * y;
                    let (x, y) = (vectors[p][k], vectors[q][k]);
                    vectors[p][k] = cosine * x - sine * y;
                    vectors[q][k] = sine * x + cosine * y;
                }
            }
        }
    }
    let mut result: Vec<_> = (0..n).map(|i| a[i * n + i]).zip(vectors).collect();
    result.sort_by(|x, y| y.0.total_cmp(&x.0));
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn rebuilds_the_matrix(entries in proptest::collection::vec(-1.0f64..1.0, 36)) {
            let n = 6;
            let found = symmetric_eigen(&entries);
            prop_assert!(found.windows(2).all(|w| w[0].0 >= w[1].0));
            for i in 0..n {
                for j in 0..n {
                    let sum: f64 = found.iter().map(|(l, v)| l * v[i] * v[j]).sum();
                    let given = 0.5 * (entries[i * n + j] + entries[j * n + i]);
                    prop_assert!((sum - given).abs() < 1e-13);
                    let product: f64 = (0..n).map(|k| found[i].1[k] * found[j].1[k]).sum();
                    prop_assert!((product - f64::from(u8::from(i == j))).abs() < 1e-13);
                }
            }
        }
    }

    #[test]
    fn special_matrices() {
        assert!(symmetric_eigen(&[]).is_empty());
        assert_eq!(symmetric_eigen(&[0.0; 9])[2].0, 0.0);
        // One factor behind everything.
        let found = symmetric_eigen(&[1.0; 25]);
        assert!((found[0].0 - 5.0).abs() < 1e-14 && found[1].0.abs() < 1e-14);
    }
}
