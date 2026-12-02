//! Sine, cosine, tangent, the inverse functions and two-argument arc tangent.
//!
//! Arguments up to 2^19 reduce with a four-part pi/2 (33 + 33 + 33 + 53 bits): each `k * part`
//! is exact for |k| < 2^19, so the reduced argument is correct to well below the `f64` rounding
//! of `r`. Larger finite arguments reduce with a 1280-bit expansion of 2/pi (Payne-Hanek style):
//! the integer and fraction bits of `|x| * 2/pi` are read off one exact multi-word product, so
//! every finite `f64` is covered.
//!
//! Constants are computed with 150-digit arithmetic, not copied. `PIO2_*` split pi/2.
//! `TWO_OVER_PI` is floor(2/pi * 2^1280) as little-endian 64-bit limbs. `SIN_COEFFS` and
//! `COS_COEFFS` are the Taylor series of sin(r)/r and cos(r) in r^2, truncated where the next
//! term is below 2^-54 on |r| <= pi/4. `ATAN_COEFFS` is a degree-9 Chebyshev-node interpolant of
//! atan(t)/t in t^2 on [0, (sqrt2 - 1)^2], with relative error 2^-49.9.

use core::f64::consts::{FRAC_2_PI, FRAC_PI_2, FRAC_PI_4, PI};

use super::{narrow, poly};

/// 1.5 * 2^52, see `exp.rs`.
const MAGIC: f64 = 6_755_399_441_055_744.0;
const PIO2_1: f64 = 1.5707963267341256;
const PIO2_2: f64 = 6.077100506303966e-11;
const PIO2_3: f64 = 2.0222662487111665e-21;
const PIO2_4: f64 = 8.4784276603689e-32;
/// Largest |x| that uses the four-part reduction (2^19).
const FAST_LIMIT: f64 = 524_288.0;
/// Fraction bits of the 2/pi expansion.
const TWO_OVER_PI_BITS: i64 = 1280;
const TWO_OVER_PI: [u64; 20] = [
    0xf0cf_bc20_9af4_361d,
    0x5603_3046_fc7b_6bab,
    0x6bfb_5fb1_1f8d_5d08,
    0x3d07_39f7_8a52_92ea,
    0x7527_bac7_ebe5_f17b,
    0x4f46_3f66_9e5f_ea2d,
    0x6d36_7ecf_27cb_09b7,
    0xef2f_118b_5a0a_6d1f,
    0x1ff8_97ff_de05_980f,
    0x9c84_5f8b_bdf9_283b,
    0x3991_d639_8353_39f4,
    0xe99c_7026_b45f_7e41,
    0xe882_35f5_2ebb_4484,
    0xfe1d_eb1c_b129_a73e,
    0x0649_2eea_09d1_921c,
    0xb724_6e3a_424d_d2e0,
    0xfe51_63ab_debb_c561,
    0xdb62_9599_3c43_9041,
    0xfc27_57d1_f534_ddc0,
    0xa2f9_836e_4e44_1529,
];
const SIN_COEFFS: [f64; 8] = [
    1.0,
    -0.16666666666666666,
    0.008333333333333333,
    -0.0001984126984126984,
    2.7557319223985893e-06,
    -2.505210838544172e-08,
    1.6059043836821613e-10,
    -7.647163731819816e-13,
];
const COS_COEFFS: [f64; 9] = [
    1.0,
    -0.5,
    0.041666666666666664,
    -0.001388888888888889,
    2.48015873015873e-05,
    -2.755731922398589e-07,
    2.08767569878681e-09,
    -1.1470745597729725e-11,
    4.779477332387385e-14,
];
const ATAN_COEFFS: [f64; 10] = [
    0.999999999999999,
    -0.3333333333322143,
    0.19999999978392663,
    -0.14285712661684793,
    0.11111048853751296,
    -0.09089529956562307,
    0.07673535428183285,
    -0.0650598296717084,
    0.05024762118940128,
    -0.025316479573776477,
];
/// tan(pi/8) = sqrt2 - 1.
const TAN_PI_8: f64 = 0.414_213_562_373_095_03;
/// tan(3pi/8) = sqrt2 + 1.
const TAN_3PI_8: f64 = 2.414_213_562_373_095;
/// 2^-64, the weight of one limb of the fraction.
const LIMB_SCALE: f64 = 5.421_010_862_427_522e-20;
/// Limbs in the product `m * TWO_OVER_PI`: twenty from the table, one for the carry.
const PRODUCT_LIMBS: usize = 21;

/// Reduces `x` to `r` in [-pi/4, pi/4] (up to rounding) and a quadrant `q`, so `x = q * pi/2 + r`.
/// `q` is kept as an `i64` and only its low two bits are used.
#[allow(clippy::cast_possible_truncation)]
#[inline]
fn reduce_fast(x: f64) -> (f64, i64) {
    let kf = (x * FRAC_2_PI + MAGIC) - MAGIC;
    let r = (((x - kf * PIO2_1) - kf * PIO2_2) - kf * PIO2_3) - kf * PIO2_4;
    (r, kf as i64)
}

/// `bits [pos, pos + 64)` of the little-endian multi-limb integer `limbs`.
#[inline]
fn take64(limbs: &[u64], pos: u32) -> u64 {
    let idx = (pos / 64) as usize;
    let off = pos % 64;
    let lo = limbs.get(idx).copied().unwrap_or(0);
    if off == 0 {
        return lo;
    }
    let hi = limbs.get(idx + 1).copied().unwrap_or(0);
    (lo >> off) | (hi << (64 - off))
}

/// Payne-Hanek reduction for `|x| > 2^19`. With `x = m * 2^s` (`m` a 53-bit integer), the
/// product `m * TWO_OVER_PI` has the integer part of `x * 2/pi` above bit `1280 - s`; the bits
/// below it are the fraction, and the top 192 of those give the residual.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn reduce_large(x: f64) -> (f64, i64) {
    let bits = x.to_bits();
    let biased = ((bits >> 52) & 0x7ff) as i64;
    let m = (bits & ((1 << 52) - 1)) | (1 << 52);
    let s = biased - 1075;

    let mut p = [0u64; PRODUCT_LIMBS];
    let mut carry = 0u128;
    for (slot, &t) in p.iter_mut().zip(TWO_OVER_PI.iter()) {
        let v = u128::from(m) * u128::from(t) + carry;
        *slot = v as u64;
        carry = v >> 64;
    }
    p[PRODUCT_LIMBS - 1] = carry as u64;

    let b = (TWO_OVER_PI_BITS - s) as u32;
    let mut frac = [take64(&p, b - 192), take64(&p, b - 128), take64(&p, b - 64)];
    let mut quadrant = (take64(&p, b) & 3) as i64;
    let mut negative = false;
    if frac[2] >> 63 == 1 {
        // Nearest integer is one above: the residual is F - 1, so negate the fraction.
        let mut borrow = 1u64;
        for limb in frac.iter_mut() {
            let (v, c) = (!*limb).overflowing_add(borrow);
            *limb = v;
            borrow = u64::from(c);
        }
        quadrant += 1;
        negative = true;
    }
    // Horner over the limbs, least significant first, then one scale by 2^-64.
    let mut v = 0.0;
    for &limb in frac.iter() {
        v = v * LIMB_SCALE + limb as f64;
    }
    let mut r = v * LIMB_SCALE * FRAC_PI_2;
    if negative {
        r = -r;
    }
    if x.is_sign_negative() {
        (-r, -quadrant)
    } else {
        (r, quadrant)
    }
}

#[inline]
fn reduce(x: f64) -> (f64, i64) {
    if x.abs() <= FAST_LIMIT {
        reduce_fast(x)
    } else {
        reduce_large(x)
    }
}

#[inline]
fn sin_kernel(r: f64) -> f64 {
    r * poly(r * r, &SIN_COEFFS)
}

#[inline]
fn cos_kernel(r: f64) -> f64 {
    poly(r * r, &COS_COEFFS)
}

/// Chooses `b` when `use_b`, else `a`, on the bit pattern so the quadrant needs no branch.
#[inline]
fn pick(a: f64, b: f64, use_b: bool) -> f64 {
    let m = 0u64.wrapping_sub(u64::from(use_b));
    f64::from_bits((a.to_bits() & !m) | (b.to_bits() & m))
}

/// Negates `v` when `flag`, by flipping the sign bit.
#[inline]
fn flip(v: f64, flag: bool) -> f64 {
    f64::from_bits(v.to_bits() ^ (u64::from(flag) << 63))
}

/// `(sin x, cos x)` for finite `x`, in `f64`. The quadrant only selects and signs the two
/// kernels, so it is applied without branches (random quadrants would mispredict).
#[inline]
fn sin_cos64(x: f64) -> (f64, f64) {
    let (r, q) = reduce(x);
    let (s, c) = (sin_kernel(r), cos_kernel(r));
    let odd = q & 1 == 1;
    (
        flip(pick(s, c, odd), q & 2 == 2),
        flip(pick(c, s, odd), (q + 1) & 2 == 2),
    )
}

#[inline]
fn sin64(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    sin_cos64(x).0
}

#[inline]
fn cos64(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    sin_cos64(x).1
}

#[inline]
fn tan64(x: f64) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    let (s, c) = sin_cos64(x);
    s / c
}

/// atan(t) for |t| <= tan(pi/8).
#[inline]
fn atan_small(t: f64) -> f64 {
    t * poly(t * t, &ATAN_COEFFS)
}

#[inline]
fn atan_nonnegative(z: f64) -> f64 {
    if z > TAN_3PI_8 {
        FRAC_PI_2 - atan_small(1.0 / z)
    } else if z > TAN_PI_8 {
        FRAC_PI_4 + atan_small((z - 1.0) / (z + 1.0))
    } else {
        atan_small(z)
    }
}

#[inline]
fn atan2_64(y: f64, x: f64) -> f64 {
    if x.is_nan() || y.is_nan() {
        return f64::NAN;
    }
    let z = if x.is_infinite() && y.is_infinite() {
        1.0
    } else if y == 0.0 {
        0.0
    } else {
        (y / x).abs()
    };
    let a = atan_nonnegative(z);
    let a = if x.is_sign_negative() { PI - a } else { a };
    if y.is_sign_negative() { -a } else { a }
}

#[inline]
fn asin64(x: f64) -> f64 {
    atan2_64(x, super::round::sqrt64((1.0 - x) * (1.0 + x)))
}

#[inline]
fn acos64(x: f64) -> f64 {
    atan2_64(super::round::sqrt64((1.0 - x) * (1.0 + x)), x)
}

/// Sine of `x` radians. Within 1 ulp of `f32::sin` on every finite input (tested against `std`).
/// `NaN` for infinite `x`.
///
/// ```
/// assert_eq!(aurea_math::sin(0.0), 0.0);
/// assert!((aurea_math::sin(core::f32::consts::FRAC_PI_2) - 1.0).abs() < 1e-6);
/// ```
#[inline]
pub fn sin(x: f32) -> f32 {
    narrow(sin64(f64::from(x)))
}

/// Cosine of `x` radians. Within 1 ulp of `f32::cos` on every finite input (tested against `std`).
/// `NaN` for infinite `x`.
#[inline]
pub fn cos(x: f32) -> f32 {
    narrow(cos64(f64::from(x)))
}

/// Tangent of `x` radians. Within 1 ulp of `f32::tan` on every finite input (tested against `std`).
/// `NaN` for infinite `x`.
#[inline]
pub fn tan(x: f32) -> f32 {
    narrow(tan64(f64::from(x)))
}

/// Sine and cosine of `x` radians, from one reduction. Each within 1 ulp of `std`.
/// `(NaN, NaN)` for infinite `x`.
///
/// ```
/// let (s, c) = aurea_math::sin_cos(0.0);
/// assert_eq!((s, c), (0.0, 1.0));
/// ```
#[inline]
pub fn sin_cos(x: f32) -> (f32, f32) {
    if !x.is_finite() {
        return (f32::NAN, f32::NAN);
    }
    let (s, c) = sin_cos64(f64::from(x));
    (narrow(s), narrow(c))
}

/// Angle of the point `(x, y)` from the positive x axis, in radians. Takes `y` first. Within 1 ulp
/// of `f32::atan2` (tested against `std`).
///
/// ```
/// let a = aurea_math::atan2(1.0, -1.0);
/// assert!((a - 3.0 * core::f32::consts::FRAC_PI_4).abs() < 1e-6);
/// ```
#[inline]
pub fn atan2(y: f32, x: f32) -> f32 {
    narrow(atan2_64(f64::from(y), f64::from(x)))
}

/// Arc sine, in radians. Within 1 ulp of `f32::asin` on [-1, 1] (tested against `std`). `NaN`
/// outside [-1, 1].
#[inline]
pub fn asin(x: f32) -> f32 {
    narrow(asin64(f64::from(x)))
}

/// Arc cosine, in radians. Within 1 ulp of `f32::acos` on [-1, 1] (tested against `std`). `NaN`
/// outside [-1, 1].
#[inline]
pub fn acos(x: f32) -> f32 {
    narrow(acos64(f64::from(x)))
}

/// Arc tangent, in radians. Within 1 ulp of `f32::atan` (tested against `std`).
#[inline]
pub fn atan(x: f32) -> f32 {
    narrow(atan2_64(f64::from(x), 1.0))
}

/// `f64` versions of the functions in this file.
pub mod double {
    use super::{acos64, asin64, atan2_64, cos64, sin_cos64, sin64, tan64};

    /// Sine of `x` radians. Within 8 ulp of `f64::sin` on every finite input (tested).
    #[inline]
    pub fn sin(x: f64) -> f64 {
        sin64(x)
    }

    /// Cosine of `x` radians. Within 8 ulp of `f64::cos` on every finite input (tested).
    #[inline]
    pub fn cos(x: f64) -> f64 {
        cos64(x)
    }

    /// Tangent of `x` radians. Within 8 ulp of `f64::tan` on every finite input (tested).
    #[inline]
    pub fn tan(x: f64) -> f64 {
        tan64(x)
    }

    /// Sine and cosine of `x` radians, from one reduction. Each within 8 ulp of `std`.
    #[inline]
    pub fn sin_cos(x: f64) -> (f64, f64) {
        if !x.is_finite() {
            return (f64::NAN, f64::NAN);
        }
        sin_cos64(x)
    }

    /// Angle of the point `(x, y)` from the positive x axis, in radians. Within 8 ulp of
    /// `f64::atan2` (tested against `std`).
    #[inline]
    pub fn atan2(y: f64, x: f64) -> f64 {
        atan2_64(y, x)
    }

    /// Arc sine, in radians. Within 16 ulp of `f64::asin` on [-1, 1] (tested against `std`).
    #[inline]
    pub fn asin(x: f64) -> f64 {
        asin64(x)
    }

    /// Arc cosine, in radians. Within 16 ulp of `f64::acos` on [-1, 1] (tested against `std`).
    #[inline]
    pub fn acos(x: f64) -> f64 {
        acos64(x)
    }

    /// Arc tangent, in radians. Within 16 ulp of `f64::atan` (tested against `std`).
    #[inline]
    pub fn atan(x: f64) -> f64 {
        atan2_64(x, 1.0)
    }
}
