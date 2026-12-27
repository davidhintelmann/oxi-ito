// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation of Gaussian elimination with row exchanges.

/// A square matrix factored so that equations can be solved repeatedly.
#[derive(Debug, Clone)]
pub struct Factored {
    size: usize,
    /// Both triangular factors, row by row; the lower one has a unit diagonal.
    cells: Vec<f64>,
    /// Original position of each row.
    order: Vec<usize>,
}

impl Factored {
    /// Factors a matrix given row by row. Returns `None` if it is singular or
    /// not square.
    pub fn new(size: usize, mut cells: Vec<f64>) -> Option<Self> {
        if cells.len() != size * size {
            return None;
        }
        let mut order: Vec<usize> = (0..size).collect();
        for k in 0..size {
            let largest = |&a: &usize, &b: &usize| {
                let size_of = |r: usize| cells[r * size + k].abs();
                size_of(a).total_cmp(&size_of(b))
            };
            // Keep the diagonal unless another row is clearly larger.
            let best = (k..size).max_by(largest)?;
            let (own, other) = (cells[k * size + k].abs(), cells[best * size + k].abs());
            if other.is_nan() || other == 0.0 {
                return None;
            }
            if own < 0.1 * other {
                order.swap(k, best);
                for j in 0..size {
                    cells.swap(k * size + j, best * size + j);
                }
            }
            let (above, below) = cells.split_at_mut((k + 1) * size);
            let pivot = &above[k * size..];
            for row in below.chunks_exact_mut(size) {
                let factor = row[k] / pivot[k];
                row[k] = factor;
                if factor != 0.0 {
                    for (x, p) in row[k + 1..].iter_mut().zip(&pivot[k + 1..]) {
                        *x -= factor * p;
                    }
                }
            }
        }
        Some(Self { size, cells, order })
    }

    /// Finds `x` with matrix times `x` equal to `right`, for `N` right-hand
    /// sides at once.
    ///
    /// # Panics
    ///
    /// If `right` does not have one entry per row.
    pub fn solve<const N: usize>(&self, right: &[[f64; N]]) -> Vec<[f64; N]> {
        assert_eq!(right.len(), self.size, "one entry per row");
        let mut x: Vec<[f64; N]> = self.order.iter().map(|&i| right[i]).collect();
        let eliminate = |x: &mut [[f64; N]], i: usize, others: std::ops::Range<usize>| {
            for j in others {
                let cell = self.cells[i * self.size + j];
                if cell != 0.0 {
                    let known = x[j];
                    for (a, b) in x[i].iter_mut().zip(known) {
                        *a -= cell * b;
                    }
                }
            }
        };
        for i in 0..self.size {
            eliminate(&mut x, i, 0..i);
        }
        for i in (0..self.size).rev() {
            eliminate(&mut x, i, i + 1..self.size);
            for a in &mut x[i] {
                *a /= self.cells[i * self.size + i];
            }
        }
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn exchanges_rows_and_refuses_singular_matrices() {
        let swapped = Factored::new(2, vec![0.0, 2.0, 4.0, 0.0]).unwrap();
        assert_eq!(swapped.solve(&[[2.0], [8.0]]), [[2.0], [1.0]]);
        assert!(Factored::new(2, vec![1.0, 2.0, 2.0, 4.0]).is_none());
        assert!(Factored::new(2, vec![1.0; 3]).is_none());
    }

    proptest! {
        #[test]
        fn solutions_satisfy_the_equations(
            mut cells in proptest::collection::vec(-1.0f64..1.0, 25),
            x in proptest::array::uniform5(-1.0f64..1.0),
        ) {
            for i in 0..5 {
                cells[i * 5 + (i + 2) % 5] += 6.0;
            }
            let right: Vec<[f64; 1]> = cells
                .chunks(5)
                .map(|row| [row.iter().zip(x).map(|(a, b)| a * b).sum()])
                .collect();
            let found = Factored::new(5, cells).unwrap().solve(&right);
            for (a, b) in found.iter().zip(x) {
                prop_assert!((a[0] - b).abs() < 1e-12);
            }
        }
    }
}
