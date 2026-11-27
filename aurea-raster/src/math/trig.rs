//! Sine, cosine, tangent, arc tangent and arc cosine.

use core::f64::consts::{FRAC_2_PI, FRAC_PI_2, FRAC_PI_4, PI};

use super::narrow;

const PIO2_HI: f64 = 1.5707963267341256;
const PIO2_MID: f64 = 6.07710050359346e-11;
const PIO2_LO: f64 = 2.912732056093356e-20;
const TAN_PI_8: f64 = 0.414_213_562_373_095_03;
const TAN_3PI_8: f64 = 2.414_213_562_373_095;
const ATAN_TERMS: u32 = 24;

#[allow(clippy::cast_possible_truncation)]
fn reduce(x: f64) -> (f64, i64) {
    let y = x * FRAC_2_PI;
    let k = (if y < 0.0 { y - 0.5 } else { y + 0.5 }) as i64;
    let kf = k as f64;
    let r = ((x - kf * PIO2_HI) - kf * PIO2_MID) - kf * PIO2_LO;
    (r, k & 3)
}

fn sin_poly(r: f64) -> f64 {
    let r2 = r * r;
    r * (1.0
        + r2 * (-1.0 / 6.0
            + r2 * (1.0 / 120.0
                + r2 * (-1.0 / 5040.0
                    + r2 * (1.0 / 362_880.0
                        + r2 * (-1.0 / 39_916_800.0 + r2 * (1.0 / 6_227_020_800.0)))))))
}

fn cos_poly(r: f64) -> f64 {
    let r2 = r * r;
    1.0 + r2
        * (-1.0 / 2.0
            + r2 * (1.0 / 24.0
                + r2 * (-1.0 / 720.0
                    + r2 * (1.0 / 40_320.0
                        + r2 * (-1.0 / 3_628_800.0
                            + r2 * (1.0 / 479_001_600.0 + r2 * (-1.0 / 87_178_291_200.0)))))))
}

fn sin_cos64(x: f64) -> (f64, f64) {
    if !x.is_finite() {
        return (f64::NAN, f64::NAN);
    }
    let (r, quadrant) = reduce(x);
    let (s, c) = (sin_poly(r), cos_poly(r));
    match quadrant {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

fn atan_small(t: f64) -> f64 {
    let u = -t * t;
    let mut series = 0.0;
    for k in (0..=ATAN_TERMS).rev() {
        series = series * u + 1.0 / f64::from(2 * k + 1);
    }
    t * series
}

fn atan_nonnegative(z: f64) -> f64 {
    if z > TAN_3PI_8 {
        FRAC_PI_2 - atan_small(1.0 / z)
    } else if z > TAN_PI_8 {
        FRAC_PI_4 + atan_small((z - 1.0) / (z + 1.0))
    } else {
        atan_small(z)
    }
}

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

fn sqrt64(s: f64) -> f64 {
    let seed = f64::from(super::sqrt(narrow(s)));
    if seed == 0.0 {
        return seed;
    }
    0.5 * (seed + s / seed)
}

/// Sine of `x` radians.
pub fn sin(x: f32) -> f32 {
    narrow(sin_cos64(f64::from(x)).0)
}

/// Cosine of `x` radians.
pub fn cos(x: f32) -> f32 {
    narrow(sin_cos64(f64::from(x)).1)
}

/// Tangent of `x` radians.
pub fn tan(x: f32) -> f32 {
    let (s, c) = sin_cos64(f64::from(x));
    narrow(s / c)
}

/// Sine and cosine of `x` radians.
pub fn sin_cos(x: f32) -> (f32, f32) {
    let (s, c) = sin_cos64(f64::from(x));
    (narrow(s), narrow(c))
}

/// Angle of the point `(x, y)` from the positive x axis.
pub fn atan2(y: f32, x: f32) -> f32 {
    narrow(atan2_64(f64::from(y), f64::from(x)))
}

/// Arc cosine, in radians.
pub fn acos(x: f32) -> f32 {
    let x = f64::from(x);
    narrow(atan2_64(sqrt64(1.0 - x * x), x))
}
