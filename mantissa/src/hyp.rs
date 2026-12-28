//! Hyperbolic functions, built from the exponential and logarithm kernels in `exp.rs`. Each
//! uses the form that stays accurate near zero (`expm1`, `ln_1p`) and avoids overflow for large
//! arguments.

use core::f64::consts::LN_2;

use super::narrow;
use crate::exp::double::{exp, exp_m1, ln, ln_1p};
use crate::exp::{expm1_short, ln_short, ln1p_short};
use crate::round::sqrt64;

/// Below this, `sinh x` and `tanh x` round to `x`, and `cosh x` to 1.
const TINY: f64 = 3.725290298461914e-9;
/// Above this, `tanh x` rounds to 1 and `sinh x` is `e^x / 2` to f64 precision.
const TANH_SATURATE: f64 = 22.0;
/// Above this, the asinh and acosh formulas reduce to `ln(2x)`.
const LARGE: f64 = 268_435_456.0;

#[inline]
fn with_sign(y: f64, x: f64) -> f64 {
    if x.is_sign_negative() { -y } else { y }
}

#[inline]
fn sinh64(x: f64) -> f64 {
    let a = x.abs();
    if a.is_nan() {
        return f64::NAN;
    }
    let y = if a < TINY {
        a
    } else if a > TANH_SATURATE {
        0.5 * exp(a)
    } else {
        let t = exp_m1(a);
        0.5 * (t + t / (t + 1.0))
    };
    with_sign(y, x)
}

#[inline]
fn cosh64(x: f64) -> f64 {
    let a = x.abs();
    if a.is_nan() {
        return f64::NAN;
    }
    if a < TINY {
        return 1.0;
    }
    let t = exp(a);
    0.5 * (t + 1.0 / t)
}

#[inline]
fn tanh64(x: f64) -> f64 {
    let a = x.abs();
    if a.is_nan() {
        return f64::NAN;
    }
    let y = if a < TINY {
        a
    } else if a > TANH_SATURATE {
        1.0
    } else {
        let t = exp_m1(2.0 * a);
        t / (t + 2.0)
    };
    with_sign(y, x)
}

#[inline]
fn asinh_by(x: f64, ln: fn(f64) -> f64, ln_1p: fn(f64) -> f64) -> f64 {
    let a = x.abs();
    if a.is_nan() {
        return x;
    }
    let y = if a >= LARGE {
        ln(a) + LN_2
    } else if a > 2.0 {
        ln(2.0 * a + 1.0 / (sqrt64(a * a + 1.0) + a))
    } else {
        let t = a * a / (1.0 + sqrt64(1.0 + a * a));
        ln_1p(a + t)
    };
    with_sign(y, x)
}

#[inline]
fn acosh_by(x: f64, ln: fn(f64) -> f64, ln_1p: fn(f64) -> f64) -> f64 {
    if x.is_nan() || x < 1.0 {
        return f64::NAN;
    }
    if x == 1.0 {
        return 0.0;
    }
    if x >= LARGE {
        return ln(x) + LN_2;
    }
    if x > 2.0 {
        return ln(2.0 * x - 1.0 / (x + sqrt64(x * x - 1.0)));
    }
    let t = x - 1.0;
    ln_1p(t + sqrt64(2.0 * t + t * t))
}

#[inline]
fn atanh_by(x: f64, ln_1p: fn(f64) -> f64) -> f64 {
    let a = x.abs();
    if a.is_nan() || a > 1.0 {
        return f64::NAN;
    }
    if a == 1.0 {
        return with_sign(f64::INFINITY, x);
    }
    let y = if a < TINY {
        a
    } else {
        0.5 * ln_1p(2.0 * a / (1.0 - a))
    };
    with_sign(y, x)
}

/// Hyperbolic sine. Within 1 ulp of `f32::sinh` (tested against `std`). `inf` for large `x`.
///
/// ```
/// assert_eq!(mantissa::sinh(0.0), 0.0);
/// assert!((mantissa::sinh(1.0) - 1.1752012).abs() < 1e-6);
/// ```
#[inline]
pub fn sinh(x: f32) -> f32 {
    let t = expm1_short(f64::from(super::abs(x)));
    super::copysign(narrow(0.5 * (t + t / (t + 1.0))), x)
}

/// Hyperbolic cosine. Within 1 ulp of `f32::cosh` (tested against `std`).
#[inline]
pub fn cosh(x: f32) -> f32 {
    let t = 1.0 + expm1_short(f64::from(super::abs(x)));
    narrow(0.5 * (t + 1.0 / t))
}

/// Hyperbolic tangent. Within 1 ulp of `f32::tanh` (tested against `std`).
#[inline]
pub fn tanh(x: f32) -> f32 {
    // past 10 the result rounds to 1
    let a = super::abs(x);
    let a = if a > 10.0 { 10.0 } else { a };
    let t = expm1_short(2.0 * f64::from(a));
    super::copysign(narrow(t / (t + 2.0)), x)
}

/// Inverse hyperbolic sine. Within 2 ulp of `f32::asinh` (tested against `std`).
#[inline]
pub fn asinh(x: f32) -> f32 {
    narrow(asinh_by(f64::from(x), ln_short, ln1p_short))
}

/// Inverse hyperbolic cosine. NaN below 1. Within 2 ulp of `f32::acosh` (tested against `std`).
#[inline]
pub fn acosh(x: f32) -> f32 {
    narrow(acosh_by(f64::from(x), ln_short, ln1p_short))
}

/// Inverse hyperbolic tangent. `NaN` outside [-1, 1], `inf` at +-1. Within 1 ulp of `f64::atanh`
/// rounded to `f32` for |x| < 0.99 (tested). Near 1 it is correctly rounded, where `f32::atanh`
/// can be off by 24 ulp.
#[inline]
pub fn atanh(x: f32) -> f32 {
    narrow(atanh_by(f64::from(x), ln1p_short))
}

/// `f64` versions of the functions in this file.
pub mod double {
    /// Hyperbolic sine. Within 4 ulp of `f64::sinh` (tested against `std`).
    #[inline]
    pub fn sinh(x: f64) -> f64 {
        super::sinh64(x)
    }

    /// Hyperbolic cosine. Within 4 ulp of `f64::cosh` (tested against `std`).
    #[inline]
    pub fn cosh(x: f64) -> f64 {
        super::cosh64(x)
    }

    /// Hyperbolic tangent. Within 4 ulp of `f64::tanh` (tested against `std`).
    #[inline]
    pub fn tanh(x: f64) -> f64 {
        super::tanh64(x)
    }

    /// Inverse hyperbolic sine. Within 4 ulp of `f64::asinh` (tested against `std`).
    #[inline]
    pub fn asinh(x: f64) -> f64 {
        super::asinh_by(x, super::ln, super::ln_1p)
    }

    /// Inverse hyperbolic cosine. NaN below 1. Within 4 ulp of `f64::acosh` (tested).
    #[inline]
    pub fn acosh(x: f64) -> f64 {
        super::acosh_by(x, super::ln, super::ln_1p)
    }

    /// Inverse hyperbolic tangent. NaN outside [-1, 1]. Within 32 ulp of `f64::atanh`
    /// for |x| < 0.99 (tested).
    #[inline]
    pub fn atanh(x: f64) -> f64 {
        super::atanh_by(x, super::ln_1p)
    }
}
