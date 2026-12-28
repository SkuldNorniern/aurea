//! Float math from `core` alone. No platform math library is called, so results are the same
//! with and without `std` and on every target.
//!
//! The `f32` functions are at the crate root. The `f64` functions are in [`double`]. Transcendental
//! functions evaluate in `f64` and round once to `f32`.
//!
//! [`sqrt`] and [`double::sqrt`] use the hardware instruction where the target has one. Both are
//! correctly rounded.
//!
//! ```
//! assert_eq!(mantissa::sqrt(16.0), 4.0);
//! assert_eq!(mantissa::hypot(3.0, 4.0), 5.0);
//! assert!((mantissa::sin(0.5) - 0.5f32.sin()).abs() < 1e-6);
//! ```

#![no_std]
#![deny(unsafe_code)]

mod exp;
mod hyp;
mod pow;
mod rem;
mod round;
mod trig;

#[cfg(test)]
mod tests;

pub use exp::{cbrt, exp, exp_m1, exp2, ln, ln_1p, log, log2, log10};
pub use hyp::{acosh, asinh, atanh, cosh, sinh, tanh};
pub use pow::powf;
pub use round::{
    abs, ceil, copysign, div_euclid, floor, fract, hypot, mul_add, powi, rem_euclid, round, signum,
    sqrt, trunc,
};
pub use trig::{acos, asin, atan, atan2, cos, sin, sin_cos, tan};

#[cfg(test)]
use round::{sqrt_soft, sqrt64_soft};

/// `f64` versions of every function at the crate root, with the same names.
///
/// ```
/// use mantissa::double;
///
/// assert_eq!(double::floor(-1.5), -2.0);
/// assert!((double::exp(1.0) - core::f64::consts::E).abs() < 1e-14);
/// ```
pub mod double {
    pub use crate::exp::double::{cbrt, exp, exp_m1, exp2, ln, ln_1p, log, log2, log10};
    pub use crate::hyp::double::{acosh, asinh, atanh, cosh, sinh, tanh};
    pub use crate::pow::double::powf;
    pub use crate::round::double::{
        abs, ceil, copysign, div_euclid, floor, fract, hypot, mul_add, powi, rem_euclid, round,
        signum, sqrt, trunc,
    };
    pub use crate::trig::double::{acos, asin, atan, atan2, cos, sin, sin_cos, tan};
}

/// Rounds an `f64` to the nearest `f32`.
#[allow(clippy::cast_possible_truncation)]
#[inline]
fn narrow(x: f64) -> f32 {
    x as f32
}

/// Chooses `b` when `use_b`, else `a`, on the bit pattern so there is no branch.
#[inline]
fn pick(a: f64, b: f64, use_b: bool) -> f64 {
    let m = 0u64.wrapping_sub(u64::from(use_b));
    f64::from_bits((a.to_bits() & !m) | (b.to_bits() & m))
}

/// Evaluates `c[0] + c[1] u + ... + c[N-1] u^(N-1)` by Estrin's scheme: pairs are combined with
/// powers `u, u^2, u^4, ...`, so the dependency chain is about log2(N) multiplies long.
#[inline]
fn poly<const N: usize>(u: f64, c: &[f64; N]) -> f64 {
    let mut v = *c;
    let mut n = N;
    let mut p = u;
    while n > 1 {
        let half = n.div_ceil(2);
        for i in 0..half {
            v[i] = if 2 * i + 1 < n {
                v[2 * i] + p * v[2 * i + 1]
            } else {
                v[2 * i]
            };
        }
        n = half;
        p *= p;
    }
    v[0]
}
