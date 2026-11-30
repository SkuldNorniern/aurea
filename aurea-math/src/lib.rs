//! Float functions computed from `core` alone, so the results are the same with and without `std`
//! and on every target. No platform math library is called.
//!
//! Two families share the same names. The `f32` functions are at the crate root. The `f64`
//! functions are in [`double`]. Transcendental kernels evaluate in `f64`; the `f32` functions
//! round once to `f32`.
//!
//! The hardware paths are [`sqrt`] and [`double::sqrt`], which use the instruction where it is
//! correctly rounded.

#![no_std]
#![deny(unsafe_code)]

mod exp;
mod hyp;
mod round;
mod trig;

#[cfg(test)]
mod tests;

pub use exp::{cbrt, exp, exp_m1, exp2, ln, ln_1p, log, log2, log10, powf};
pub use hyp::{acosh, asinh, atanh, cosh, sinh, tanh};
pub use round::{
    abs, ceil, copysign, div_euclid, floor, fract, hypot, mul_add, powi, rem_euclid, round, signum,
    sqrt, trunc,
};
pub use trig::{acos, asin, atan, atan2, cos, sin, sin_cos, tan};

#[cfg(test)]
use round::{sqrt_soft, sqrt64_soft};

/// `f64` versions of every function at the crate root, with the same names.
pub mod double {
    pub use crate::exp::double::{cbrt, exp, exp_m1, exp2, ln, ln_1p, log, log2, log10, powf};
    pub use crate::hyp::double::{acosh, asinh, atanh, cosh, sinh, tanh};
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
            let lo = v[2 * i];
            let hi = if 2 * i + 1 < n { v[2 * i + 1] } else { 0.0 };
            v[i] = lo + p * hi;
        }
        n = half;
        p *= p;
    }
    v[0]
}
