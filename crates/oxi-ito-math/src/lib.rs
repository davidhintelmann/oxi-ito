// SPDX-License-Identifier: BSD-3-Clause
// Original to oxi-ito.

#![cfg_attr(test, allow(clippy::disallowed_methods))]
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
mod elementary;
mod hermite;
mod interpolation;
mod linear;
mod normal;
mod quadrature;
mod random;
mod real;
mod sobol;
mod solver;
mod spline;
mod symmetric;

pub use bivariate::bivariate_normal_cdf;
pub use curved::Curved;
pub use elementary::{
    asin, atan, cos, exp, exp_all, exp_m1, hypot, ln, ln_1p, powf, sin, sin_cos, sinh,
};
pub use hermite::gauss_hermite;
pub use interpolation::{Interpolation, InterpolationError, Nodes, UnknownInterpolation};
pub use linear::Factored;
pub use normal::{inverse_normal_cdf, normal_cdf, normal_density, normal_quantiles};
pub use quadrature::gauss_legendre;
pub use random::{Philox, unit_interval};
pub use real::{Dual, Real};
pub use sobol::Sobol;
pub use solver::{SolverError, brent};
pub use spline::{Reach, Spline};
pub use symmetric::symmetric_eigen;
