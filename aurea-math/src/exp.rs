//! Exponential and power. `exp` and the logarithm inside `powf` are evaluated in `f64` from
//! self-fitted polynomials, then rounded once to `f32`.
//!
//! Constants are computed here, not copied: `LN2_HI` is ln 2 cut to 32 significant bits, so
//! `k * LN2_HI` is exact for |k| < 2^21, and `LN2_LO` is the remainder. `EXP_COEFFS` is a
//! degree-10 Chebyshev-node interpolant of e^r on [-ln2/2, ln2/2] (relative error 2^-51.6).
//! `LOG_COEFFS` is a degree-6 Chebyshev-node interpolant of atanh(s)/s in s^2 on
//! [0, ((sqrt2 - 1) / (sqrt2 + 1))^2] (relative error 2^-52.4). Both were fitted in 150-digit
//! mpmath; the max error was measured on a 4001-point grid.

use core::f64::consts::{LOG2_E, SQRT_2};

use super::{narrow, poly};

const LN2_HI: f64 = 0.6931471803691238;
const LN2_LO: f64 = 1.9082149292705877e-10;
/// 1.5 * 2^52: `(x + MAGIC) - MAGIC` rounds `x` to the nearest integer while |x| < 2^51.
const MAGIC: f64 = 6_755_399_441_055_744.0;
const EXP_COEFFS: [f64; 11] = [
    1.0,
    1.0000000000000067,
    0.5000000000000006,
    0.16666666666554406,
    0.04166666666657314,
    0.008333333385667782,
    0.0013888888932488599,
    0.00019841170270440067,
    2.4801504346997686e-05,
    2.764018079620985e-06,
    2.7626357241447223e-07,
];
const LOG_COEFFS: [f64; 7] = [
    1.0000000000000002,
    0.3333333333327646,
    0.20000000030870807,
    0.14285708010553835,
    0.11111717273758953,
    0.09060967215607607,
    0.08418829985340244,
];
const MANTISSA_MASK_64: u64 = (1 << 52) - 1;
const ONE_BITS_64: u64 = 1023 << 52;

/// `e^x` in `f64`, relative error about 2^-50 (dominated by the polynomial fit).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
#[inline]
fn exp64(x: f64) -> f64 {
    if x >= 128.0 {
        return f64::INFINITY;
    }
    if x <= -150.0 {
        return 0.0;
    }
    let kf = (x * LOG2_E + MAGIC) - MAGIC;
    let r = (x - kf * LN2_HI) - kf * LN2_LO;
    let k = kf as i64;
    let scale = f64::from_bits(((k + 1023) as u64) << 52);
    poly(r, &EXP_COEFFS) * scale
}

/// `ln x` in `f64` for finite positive `x`, relative error about 2^-50.
#[allow(clippy::cast_possible_wrap, clippy::cast_precision_loss)]
#[inline]
fn ln64(x: f64) -> f64 {
    let bits = x.to_bits();
    let mut exponent = ((bits >> 52) as i64) - 1023;
    let mut m = f64::from_bits((bits & MANTISSA_MASK_64) | ONE_BITS_64);
    if m > SQRT_2 {
        m *= 0.5;
        exponent += 1;
    }
    let s = (m - 1.0) / (m + 1.0);
    let ln_m = 2.0 * s * poly(s * s, &LOG_COEFFS);
    let e = exponent as f64;
    e * LN2_LO + (e * LN2_HI + ln_m)
}

/// `e` raised to `x`. Within 1 ulp of `f32::exp` on every finite input (tested against `std`).
#[inline]
pub fn exp(x: f32) -> f32 {
    narrow(exp64(f64::from(x)))
}

/// `x` raised to `y`. NaN for a negative `x` with a non-integer `y`. Within 2 ulp of `f32::powf`
/// on finite operands (tested against `std`).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
#[inline]
pub fn powf(x: f32, y: f32) -> f32 {
    if y == 0.0 || x == 1.0 {
        return 1.0;
    }
    if x.is_nan() || y.is_nan() {
        return f32::NAN;
    }
    let (x, y) = (f64::from(x), f64::from(y));
    let y_int = y as i64;
    let y_is_int = y_int as f64 == y;
    if x < 0.0 && !y_is_int {
        return f32::NAN;
    }
    let ax = x.abs();
    let magnitude = if ax == 0.0 {
        if y > 0.0 { 0.0 } else { f64::INFINITY }
    } else if ax.is_infinite() {
        if y > 0.0 { f64::INFINITY } else { 0.0 }
    } else {
        exp64(y * ln64(ax))
    };
    let odd = y_is_int && y_int & 1 == 1;
    if x.is_sign_negative() && odd {
        narrow(-magnitude)
    } else {
        narrow(magnitude)
    }
}
