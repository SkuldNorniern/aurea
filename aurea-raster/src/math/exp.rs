//! Exponential and power. The logarithm used by `powf` is evaluated in `f64` and rounded once.

use core::f64::consts::{LOG2_E, SQRT_2};

use super::narrow;

const LN2_HI: f64 = 0.6931471805598903;
const LN2_LO: f64 = 5.497923018708371e-14;
const EXP_TERMS: u32 = 13;
const LN_TERMS: u32 = 12;
const MANTISSA_MASK_64: u64 = (1 << 52) - 1;
const ONE_BITS_64: u64 = 1023 << 52;

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn exp64(x: f64) -> f64 {
    if x >= 128.0 {
        return f64::INFINITY;
    }
    if x <= -150.0 {
        return 0.0;
    }
    let y = x * LOG2_E;
    let k = (if y < 0.0 { y - 0.5 } else { y + 0.5 }) as i64;
    let kf = k as f64;
    let r = (x - kf * LN2_HI) - kf * LN2_LO;
    let mut series = 1.0;
    for n in (1..=EXP_TERMS).rev() {
        series = 1.0 + r * series / f64::from(n);
    }
    let scale = f64::from_bits(((k + 1023) as u64) << 52);
    series * scale
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn ln64(x: f64) -> f64 {
    let bits = x.to_bits();
    let mut exponent = ((bits >> 52) as i64) - 1023;
    let mut m = f64::from_bits((bits & MANTISSA_MASK_64) | ONE_BITS_64);
    if m > SQRT_2 {
        m *= 0.5;
        exponent += 1;
    }
    let s = (m - 1.0) / (m + 1.0);
    let s2 = s * s;
    let mut series = 0.0;
    for k in (0..=LN_TERMS).rev() {
        series = series * s2 + 1.0 / f64::from(2 * k + 1);
    }
    2.0 * s * series + exponent as f64 * (LN2_HI + LN2_LO)
}

/// `e` raised to `x`.
pub fn exp(x: f32) -> f32 {
    narrow(exp64(f64::from(x)))
}

/// `x` raised to `y`. NaN for a negative `x` with a non-integer `y`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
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
