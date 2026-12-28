//! Sine, cosine, tangent, the inverse functions and two-argument arc tangent.
//!
//! Arguments up to 2^19 reduce with a four-part pi/2 (33 + 33 + 33 + 53 bits): each `k * part`
//! is exact for |k| < 2^19, so the reduced argument is correct to well below the `f64` rounding
//! of `r`. Larger finite arguments reduce with a 1280-bit expansion of 2/pi (Payne-Hanek style):
//! the integer and fraction bits of `|x| * 2/pi` are read off one exact multi-word product, so
//! every finite `f64` is covered.
//!
//! Constants are computed with 150-digit arithmetic, not copied. `PIO2_*` split pi/2.
//! `TWO_OVER_PI` is floor(2/pi * 2^1280) as little-endian 64-bit limbs. The
//! polynomials are Remez fits, a short set for `f32` and a longer one for `f64`.

use core::f64::consts::{FRAC_2_PI, FRAC_PI_2, FRAC_PI_4, PI};
use core::ops::Range;

use super::{narrow, pick, poly};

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
/// `P` in `sin r = r (1 + r^2 P(r^2))` on |r| <= pi/4, relative error 2^-47.6.
const SIN32: [f64; 5] = [
    -0.16666666666631608,
    0.008333333325273985,
    -0.00019841263824066341,
    2.755535796978309e-06,
    -2.476166688990557e-08,
];
/// As `SIN32`, relative error 2^-58.
const SIN64: [f64; 6] = [
    -0.16666666666666632,
    0.008333333333322418,
    -0.00019841269829812313,
    2.755731369355535e-06,
    -2.5050758382251443e-08,
    1.589681169738674e-10,
];
/// `P` in `cos r = 1 + r^2 P(r^2)` on |r| <= pi/4, relative error 2^-43.6.
const COS32: [f64; 5] = [
    -0.4999999999948912,
    0.04166666655338089,
    -0.0013888880656903314,
    2.4798960198753962e-05,
    -2.717475104054353e-07,
];
/// As `COS32`, relative error 2^-64.5.
const COS64: [f64; 7] = [
    -0.5,
    0.04166666666666647,
    -0.0013888888888861986,
    2.4801587284087476e-05,
    -2.755731311542644e-07,
    2.0875581888490065e-09,
    -1.1353269360193271e-11,
];
/// `P` in `atan t = t + t^3 P(t^2)` on |t| <= sqrt2 - 1, relative error 2^-45.1.
const ATAN32: [f64; 8] = [
    -0.3333333333169727,
    0.19999999685640532,
    -0.1428569359725796,
    0.1111045002132674,
    -0.09079138225806735,
    0.07568545390998345,
    -0.05891081899632172,
    0.03089510922831568,
];
/// As `ATAN32`, relative error 2^-59.5.
const ATAN64: [f64; 11] = [
    -0.333333333333332,
    0.19999999999954085,
    -0.14285714280248754,
    0.1111111078614798,
    -0.09090897836699327,
    0.07692061641050264,
    -0.06663120424290271,
    0.058480091862620036,
    -0.0503984664346879,
    0.03807834798658219,
    -0.01792230732045719,
];
/// `P` in `asin t = t + t^3 P(t^2)` on |t| <= 1/2, relative error 2^-43.9.
const ASIN32: [f64; 9] = [
    0.16666666669695757,
    0.07499999525595694,
    0.04464311247030908,
    0.030375233205075926,
    0.022471303049238417,
    0.016477794659596066,
    0.01863008960758965,
    -0.0028574824347684757,
    0.031958516330247065,
];
/// As `ASIN32`, relative error 2^-59.8.
const ASIN64: [f64; 13] = [
    0.16666666666666763,
    0.07499999999970258,
    0.04464285717512345,
    0.030381942683512922,
    0.02237221566275458,
    0.017351600055021694,
    0.013980961818688582,
    0.01139777350682629,
    0.010786540404051451,
    0.003683007549059966,
    0.021763564784529517,
    -0.021077362227207012,
    0.032676920679235534,
];
/// What the `f64` pi/2 is short of pi/2.
const PIO2_TAIL: f64 = 6.123233995736766e-17;
/// tan(pi/8) = sqrt2 - 1.
const TAN_PI_8: f64 = 0.414_213_562_373_095_03;
/// tan(3pi/8) = sqrt2 + 1.
const TAN_3PI_8: f64 = 2.414_213_562_373_095;
/// 2^-64, the weight of one limb of the fraction.
const LIMB_SCALE: f64 = 5.421_010_862_427_522e-20;
/// Limbs in the product `m * TWO_OVER_PI`: twenty from the table, one for the carry.
const PRODUCT_LIMBS: usize = 21;

/// Reduces `x` to `r` in [-pi/4, pi/4] (up to rounding) and a quadrant `q`, so `x = q * pi/2 + r`.
/// Only the low two bits of `q` count.
#[inline]
fn reduce_fast(x: f64) -> (f64, u64) {
    let shifted = x * FRAC_2_PI + MAGIC;
    let kf = shifted - MAGIC;
    let r = (((x - kf * PIO2_1) - kf * PIO2_2) - kf * PIO2_3) - kf * PIO2_4;
    (r, shifted.to_bits())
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
fn reduce_large(x: f64) -> (f64, u64) {
    if !x.is_finite() {
        return (f64::NAN, 0);
    }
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
    let mut quadrant = take64(&p, b) & 3;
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
        (-r, quadrant.wrapping_neg())
    } else {
        (r, quadrant)
    }
}

#[inline]
fn reduce(x: f64) -> (f64, u64) {
    if x.abs() <= FAST_LIMIT {
        reduce_fast(x)
    } else {
        reduce_large(x)
    }
}

#[inline]
fn sin_kernel<const N: usize>(r: f64, coeffs: &[f64; N]) -> f64 {
    let z = r * r;
    r * (1.0 + z * poly(z, coeffs))
}

#[inline]
fn cos_kernel<const N: usize>(r: f64, coeffs: &[f64; N]) -> f64 {
    let z = r * r;
    1.0 + z * poly(z, coeffs)
}

/// Negates `v` when `flag`, by flipping the sign bit.
#[inline]
fn flip(v: f64, flag: bool) -> f64 {
    f64::from_bits(v.to_bits() ^ (u64::from(flag) << 63))
}

/// `(sin x, cos x)`, `NaN` for infinite `x`. The quadrant only selects and signs the two kernels,
/// so it is applied without branches (random quadrants would mispredict).
#[inline]
fn sin_cos_by<const S: usize, const C: usize>(
    x: f64,
    sin: &[f64; S],
    cos: &[f64; C],
) -> (f64, f64) {
    let (r, q) = reduce(x);
    let (s, c) = (sin_kernel(r, sin), cos_kernel(r, cos));
    let odd = q & 1 == 1;
    (
        flip(pick(s, c, odd), q & 2 == 2),
        flip(pick(c, s, odd), q.wrapping_add(1) & 2 == 2),
    )
}

#[inline]
fn sin_cos_short(x: f32) -> (f64, f64) {
    sin_cos_by(f64::from(x), &SIN32, &COS32)
}

#[inline]
fn sin_cos64(x: f64) -> (f64, f64) {
    sin_cos_by(x, &SIN64, &COS64)
}

/// Splits the angle of `y / x`, both from 0 up, into `quarters * pi/4 + atan(t)` with |t| at most
/// tan(pi/8). Divides once: the numerator and divisor are picked first.
#[inline]
fn atan_ratio(y: f64, x: f64) -> (f64, f64) {
    let steep = y > TAN_3PI_8 * x;
    let middle = !steep && y > TAN_PI_8 * x;
    let num = pick(pick(y, y - x, middle), -x, steep);
    let den = pick(pick(x, y + x, middle), y, steep);
    let quarters = pick(pick(0.0, 1.0, middle), 2.0, steep);
    (quarters, num / den)
}

#[inline]
fn atan2_by<const N: usize>(y: f64, x: f64, coeffs: &[f64; N]) -> f64 {
    let (quarters, t) = atan_ratio(y.abs(), x.abs());
    let z = t * t;
    let (quarters, t) = if x.is_sign_negative() {
        (4.0 - quarters, -t)
    } else {
        (quarters, t)
    };
    let rest = t * z * poly(z, coeffs) + quarters * (0.5 * PIO2_TAIL);
    let a = quarters * FRAC_PI_4 + (t + rest);
    if y.is_sign_negative() { -a } else { a }
}

/// `atan2` where the ratio is not a number: both zero, both infinite, or `NaN`.
fn atan2_edge(y: f64, x: f64) -> f64 {
    if x.is_nan() || y.is_nan() {
        return f64::NAN;
    }
    let a = match (y == 0.0, x.is_sign_negative()) {
        (true, false) => 0.0,
        (true, true) => PI,
        (false, false) => FRAC_PI_4,
        (false, true) => 3.0 * FRAC_PI_4,
    };
    if y.is_sign_negative() { -a } else { a }
}

#[inline]
fn is_edge(y: f64, x: f64) -> bool {
    let (sum, both) = (y.abs() + x.abs(), y.abs() == x.abs());
    sum.is_nan() || (both && (sum == 0.0 || sum.is_infinite()))
}

#[inline]
fn atan2_64(y: f64, x: f64) -> f64 {
    /// The sums and products in `atan_ratio` stay finite and normal for sides in this range.
    const SAFE: Range<f64> = 1e-290..1e290;
    if is_edge(y, x) {
        return atan2_edge(y, x);
    }
    if SAFE.contains(&y.abs()) && SAFE.contains(&x.abs()) {
        return atan2_by(y, x, &ATAN64);
    }
    // the angle only needs the ratio
    let z = y.abs() / x.abs();
    atan2_by(
        super::round::double::copysign(z, y),
        super::round::double::copysign(1.0, x),
        &ATAN64,
    )
}

/// `atan x`, with 1 as the other side.
#[inline]
fn atan_by<const N: usize>(x: f64, coeffs: &[f64; N]) -> f64 {
    atan2_by(x, 1.0, coeffs)
}

/// The arc sine of `a` up to 1/2. Above that, `true` and the arc sine of `sqrt((1 - a) / 2)`, as
/// `asin a = pi/2 - 2 asin(sqrt((1 - a) / 2))`.
#[inline]
fn asin_near<const N: usize>(a: f64, coeffs: &[f64; N]) -> (bool, f64) {
    let far = a > 0.5;
    let half = 0.5 * (1.0 - a);
    let z = pick(a * a, half, far);
    let t = pick(a, super::round::sqrt64(half), far);
    (far, t + t * z * poly(z, coeffs))
}

#[inline]
fn asin_by<const N: usize>(x: f64, coeffs: &[f64; N]) -> f64 {
    let (far, near) = asin_near(x.abs(), coeffs);
    let a = if far {
        FRAC_PI_2 - (2.0 * near - PIO2_TAIL)
    } else {
        near
    };
    super::round::double::copysign(a, x)
}

#[inline]
fn acos_by<const N: usize>(x: f64, coeffs: &[f64; N]) -> f64 {
    let (far, near) = asin_near(x.abs(), coeffs);
    match (far, x.is_sign_negative()) {
        (true, false) => 2.0 * near,
        (true, true) => PI - (2.0 * near - 2.0 * PIO2_TAIL),
        (false, false) => FRAC_PI_2 - (near - PIO2_TAIL),
        (false, true) => FRAC_PI_2 + (near + PIO2_TAIL),
    }
}

/// Sine of `x` radians. Within 1 ulp of `f32::sin` on every finite input (tested against `std`).
/// `NaN` for infinite `x`.
///
/// ```
/// assert_eq!(mantissa::sin(0.0), 0.0);
/// assert!((mantissa::sin(core::f32::consts::FRAC_PI_2) - 1.0).abs() < 1e-6);
/// ```
#[inline]
pub fn sin(x: f32) -> f32 {
    narrow(sin_cos_short(x).0)
}

/// Cosine of `x` radians. Within 1 ulp of `f32::cos` on every finite input (tested against `std`).
/// `NaN` for infinite `x`.
#[inline]
pub fn cos(x: f32) -> f32 {
    narrow(sin_cos_short(x).1)
}

/// Tangent of `x` radians. Within 1 ulp of `f32::tan` on every finite input (tested against `std`).
/// `NaN` for infinite `x`.
#[inline]
pub fn tan(x: f32) -> f32 {
    let (s, c) = sin_cos_short(x);
    narrow(s / c)
}

/// Sine and cosine of `x` radians, from one reduction. Each within 1 ulp of `std`.
/// `(NaN, NaN)` for infinite `x`.
///
/// ```
/// let (s, c) = mantissa::sin_cos(0.0);
/// assert_eq!((s, c), (0.0, 1.0));
/// ```
#[inline]
pub fn sin_cos(x: f32) -> (f32, f32) {
    let (s, c) = sin_cos_short(x);
    (narrow(s), narrow(c))
}

/// Angle of the point `(x, y)` from the positive x axis, in radians. Takes `y` first. Within 1 ulp
/// of `f32::atan2` (tested against `std`).
///
/// ```
/// let a = mantissa::atan2(1.0, -1.0);
/// assert!((a - 3.0 * core::f32::consts::FRAC_PI_4).abs() < 1e-6);
/// ```
#[inline]
pub fn atan2(y: f32, x: f32) -> f32 {
    let (y, x) = (f64::from(y), f64::from(x));
    narrow(if is_edge(y, x) {
        atan2_edge(y, x)
    } else {
        atan2_by(y, x, &ATAN32)
    })
}

/// Arc sine, in radians. Within 1 ulp of `f32::asin` on [-1, 1] (tested against `std`). `NaN`
/// outside [-1, 1].
#[inline]
pub fn asin(x: f32) -> f32 {
    narrow(asin_by(f64::from(x), &ASIN32))
}

/// Arc cosine, in radians. Within 1 ulp of `f32::acos` on [-1, 1] (tested against `std`). `NaN`
/// outside [-1, 1].
#[inline]
pub fn acos(x: f32) -> f32 {
    narrow(acos_by(f64::from(x), &ASIN32))
}

/// Arc tangent, in radians. Within 1 ulp of `f32::atan` (tested against `std`).
#[inline]
pub fn atan(x: f32) -> f32 {
    narrow(atan_by(f64::from(x), &ATAN32))
}

/// `f64` versions of the functions in this file.
pub mod double {
    use super::{ASIN64, ATAN64, acos_by, asin_by, atan_by, atan2_64, sin_cos64};

    /// Sine of `x` radians. Within 4 ulp of `f64::sin` on every finite input (tested).
    #[inline]
    pub fn sin(x: f64) -> f64 {
        sin_cos64(x).0
    }

    /// Cosine of `x` radians. Within 4 ulp of `f64::cos` on every finite input (tested).
    #[inline]
    pub fn cos(x: f64) -> f64 {
        sin_cos64(x).1
    }

    /// Tangent of `x` radians. Within 4 ulp of `f64::tan` on every finite input (tested).
    #[inline]
    pub fn tan(x: f64) -> f64 {
        let (s, c) = sin_cos64(x);
        s / c
    }

    /// Sine and cosine of `x` radians, from one reduction. Each within 4 ulp of `std`.
    #[inline]
    pub fn sin_cos(x: f64) -> (f64, f64) {
        sin_cos64(x)
    }

    /// Angle of the point `(x, y)` from the positive x axis, in radians. Within 3 ulp of
    /// `f64::atan2` (tested against `std`).
    #[inline]
    pub fn atan2(y: f64, x: f64) -> f64 {
        atan2_64(y, x)
    }

    /// Arc sine, in radians. Within 3 ulp of `f64::asin` on [-1, 1] (tested against `std`).
    #[inline]
    pub fn asin(x: f64) -> f64 {
        asin_by(x, &ASIN64)
    }

    /// Arc cosine, in radians. Within 3 ulp of `f64::acos` on [-1, 1] (tested against `std`).
    #[inline]
    pub fn acos(x: f64) -> f64 {
        acos_by(x, &ASIN64)
    }

    /// Arc tangent, in radians. Within 3 ulp of `f64::atan` (tested against `std`).
    #[inline]
    pub fn atan(x: f64) -> f64 {
        atan_by(x, &ATAN64)
    }
}
