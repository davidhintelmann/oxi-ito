// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

//! Numerical building blocks for oxi-ito.
//!
//! Code written against [`Real`] runs on plain `f64` for values, or on [`Dual`]
//! for values together with exact first derivatives:
//!
//! ```
//! use oxi_ito_math::{Dual, Real};
//!
//! fn discount<T: Real>(rate: T, years: f64) -> T {
//!     (-rate * years).exp()
//! }
//!
//! let df = discount(Dual::<1>::variable(0.03, 0), 10.0);
//! assert_eq!(df.value(), discount(0.03, 10.0));
//! assert!((df.derivative(0) - -10.0 * df.value()).abs() < 1e-14);
//! ```

mod bivariate;
mod curved;
mod hermite;
mod interpolation;
mod linear;
mod normal;
mod quadrature;
mod real;
mod solver;
mod spline;
mod symmetric;

pub use bivariate::bivariate_normal_cdf;
pub use curved::Curved;
pub use hermite::gauss_hermite;
pub use interpolation::{Interpolation, InterpolationError, Nodes, UnknownInterpolation};
pub use linear::Factored;
pub use normal::{inverse_normal_cdf, normal_cdf, normal_density};
pub use quadrature::gauss_legendre;
pub use real::{Dual, Real};
pub use solver::{SolverError, brent};
pub use spline::{Reach, Spline};
pub use symmetric::symmetric_eigen;
