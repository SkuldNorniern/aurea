//! Exponential, logarithm, power and the functions built on them. Kernels run in `f64`; the `f32`
//! functions round once to `f32`.
//!
//! Constants are computed here, not copied: `LN2_HI` is ln 2 cut to 32 significant bits, so
//! `k * LN2_HI` is exact for |k| < 2^21, and `LN2_LO` is the remainder. `EXP_COEFFS` is a
//! degree-10 Chebyshev-node interpolant of e^r on [-ln2/2, ln2/2] (relative error 2^-51.6).
//! `LOG_COEFFS` is a degree-6 Chebyshev-node interpolant of atanh(s)/s in s^2 on
//! [0, ((sqrt2 - 1) / (sqrt2 + 1))^2] (relative error 2^-52.4). Both were fitted in 150-digit
//! mpmath; the max error was measured on a 4001-point grid. `EXPM1_COEFFS` are the Taylor
//! coefficients 1/(k+1)!, correctly rounded.

use core::f64::consts::{LN_2, LOG2_E, LOG10_E, SQRT_2};

use super::{narrow, poly};

const LN2_HI: f64 = 0.6931471803691238;
const LN2_LO: f64 = 1.9082149292705877e-10;
/// 1.5 * 2^52: `(x + MAGIC) - MAGIC` rounds `x` to the nearest integer while |x| < 2^51.
const MAGIC: f64 = 6_755_399_441_055_744.0;
const TWO_54: f64 = 18_014_398_509_481_984.0;
/// Above this `e^x` overflows `f64`; below the lower bound it underflows to zero.
const EXP_OVERFLOW: f64 = 709.8;
const EXP_UNDERFLOW: f64 = -745.2;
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
const EXPM1_COEFFS: [f64; 19] = [
    1.0,
    0.5,
    0.16666666666666666,
    0.041666666666666664,
    0.008333333333333333,
    0.001388888888888889,
    0.0001984126984126984,
    2.48015873015873e-05,
    2.7557319223985893e-06,
    2.755731922398589e-07,
    2.505210838544172e-08,
    2.08767569878681e-09,
    1.6059043836821613e-10,
    1.1470745597729725e-11,
    7.647163731819816e-13,
    4.779477332387385e-14,
    2.8114572543455206e-15,
    1.5619206968586225e-16,
    8.22063524662433e-18,
];
const MANTISSA_MASK_64: u64 = (1 << 52) - 1;
const ONE_BITS_64: u64 = 1023 << 52;

/// `2^k` for k in [-1022, 1023].
#[allow(clippy::cast_sign_loss)]
#[inline]
fn pow2(k: i64) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

/// `v * 2^k`. Outside the normal exponent range the factor is split in two, so each factor is a
/// normal power of two and the single rounding happens in the product.
#[inline]
fn scale(v: f64, k: i64) -> f64 {
    if (-1022..=1023).contains(&k) {
        v * pow2(k)
    } else {
        let half = k / 2;
        v * pow2(half) * pow2(k - half)
    }
}

/// `e^x` in `f64`, relative error about 2^-50 (dominated by the polynomial fit).
#[allow(clippy::cast_possible_truncation)]
#[inline]
fn exp64(x: f64) -> f64 {
    if x >= EXP_OVERFLOW {
        return f64::INFINITY;
    }
    if x <= EXP_UNDERFLOW {
        return 0.0;
    }
    let kf = (x * LOG2_E + MAGIC) - MAGIC;
    let r = (x - kf * LN2_HI) - kf * LN2_LO;
    scale(poly(r, &EXP_COEFFS), kf as i64)
}

/// `2^x` in `f64`. The integer part is exact; the fraction goes through the `e^r` fit.
#[allow(clippy::cast_possible_truncation)]
#[inline]
fn exp2_64(x: f64) -> f64 {
    if x >= 1024.0 {
        return f64::INFINITY;
    }
    if x <= -1075.0 {
        return 0.0;
    }
    let kf = (x + MAGIC) - MAGIC;
    let f = x - kf;
    scale(poly(f * LN_2, &EXP_COEFFS), kf as i64)
}

/// `e^x - 1` in `f64`. A Taylor series for |x| < 1, where `e^x - 1` would cancel.
#[inline]
fn expm1_64(x: f64) -> f64 {
    if x.abs() < 1.0 {
        x * poly(x, &EXPM1_COEFFS)
    } else {
        exp64(x) - 1.0
    }
}

/// `ln x` in `f64` for finite positive `x`, relative error about 2^-50. Subnormal inputs are
/// scaled by 2^54 first.
#[allow(clippy::cast_possible_wrap, clippy::cast_precision_loss)]
#[inline]
fn ln64(x: f64) -> f64 {
    let (x, extra) = if x < f64::MIN_POSITIVE {
        (x * TWO_54, -54)
    } else {
        (x, 0)
    };
    let bits = x.to_bits();
    let mut exponent = ((bits >> 52) as i64) - 1023 + extra;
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

/// `ln x` for every input: `NaN` below zero, `-inf` at zero, `inf` at infinity.
#[inline]
fn ln_full(x: f64) -> f64 {
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    if x.is_infinite() {
        return f64::INFINITY;
    }
    ln64(x)
}

/// `ln(1 + x)` in `f64`. Rounds `1 + x` once and corrects by the rounding error (Kahan's trick),
/// so tiny `x` keeps its digits.
#[inline]
fn ln1p_64(x: f64) -> f64 {
    if x.is_nan() || x < -1.0 {
        return f64::NAN;
    }
    if x == -1.0 {
        return f64::NEG_INFINITY;
    }
    if x.is_infinite() {
        return f64::INFINITY;
    }
    let u = 1.0 + x;
    if u == 1.0 {
        return x;
    }
    ln64(u) + (x - (u - 1.0)) / u
}

/// Cube root in `f64`: an `exp`/`ln` seed refined by one Newton step written as
/// `y + (a/y^2 - y)/3`, which cannot overflow where `y^3 - a` could.
#[inline]
fn cbrt64(x: f64) -> f64 {
    if x == 0.0 || x.is_nan() || x.is_infinite() {
        return x;
    }
    let a = x.abs();
    let mut y = exp64(ln64(a) / 3.0);
    y += (a / (y * y) - y) / 3.0;
    if x < 0.0 { -y } else { y }
}

/// `x^y` in `f64`. NaN for a negative `x` with a non-integer `y`. Exponents with |y ln x| large
/// lose accuracy: the error is about |y ln x| times 2^-50, relative.
#[allow(clippy::cast_possible_truncation)]
#[inline]
fn powf64(x: f64, y: f64) -> f64 {
    if y == 0.0 || x == 1.0 {
        return 1.0;
    }
    if x.is_nan() || y.is_nan() {
        return f64::NAN;
    }
    let y_is_int = super::round::double::trunc(y) == y;
    if x < 0.0 && !y_is_int {
        return f64::NAN;
    }
    let odd = y_is_int && y.abs() < 9_007_199_254_740_992.0 && (y as i64) & 1 == 1;
    let ax = x.abs();
    let magnitude = if ax == 0.0 {
        if y > 0.0 { 0.0 } else { f64::INFINITY }
    } else if ax.is_infinite() {
        if y > 0.0 { f64::INFINITY } else { 0.0 }
    } else if ax == 1.0 {
        1.0
    } else {
        exp64(y * ln64(ax))
    };
    if x.is_sign_negative() && odd {
        -magnitude
    } else {
        magnitude
    }
}

/// `e` raised to `x`. Within 1 ulp of `f32::exp` on every finite input (tested against `std`).
/// `inf` or `0` past the `f32` range.
///
/// ```
/// assert_eq!(aurea_math::exp(0.0), 1.0);
/// assert!((aurea_math::exp(1.0) - core::f32::consts::E).abs() < 1e-6);
/// ```
#[inline]
pub fn exp(x: f32) -> f32 {
    narrow(exp64(f64::from(x)))
}

/// `2` raised to `x`. Within 1 ulp of `f32::exp2` (tested against `std`).
#[inline]
pub fn exp2(x: f32) -> f32 {
    narrow(exp2_64(f64::from(x)))
}

/// `e^x - 1`, accurate for small `x`. Within 2 ulp of `f32::exp_m1` (tested against `std`).
#[inline]
pub fn exp_m1(x: f32) -> f32 {
    narrow(expm1_64(f64::from(x)))
}

/// Natural logarithm. Within 1 ulp of `f32::ln` (tested against `std`). `NaN` below 0, `-inf` at 0.
///
/// ```
/// assert_eq!(aurea_math::ln(1.0), 0.0);
/// assert!((aurea_math::ln(10.0) - 2.3025851).abs() < 1e-6);
/// ```
#[inline]
pub fn ln(x: f32) -> f32 {
    narrow(ln_full(f64::from(x)))
}

/// `ln(1 + x)`, accurate for small `x`. Within 1 ulp of `f32::ln_1p` (tested against `std`).
#[inline]
pub fn ln_1p(x: f32) -> f32 {
    narrow(ln1p_64(f64::from(x)))
}

/// Logarithm in base `base`, as `ln(x) / ln(base)`. Within 2 ulp of `f32::log` (tested).
#[inline]
pub fn log(x: f32, base: f32) -> f32 {
    narrow(ln_full(f64::from(x)) / ln_full(f64::from(base)))
}

/// Base-2 logarithm. Within 1 ulp of `f32::log2` (tested against `std`).
#[inline]
pub fn log2(x: f32) -> f32 {
    narrow(ln_full(f64::from(x)) * LOG2_E)
}

/// Base-10 logarithm. Within 1 ulp of `f32::log10` (tested against `std`).
#[inline]
pub fn log10(x: f32) -> f32 {
    narrow(ln_full(f64::from(x)) * LOG10_E)
}

/// Cube root. Within 2 ulp of `f32::cbrt` (tested against `std`).
#[inline]
pub fn cbrt(x: f32) -> f32 {
    narrow(cbrt64(f64::from(x)))
}

/// `x` raised to `y`. NaN for a negative `x` with a non-integer `y`. Within 2 ulp of `f32::powf`
/// on finite operands (tested against `std`).
///
/// ```
/// assert_eq!(aurea_math::powf(-2.0, 3.0), -8.0);
/// assert!((aurea_math::powf(2.0, 0.5) - 2f32.sqrt()).abs() < 1e-6);
/// assert!(aurea_math::powf(-8.0, 0.5).is_nan());
/// ```
#[inline]
pub fn powf(x: f32, y: f32) -> f32 {
    narrow(powf64(f64::from(x), f64::from(y)))
}

/// `f64` versions of the functions in this file.
pub mod double {
    use core::f64::consts::{LOG2_E, LOG10_E};

    use super::{cbrt64, exp2_64, exp64, expm1_64, ln_full, ln1p_64, powf64};

    /// `e` raised to `x`. Within 8 ulp of `f64::exp` (tested against `std`).
    #[inline]
    pub fn exp(x: f64) -> f64 {
        exp64(x)
    }

    /// `2` raised to `x`. Within 8 ulp of `f64::exp2` (tested against `std`).
    #[inline]
    pub fn exp2(x: f64) -> f64 {
        exp2_64(x)
    }

    /// `e^x - 1`, accurate for small `x`. Within 8 ulp of `f64::exp_m1` (tested against `std`).
    #[inline]
    pub fn exp_m1(x: f64) -> f64 {
        expm1_64(x)
    }

    /// Natural logarithm. Within 8 ulp of `f64::ln` (tested against `std`).
    #[inline]
    pub fn ln(x: f64) -> f64 {
        ln_full(x)
    }

    /// `ln(1 + x)`, accurate for small `x`. Within 8 ulp of `f64::ln_1p` (tested against `std`).
    #[inline]
    pub fn ln_1p(x: f64) -> f64 {
        ln1p_64(x)
    }

    /// Logarithm in base `base`, as `ln(x) / ln(base)`. Within 8 ulp of `f64::log` (tested).
    #[inline]
    pub fn log(x: f64, base: f64) -> f64 {
        ln_full(x) / ln_full(base)
    }

    /// Base-2 logarithm. Within 8 ulp of `f64::log2` (tested against `std`).
    #[inline]
    pub fn log2(x: f64) -> f64 {
        ln_full(x) * LOG2_E
    }

    /// Base-10 logarithm. Within 8 ulp of `f64::log10` (tested against `std`).
    #[inline]
    pub fn log10(x: f64) -> f64 {
        ln_full(x) * LOG10_E
    }

    /// Cube root. Within 8 ulp of `f64::cbrt` (tested against `std`).
    #[inline]
    pub fn cbrt(x: f64) -> f64 {
        cbrt64(x)
    }

    /// `x` raised to `y`. Within 128 ulp of `f64::powf` on the test sweep (|y ln x| up to about
    /// 90): the error grows with |y ln x|.
    #[inline]
    pub fn powf(x: f64, y: f64) -> f64 {
        powf64(x, y)
    }
}
