use libm::{atan2f, ceilf, cosf, expf, floorf, hypotf, powf as pow, roundf, sinf, sqrtf, tanf};

pub fn floor(x: f32) -> f32 {
    floorf(x)
}

pub fn ceil(x: f32) -> f32 {
    ceilf(x)
}

pub fn round(x: f32) -> f32 {
    roundf(x)
}

pub fn sqrt(x: f32) -> f32 {
    sqrtf(x)
}

pub fn exp(x: f32) -> f32 {
    expf(x)
}

pub fn sin(x: f32) -> f32 {
    sinf(x)
}

pub fn cos(x: f32) -> f32 {
    cosf(x)
}

pub fn tan(x: f32) -> f32 {
    tanf(x)
}

pub fn sin_cos(x: f32) -> (f32, f32) {
    (sinf(x), cosf(x))
}

pub fn atan2(y: f32, x: f32) -> f32 {
    atan2f(y, x)
}

pub fn hypot(x: f32, y: f32) -> f32 {
    hypotf(x, y)
}

pub fn powf(x: f32, y: f32) -> f32 {
    pow(x, y)
}

pub fn rem_euclid(x: f32, rhs: f32) -> f32 {
    let r = x % rhs;
    if r < 0.0 { r + rhs.abs() } else { r }
}
