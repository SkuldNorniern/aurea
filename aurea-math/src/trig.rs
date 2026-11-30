//! Sine, cosine, tangent, arc tangent and arc cosine.
//!
//! Arguments up to 2^19 reduce with a three-part pi/2 (34 + 34 + 53 bits), so `k * part` is exact
//! and the reduced argument is exact to well below the f64 rounding of `r`. Larger finite arguments reduce with
//! a 256-bit expansion of 2/pi (Payne-Hanek style): the integer and fraction bits of
//! `|x| * 2/pi` are read off one exact multi-word product, so every finite `f32` is covered.
//!
//! Constants are computed with 150-digit mpmath, not copied. `PIO2_*` split pi/2 with the top two
//! parts at 34 bits each. `TWO_OVER_PI_256` is floor(2/pi * 2^256) as little-endian 64-bit limbs.
//! `SIN_COEFFS` and `COS_COEFFS` are the Taylor series of sin(r)/r and cos(r) in r^2, truncated
//! where the next term is below 2^-53 on |r| <= pi/4. `ATAN_COEFFS` is a degree-9 Chebyshev-node
//! interpolant of atan(t)/t in t^2 on [0, (sqrt2 - 1)^2], with relative error 2^-49.9.

use core::f64::consts::{FRAC_2_PI, FRAC_PI_2, FRAC_PI_4, PI};

use super::{narrow, poly};

/// 1.5 * 2^52, see `exp.rs`.
const MAGIC: f64 = 6_755_399_441_055_744.0;
const PIO2_1: f64 = 1.5707963267341256;
const PIO2_2: f64 = 6.077100506303966e-11;
const PIO2_3: f64 = 2.0222662487959506e-21;
/// Largest |x| that uses the three-part reduction (2^19).
const FAST_LIMIT: f32 = 524_288.0;
const TWO_OVER_PI_256: [u64; 4] = [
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

/// Reduces `x` to `r` in [-pi/4, pi/4] (up to rounding) and a quadrant `q`, so `x = q * pi/2 + r`.
/// `q` is kept as an `i64` and only its low two bits are used.
#[allow(clippy::cast_possible_truncation)]
#[inline]
fn reduce_fast(x: f64) -> (f64, i64) {
    let kf = (x * FRAC_2_PI + MAGIC) - MAGIC;
    let r = ((x - kf * PIO2_1) - kf * PIO2_2) - kf * PIO2_3;
    (r, kf as i64)
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
#[inline]
fn shl(z: [u64; 8], n: u32) -> [u64; 8] {
    let w = usize::try_from(n / 64).unwrap_or(8);
    let b = n % 64;
    let mut out = [0u64; 8];
    for (i, slot) in out.iter_mut().enumerate().skip(w) {
        let src = i - w;
        let high = if b > 0 && src > 0 {
            z[src - 1] >> (64 - b)
        } else {
            0
        };
        *slot = (z[src] << b) | high;
    }
    out
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
#[inline]
fn shr(z: [u64; 8], n: u32) -> [u64; 8] {
    let w = usize::try_from(n / 64).unwrap_or(8);
    let b = n % 64;
    let mut out = [0u64; 8];
    for (i, slot) in out.iter_mut().enumerate() {
        let src = i + w;
        if src < 8 {
            let low = if b > 0 && src + 1 < 8 {
                z[src + 1] << (64 - b)
            } else {
                0
            };
            *slot = (z[src] >> b) | low;
        }
    }
    out
}

/// Payne-Hanek reduction for `|x| > 2^19`. `|x| = m * 2^shift` with a 24-bit `m`, so
/// `|x| * 2/pi = (m * T) * 2^shift / 2^256`, and the bits above 2^256 give the quadrant.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn reduce_large(x: f32) -> (f64, i64) {
    let bits = x.to_bits();
    let m = u64::from((bits & 0x007f_ffff) | 0x0080_0000);
    let shift = i64::from((bits >> 23) & 0xff) - 150;
    let mut z = [0u64; 8];
    let mut carry = 0u128;
    for (slot, &t) in z.iter_mut().zip(TWO_OVER_PI_256.iter()) {
        let p = u128::from(m) * u128::from(t) + carry;
        *slot = p as u64;
        carry = p >> 64;
    }
    z[4] = carry as u64;
    let z = if shift >= 0 {
        shl(z, shift as u32)
    } else {
        shr(z, (-shift) as u32)
    };

    let mut quadrant = (z[4] & 3) as i64;
    let mut frac = [z[0], z[1], z[2], z[3]];
    let mut negative = false;
    if frac[3] >> 63 == 1 {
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
    // Horner over the limbs, least significant first: v = sum limb_i * 2^(-64 (4 - i)).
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
fn reduce(x: f32) -> (f64, i64) {
    if x.abs() <= FAST_LIMIT {
        reduce_fast(f64::from(x))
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
fn sin_cos64(x: f32) -> (f64, f64) {
    let (r, q) = reduce(x);
    let (s, c) = (sin_kernel(r), cos_kernel(r));
    let odd = q & 1 == 1;
    (
        flip(pick(s, c, odd), q & 2 == 2),
        flip(pick(c, s, odd), (q + 1) & 2 == 2),
    )
}

/// Sine of `x` radians. Within 1 ulp of `f32::sin` on every finite input (tested against `std`).
#[inline]
pub fn sin(x: f32) -> f32 {
    if !x.is_finite() {
        return f32::NAN;
    }
    narrow(sin_cos64(x).0)
}

/// Cosine of `x` radians. Within 1 ulp of `f32::cos` on every finite input (tested against `std`).
#[inline]
pub fn cos(x: f32) -> f32 {
    if !x.is_finite() {
        return f32::NAN;
    }
    narrow(sin_cos64(x).1)
}

/// Tangent of `x` radians. Within 1 ulp of `f32::tan` on every finite input (tested against `std`).
#[inline]
pub fn tan(x: f32) -> f32 {
    if !x.is_finite() {
        return f32::NAN;
    }
    let (s, c) = sin_cos64(x);
    narrow(s / c)
}

/// Sine and cosine of `x` radians, from one reduction. Each within 1 ulp of `std`.
#[inline]
pub fn sin_cos(x: f32) -> (f32, f32) {
    if !x.is_finite() {
        return (f32::NAN, f32::NAN);
    }
    let (s, c) = sin_cos64(x);
    (narrow(s), narrow(c))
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

/// `sqrt(s)` for `s` in [0, 1]: an `f32` hardware seed refined by one Newton step in `f64`.
#[inline]
fn sqrt64(s: f64) -> f64 {
    let seed = f64::from(super::sqrt(narrow(s)));
    if seed == 0.0 {
        return seed;
    }
    0.5 * (seed + s / seed)
}

/// Angle of the point `(x, y)` from the positive x axis, in radians. Within 1 ulp of
/// `f32::atan2` (tested against `std`).
#[inline]
pub fn atan2(y: f32, x: f32) -> f32 {
    narrow(atan2_64(f64::from(y), f64::from(x)))
}

/// Arc cosine, in radians. Within 1 ulp of `f32::acos` on [-1, 1] (tested against `std`).
#[inline]
pub fn acos(x: f32) -> f32 {
    let x = f64::from(x);
    narrow(atan2_64(sqrt64(1.0 - x * x), x))
}
