//! Float functions the rasterizer needs, computed by `libm` so the same arithmetic runs with and
//! without `std`.

use libm::{
    acosf, atan2f, ceilf, cosf, expf, floorf, hypotf, powf as pow, roundf, sinf, sqrtf, tanf,
};

/// Arc cosine, in radians.
pub fn acos(x: f32) -> f32 {
    acosf(x)
}

/// Rounds down to the nearest integer.
pub fn floor(x: f32) -> f32 {
    floorf(x)
}

/// Rounds up to the nearest integer.
pub fn ceil(x: f32) -> f32 {
    ceilf(x)
}

/// Rounds to the nearest integer, halves away from zero.
pub fn round(x: f32) -> f32 {
    roundf(x)
}

/// Square root.
pub fn sqrt(x: f32) -> f32 {
    sqrtf(x)
}

/// `e` raised to `x`.
pub fn exp(x: f32) -> f32 {
    expf(x)
}

/// Sine of `x` radians.
pub fn sin(x: f32) -> f32 {
    sinf(x)
}

/// Cosine of `x` radians.
pub fn cos(x: f32) -> f32 {
    cosf(x)
}

/// Tangent of `x` radians.
pub fn tan(x: f32) -> f32 {
    tanf(x)
}

/// Sine and cosine of `x` radians.
pub fn sin_cos(x: f32) -> (f32, f32) {
    (sinf(x), cosf(x))
}

/// Angle of the point `(x, y)` from the positive x axis.
pub fn atan2(y: f32, x: f32) -> f32 {
    atan2f(y, x)
}

/// Length of the vector `(x, y)`, without overflow.
pub fn hypot(x: f32, y: f32) -> f32 {
    hypotf(x, y)
}

/// `x` raised to `y`.
pub fn powf(x: f32, y: f32) -> f32 {
    pow(x, y)
}

/// Remainder of `x` divided by `rhs`, never negative.
pub fn rem_euclid(x: f32, rhs: f32) -> f32 {
    let r = x % rhs;
    if r < 0.0 { r + rhs.abs() } else { r }
}
