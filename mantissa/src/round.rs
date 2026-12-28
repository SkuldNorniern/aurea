//! Rounding, sign operations, square root, hypot, Euclidean division, integer powers and
//! multiply-add. Rounding and sign operations are exact. `sqrt` is correctly rounded on every
//! target. The `f32` functions are at the crate root; the `f64` ones are in [`double`].

use super::narrow;
use crate::rem::rem32;

const SIGN32: u32 = 0x8000_0000;
const SIGN64: u64 = 0x8000_0000_0000_0000;

/// `v` when `on`, else 0. A mask, as the condition follows the data and a branch would mispredict.
/// Subtracting it keeps a `-0.0`.
#[inline]
fn when(on: bool, v: f32) -> f32 {
    f32::from_bits(v.to_bits() & 0u32.wrapping_sub(u32::from(on)))
}

/// Truncates toward zero. Exact.
#[inline]
pub fn trunc(x: f32) -> f32 {
    let bits = x.to_bits();
    let biased = (bits >> 23) & 0xff;
    if biased < 127 {
        return f32::from_bits(bits & SIGN32);
    }
    if biased >= 150 {
        return x;
    }
    f32::from_bits(bits & !((1u32 << (150 - biased)) - 1))
}

/// Rounds down to the nearest integer. Exact.
#[inline]
pub fn floor(x: f32) -> f32 {
    let t = trunc(x);
    t - when(x < t, 1.0)
}

/// Rounds up to the nearest integer. Exact.
#[inline]
pub fn ceil(x: f32) -> f32 {
    let t = trunc(x);
    t - when(x > t, -1.0)
}

/// Rounds to the nearest integer, halves away from zero. Exact.
///
/// ```
/// assert_eq!(mantissa::round(2.5), 3.0);
/// assert_eq!(mantissa::round(-2.5), -3.0);
/// assert_eq!(mantissa::floor(-1.5), -2.0);
/// ```
#[inline]
pub fn round(x: f32) -> f32 {
    let t = trunc(x);
    t - when(abs(x - t) >= 0.5, -copysign(1.0, x))
}

/// The part after the decimal point, with the sign of `x`. Exact.
#[inline]
pub fn fract(x: f32) -> f32 {
    x - trunc(x)
}

/// `|x|`, clearing the sign bit. Exact.
#[inline]
pub fn abs(x: f32) -> f32 {
    f32::from_bits(x.to_bits() & !SIGN32)
}

/// `1.0` with the sign of `x`, `-1.0` for negatives and `NaN` for `NaN`. Exact.
#[inline]
pub fn signum(x: f32) -> f32 {
    if x.is_nan() {
        return f32::NAN;
    }
    copysign(1.0, x)
}

/// `|x|` with the sign of `s`. Exact.
#[inline]
pub fn copysign(x: f32, s: f32) -> f32 {
    f32::from_bits((x.to_bits() & !SIGN32) | (s.to_bits() & SIGN32))
}

/// `a * b + c`. The product is exact in `f64`, so the only extra rounding is the one from
/// `f64` to `f32`: the result can differ from a fused operation by one `f32` ulp.
#[inline]
pub fn mul_add(a: f32, b: f32, c: f32) -> f32 {
    narrow(f64::from(a) * f64::from(b) + f64::from(c))
}

/// Division that rounds toward negative infinity when `rhs` is positive and toward positive
/// infinity when it is negative, so the remainder is never negative. Same as `f32::div_euclid`.
#[inline]
pub fn div_euclid(x: f32, rhs: f32) -> f32 {
    let q = trunc(x / rhs);
    if rem32(x, rhs) < 0.0 {
        return if rhs > 0.0 { q - 1.0 } else { q + 1.0 };
    }
    q
}

/// Remainder of `x` divided by `rhs`, never negative.
///
/// ```
/// assert_eq!(mantissa::rem_euclid(-7.0, 3.0), 2.0);
/// assert_eq!(mantissa::div_euclid(-7.0, 3.0), -3.0);
/// ```
#[inline]
pub fn rem_euclid(x: f32, rhs: f32) -> f32 {
    let r = rem32(x, rhs);
    r - when(r < 0.0, -abs(rhs))
}

/// `x` raised to the integer `n`, by repeated squaring in `f64`. Negative `n` gives the
/// reciprocal. Within 1 ulp of `f32::powi` (tested against `std`).
///
/// ```
/// assert_eq!(mantissa::powi(2.0, 10), 1024.0);
/// assert_eq!(mantissa::powi(2.0, -1), 0.5);
/// ```
#[inline]
pub fn powi(x: f32, n: i32) -> f32 {
    narrow(powi64(f64::from(x), n))
}

/// Square root, correctly rounded. `NaN` for negative input.
///
/// ```
/// assert_eq!(mantissa::sqrt(2.0), 2f32.sqrt());
/// assert!(mantissa::sqrt(-1.0).is_nan());
/// ```
#[cfg(target_arch = "x86_64")]
#[inline]
#[allow(unsafe_code)]
pub fn sqrt(x: f32) -> f32 {
    use core::arch::x86_64::{_mm_cvtss_f32, _mm_set_ss, _mm_sqrt_ss};
    // SAFETY: SSE is part of the x86_64 baseline, so these intrinsics are always available.
    unsafe { _mm_cvtss_f32(_mm_sqrt_ss(_mm_set_ss(x))) }
}

/// Square root, correctly rounded.
#[cfg(target_arch = "aarch64")]
#[inline]
#[allow(unsafe_code)]
pub fn sqrt(x: f32) -> f32 {
    use core::arch::aarch64::{vdup_n_f32, vget_lane_f32, vsqrt_f32};
    // SAFETY: NEON is part of the aarch64 baseline, so these intrinsics are always available.
    unsafe { vget_lane_f32::<0>(vsqrt_f32(vdup_n_f32(x))) }
}

/// Square root, correctly rounded.
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub fn sqrt(x: f32) -> f32 {
    sqrt_soft(x)
}

/// Length of the vector `(x, y)`, without overflow. Within 2 ulp of `f32::hypot` (tested).
/// `inf` if either input is infinite, even when the other is `NaN`.
///
/// ```
/// assert_eq!(mantissa::hypot(3.0, 4.0), 5.0);
/// assert_eq!(mantissa::hypot(1e30, 0.0), 1e30);
/// ```
#[inline]
pub fn hypot(x: f32, y: f32) -> f32 {
    let (a, b) = (abs(x), abs(y));
    if a.is_infinite() || b.is_infinite() {
        return f32::INFINITY;
    }
    if a.is_nan() || b.is_nan() {
        return f32::NAN;
    }
    let (big, small) = if a >= b { (a, b) } else { (b, a) };
    if big == 0.0 {
        return 0.0;
    }
    let ratio = small / big;
    big * sqrt(1.0 + ratio * ratio)
}

/// Integer square root of the significand, then one rounding to 24 bits. Exact for every input.
#[cfg(any(test, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
pub(crate) fn sqrt_soft(x: f32) -> f32 {
    const MANTISSA_MASK: u32 = 0x007f_ffff;
    const IMPLICIT_BIT: u32 = 0x0080_0000;
    if x.is_nan() || x < 0.0 {
        return f32::NAN;
    }
    if x == 0.0 || x.is_infinite() {
        return x;
    }
    let bits = x.to_bits();
    let biased = i64::from(bits >> 23);
    let (mut m, mut e) = if biased == 0 {
        (u64::from(bits & MANTISSA_MASK), -149)
    } else {
        (
            u64::from((bits & MANTISSA_MASK) | IMPLICIT_BIT),
            biased - 150,
        )
    };
    while m < u64::from(IMPLICIT_BIT) {
        m <<= 1;
        e -= 1;
    }
    if e % 2 != 0 {
        m <<= 1;
        e -= 1;
    }
    m <<= 28;
    e -= 28;

    let mut rem = m;
    let mut root = 0u64;
    let mut bit = 1u64 << 62;
    while bit > rem {
        bit >>= 2;
    }
    while bit != 0 {
        if rem >= root + bit {
            rem -= root + bit;
            root = (root >> 1) + bit;
        } else {
            root >>= 1;
        }
        bit >>= 2;
    }

    let shift = root.ilog2() - 23;
    let mut q = root >> shift;
    let guard = (root >> (shift - 1)) & 1;
    let sticky = root & ((1 << (shift - 1)) - 1) != 0 || rem != 0;
    if guard == 1 && (sticky || q & 1 == 1) {
        q += 1;
    }
    let mut exponent = e / 2 + i64::from(shift);
    if q == 1 << 24 {
        q >>= 1;
        exponent += 1;
    }
    let biased_out = u32::try_from(exponent + 150).unwrap_or(0);
    f32::from_bits((biased_out << 23) | (u32::try_from(q).unwrap_or(0) & MANTISSA_MASK))
}

/// `x` raised to the integer `n` in `f64` by binary powering. `n` is negative: the reciprocal.
#[inline]
fn powi64(x: f64, n: i32) -> f64 {
    let mut base = x;
    let mut e = n.unsigned_abs();
    let mut acc = 1.0;
    while e != 0 {
        if e & 1 == 1 {
            acc *= base;
        }
        e >>= 1;
        if e != 0 {
            base *= base;
        }
    }
    if n < 0 { 1.0 / acc } else { acc }
}

/// `f64` versions of the functions in this file.
pub mod double {
    const TWO_52: f64 = 4_503_599_627_370_496.0;

    use super::{SIGN64, powi64};
    use crate::rem::rem64;

    /// As [`super::when`].
    #[inline]
    fn when(on: bool, v: f64) -> f64 {
        f64::from_bits(v.to_bits() & 0u64.wrapping_sub(u64::from(on)))
    }

    /// `|x|` rounded to an integer, for |x| < 2^52. The sum has no bits left below 1.
    #[inline]
    fn nearest(x: f64) -> f64 {
        (abs(x) + TWO_52) - TWO_52
    }

    /// Truncates toward zero. Exact.
    #[inline]
    pub fn trunc(x: f64) -> f64 {
        if abs(x) < TWO_52 {
            let n = nearest(x);
            copysign(n - when(n > abs(x), 1.0), x)
        } else {
            x
        }
    }

    /// Rounds down to the nearest integer. Exact.
    #[inline]
    pub fn floor(x: f64) -> f64 {
        let t = trunc(x);
        t - when(x < t, 1.0)
    }

    /// Rounds up to the nearest integer. Exact.
    #[inline]
    pub fn ceil(x: f64) -> f64 {
        let t = trunc(x);
        t - when(x > t, -1.0)
    }

    /// Rounds to the nearest integer, halves away from zero. Exact.
    #[inline]
    pub fn round(x: f64) -> f64 {
        let t = trunc(x);
        t - when(abs(x - t) >= 0.5, -copysign(1.0, x))
    }

    /// The part after the decimal point, with the sign of `x`. Exact.
    #[inline]
    pub fn fract(x: f64) -> f64 {
        x - trunc(x)
    }

    /// `|x|`, clearing the sign bit. Exact.
    #[inline]
    pub fn abs(x: f64) -> f64 {
        f64::from_bits(x.to_bits() & !SIGN64)
    }

    /// `1.0` with the sign of `x`, `-1.0` for negatives and `NaN` for `NaN`. Exact.
    #[inline]
    pub fn signum(x: f64) -> f64 {
        if x.is_nan() {
            return f64::NAN;
        }
        copysign(1.0, x)
    }

    /// `|x|` with the sign of `s`. Exact.
    #[inline]
    pub fn copysign(x: f64, s: f64) -> f64 {
        f64::from_bits((x.to_bits() & !SIGN64) | (s.to_bits() & SIGN64))
    }

    /// `a * b + c` with two roundings (the product is rounded before the sum). Within 1 ulp of
    /// the fused result for operands of moderate size; `f64::mul_add` is fused.
    #[inline]
    pub fn mul_add(a: f64, b: f64, c: f64) -> f64 {
        a * b + c
    }

    /// Euclidean division, as [`super::div_euclid`] on `f32`.
    #[inline]
    pub fn div_euclid(x: f64, rhs: f64) -> f64 {
        let q = trunc(x / rhs);
        if rem64(x, rhs) < 0.0 {
            return if rhs > 0.0 { q - 1.0 } else { q + 1.0 };
        }
        q
    }

    /// Remainder of `x` divided by `rhs`, never negative.
    #[inline]
    pub fn rem_euclid(x: f64, rhs: f64) -> f64 {
        let r = rem64(x, rhs);
        r - when(r < 0.0, -abs(rhs))
    }

    /// `x` raised to the integer `n`, by binary powering. Within 64 ulp of `f64::powi` for
    /// |n| <= 64 (tested against `std`).
    #[inline]
    pub fn powi(x: f64, n: i32) -> f64 {
        powi64(x, n)
    }

    /// Square root, correctly rounded.
    #[inline]
    pub fn sqrt(x: f64) -> f64 {
        super::sqrt64(x)
    }

    /// Length of the vector `(x, y)`, without overflow. Within 2 ulp of `f64::hypot` (tested).
    #[inline]
    pub fn hypot(x: f64, y: f64) -> f64 {
        let (a, b) = (abs(x), abs(y));
        if a.is_infinite() || b.is_infinite() {
            return f64::INFINITY;
        }
        if a.is_nan() || b.is_nan() {
            return f64::NAN;
        }
        let (big, small) = if a >= b { (a, b) } else { (b, a) };
        if big == 0.0 {
            return 0.0;
        }
        let ratio = small / big;
        big * super::sqrt64(1.0 + ratio * ratio)
    }
}

/// Square root of an `f64`, correctly rounded. Hardware where the target has a double-precision
/// square root instruction; otherwise `sqrt64_soft`.
#[cfg(target_arch = "x86_64")]
#[inline]
#[allow(unsafe_code)]
pub(crate) fn sqrt64(x: f64) -> f64 {
    use core::arch::x86_64::{_mm_cvtsd_f64, _mm_set_sd, _mm_sqrt_pd};
    // SAFETY: SSE2 is part of the x86_64 baseline, so these intrinsics are always available.
    unsafe { _mm_cvtsd_f64(_mm_sqrt_pd(_mm_set_sd(x))) }
}

/// Square root of an `f64`, correctly rounded.
#[cfg(target_arch = "aarch64")]
#[inline]
#[allow(unsafe_code)]
pub(crate) fn sqrt64(x: f64) -> f64 {
    use core::arch::aarch64::{vdup_n_f64, vget_lane_f64, vsqrt_f64};
    // SAFETY: NEON is part of the aarch64 baseline, so these intrinsics are always available.
    unsafe { vget_lane_f64::<0>(vsqrt_f64(vdup_n_f64(x))) }
}

/// Square root of an `f64`, correctly rounded.
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(crate) fn sqrt64(x: f64) -> f64 {
    sqrt64_soft(x)
}

/// Integer square root of the significand with 72 extra bits, then one rounding to 53 bits.
/// Exact for every input.
#[cfg(any(test, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
pub(crate) fn sqrt64_soft(x: f64) -> f64 {
    const MANTISSA_MASK: u64 = (1 << 52) - 1;
    const IMPLICIT_BIT: u64 = 1 << 52;
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 || x.is_infinite() {
        return x;
    }
    let bits = x.to_bits();
    let biased = (bits >> 52) as i64;
    let (mut m, mut e) = if biased == 0 {
        (bits & MANTISSA_MASK, -1074)
    } else {
        ((bits & MANTISSA_MASK) | IMPLICIT_BIT, biased - 1075)
    };
    while m < IMPLICIT_BIT {
        m <<= 1;
        e -= 1;
    }
    if e % 2 != 0 {
        m <<= 1;
        e -= 1;
    }
    // m < 2^54 here, so m << 72 fits in u128 and its root has 63 bits.
    let scaled = u128::from(m) << 72;
    let e = e - 72;

    let mut rem = scaled;
    let mut root = 0u128;
    let mut bit = 1u128 << 126;
    while bit > rem {
        bit >>= 2;
    }
    while bit != 0 {
        if rem >= root + bit {
            rem -= root + bit;
            root = (root >> 1) + bit;
        } else {
            root >>= 1;
        }
        bit >>= 2;
    }

    let len = 128 - root.leading_zeros();
    let shift = len - 53;
    let mut q = root >> shift;
    let guard = (root >> (shift - 1)) & 1;
    let sticky = root & ((1 << (shift - 1)) - 1) != 0 || rem != 0;
    if guard == 1 && (sticky || q & 1 == 1) {
        q += 1;
    }
    let mut exponent = i64::from(shift) + e / 2;
    if q == 1 << 53 {
        q >>= 1;
        exponent += 1;
    }
    // q <= 2^53 is exact in f64, and 2^exponent is a normal power of two (the root of a finite
    // f64 is at least 2^-537).
    #[allow(clippy::cast_sign_loss)]
    let scale = f64::from_bits(((exponent + 1023) as u64) << 52);
    q as f64 * scale
}
