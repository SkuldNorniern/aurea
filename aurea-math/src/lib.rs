//! Float functions computed from `core` alone, so the results are the same with and without `std`
//! and on every target. No platform math library is called. Transcendental functions evaluate in
//! `f64` and round once to `f32`.
//!
//! The one hardware path is [`sqrt`], which uses the instruction where it is correctly rounded.

#![no_std]
#![deny(unsafe_code)]

mod exp;
mod trig;

#[cfg(test)]
mod tests;

pub use exp::{exp, powf};
pub use trig::{acos, atan2, cos, sin, sin_cos, tan};

const SIGN: u32 = 0x8000_0000;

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

#[allow(clippy::cast_possible_truncation)]
#[inline]
fn narrow(x: f64) -> f32 {
    x as f32
}

#[inline]
fn trunc(x: f32) -> f32 {
    let bits = x.to_bits();
    let biased = (bits >> 23) & 0xff;
    if biased < 127 {
        return f32::from_bits(bits & SIGN);
    }
    if biased >= 150 {
        return x;
    }
    f32::from_bits(bits & !((1u32 << (150 - biased)) - 1))
}

/// Rounds down to the nearest integer.
#[inline]
pub fn floor(x: f32) -> f32 {
    let t = trunc(x);
    if x < t { t - 1.0 } else { t }
}

/// Rounds up to the nearest integer.
#[inline]
pub fn ceil(x: f32) -> f32 {
    let t = trunc(x);
    if x > t { t + 1.0 } else { t }
}

/// Rounds to the nearest integer, halves away from zero.
#[inline]
pub fn round(x: f32) -> f32 {
    let t = trunc(x);
    let frac = x - t;
    if frac >= 0.5 {
        t + 1.0
    } else if frac <= -0.5 {
        t - 1.0
    } else {
        t
    }
}

/// Square root, correctly rounded.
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

/// Integer square root of the significand, then one rounding to 24 bits. Exact for every input.
#[cfg(any(test, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
fn sqrt_soft(x: f32) -> f32 {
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

/// Length of the vector `(x, y)`, without overflow. Within 2 ulp of `f32::hypot` (tested).
#[inline]
pub fn hypot(x: f32, y: f32) -> f32 {
    let (a, b) = (x.abs(), y.abs());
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

/// Remainder of `x` divided by `rhs`, never negative.
pub fn rem_euclid(x: f32, rhs: f32) -> f32 {
    let r = x % rhs;
    if r < 0.0 { r + rhs.abs() } else { r }
}
