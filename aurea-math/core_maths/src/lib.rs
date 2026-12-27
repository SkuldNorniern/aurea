//! Extension trait for full float functionality in `#[no_std]`, backed by `aurea-math`.
//!
//! This crate stands in for `core_maths` 0.1.1. It has the same crate name, trait name and method
//! signatures, so code written against `core_maths` compiles unchanged. The implementations are
//! the `aurea-math` functions, not libm.
//!
//! # Usage
//! ```rust
//! #[allow(unused_imports)] // will be unused on std targets
//! use core_maths::*;
//!
//! assert_eq!(3.9f64.floor(), 3.0);
//! assert_eq!(2.0f32.sqrt().powi(2).round(), 2.0);
//! ```

#![no_std]
#![warn(missing_docs)]

/// Float functions that `core` lacks, as methods on `f32` and `f64`.
///
/// Each method returns what the same-named `std` method returns, within the accuracy stated in
/// `aurea-math`.
pub trait CoreFloat: Sized + Copy {
    /// Largest integer less than or equal to `self`.
    #[must_use]
    fn floor(self) -> Self;
    /// Smallest integer greater than or equal to `self`.
    #[must_use]
    fn ceil(self) -> Self;
    /// Nearest integer, halves away from zero.
    #[must_use]
    fn round(self) -> Self;
    /// Integer part of `self`, rounded toward zero.
    #[must_use]
    fn trunc(self) -> Self;
    /// Fractional part of `self`, with the sign of `self`.
    #[must_use]
    fn fract(self) -> Self;
    /// Absolute value.
    #[must_use]
    fn abs(self) -> Self;
    /// `1.0` with the sign of `self`, `NaN` for `NaN`.
    #[must_use]
    fn signum(self) -> Self;
    /// Magnitude of `self` with the sign of `sign`.
    #[must_use]
    fn copysign(self, sign: Self) -> Self;
    /// `self * a + b`, with one rounding of the product sum on the f32 path (see `aurea-math`).
    #[must_use]
    fn mul_add(self, a: Self, b: Self) -> Self;
    /// Quotient rounded so that the remainder is never negative.
    #[must_use]
    fn div_euclid(self, rhs: Self) -> Self;
    /// Remainder of `self / rhs`, never negative.
    #[must_use]
    fn rem_euclid(self, rhs: Self) -> Self;
    /// `self` raised to the integer power `n`.
    #[must_use]
    fn powi(self, n: i32) -> Self;
    /// `self` raised to the power `n`.
    #[must_use]
    fn powf(self, n: Self) -> Self;
    /// Square root.
    #[must_use]
    fn sqrt(self) -> Self;
    /// `e` raised to `self`.
    #[must_use]
    fn exp(self) -> Self;
    /// `2` raised to `self`.
    #[must_use]
    fn exp2(self) -> Self;
    /// Natural logarithm.
    #[must_use]
    fn ln(self) -> Self;
    /// Logarithm in base `base`.
    #[must_use]
    fn log(self, base: Self) -> Self;
    /// Base-2 logarithm.
    #[must_use]
    fn log2(self) -> Self;
    /// Base-10 logarithm.
    #[must_use]
    fn log10(self) -> Self;
    /// Cube root.
    #[must_use]
    fn cbrt(self) -> Self;
    /// Length of the vector `(self, other)`, without overflow.
    #[must_use]
    fn hypot(self, other: Self) -> Self;
    /// Sine of `self` radians.
    #[must_use]
    fn sin(self) -> Self;
    /// Cosine of `self` radians.
    #[must_use]
    fn cos(self) -> Self;
    /// Tangent of `self` radians.
    #[must_use]
    fn tan(self) -> Self;
    /// Arc sine, in radians.
    #[must_use]
    fn asin(self) -> Self;
    /// Arc cosine, in radians.
    #[must_use]
    fn acos(self) -> Self;
    /// Arc tangent, in radians.
    #[must_use]
    fn atan(self) -> Self;
    /// Angle of the point `(other, self)` from the positive x axis, in radians.
    #[must_use]
    fn atan2(self, other: Self) -> Self;
    /// `(sin(self), cos(self))`, from one argument reduction.
    fn sin_cos(self) -> (Self, Self) {
        (self.sin(), self.cos())
    }
    /// `e^self - 1`, accurate for small `self`.
    #[must_use]
    fn exp_m1(self) -> Self;
    /// `ln(1 + self)`, accurate for small `self`.
    #[must_use]
    fn ln_1p(self) -> Self;
    /// Hyperbolic sine.
    #[must_use]
    fn sinh(self) -> Self;
    /// Hyperbolic cosine.
    #[must_use]
    fn cosh(self) -> Self;
    /// Hyperbolic tangent.
    #[must_use]
    fn tanh(self) -> Self;
    /// Inverse hyperbolic sine.
    #[must_use]
    fn asinh(self) -> Self;
    /// Inverse hyperbolic cosine.
    #[must_use]
    fn acosh(self) -> Self;
    /// Inverse hyperbolic tangent.
    #[must_use]
    fn atanh(self) -> Self;
}

use aurea_math as single;
use aurea_math::double;

macro_rules! impl_core_float {
    ($t:ident, $m:ident) => {
        impl CoreFloat for $t {
            #[inline]
            fn floor(self) -> Self {
                $m::floor(self)
            }
            #[inline]
            fn ceil(self) -> Self {
                $m::ceil(self)
            }
            #[inline]
            fn round(self) -> Self {
                $m::round(self)
            }
            #[inline]
            fn trunc(self) -> Self {
                $m::trunc(self)
            }
            #[inline]
            fn fract(self) -> Self {
                $m::fract(self)
            }
            #[inline]
            fn abs(self) -> Self {
                $m::abs(self)
            }
            #[inline]
            fn signum(self) -> Self {
                $m::signum(self)
            }
            #[inline]
            fn copysign(self, sign: Self) -> Self {
                $m::copysign(self, sign)
            }
            #[inline]
            fn mul_add(self, a: Self, b: Self) -> Self {
                $m::mul_add(self, a, b)
            }
            #[inline]
            fn div_euclid(self, rhs: Self) -> Self {
                $m::div_euclid(self, rhs)
            }
            #[inline]
            fn rem_euclid(self, rhs: Self) -> Self {
                $m::rem_euclid(self, rhs)
            }
            #[inline]
            fn powi(self, n: i32) -> Self {
                $m::powi(self, n)
            }
            #[inline]
            fn powf(self, n: Self) -> Self {
                $m::powf(self, n)
            }
            #[inline]
            fn sqrt(self) -> Self {
                $m::sqrt(self)
            }
            #[inline]
            fn exp(self) -> Self {
                $m::exp(self)
            }
            #[inline]
            fn exp2(self) -> Self {
                $m::exp2(self)
            }
            #[inline]
            fn ln(self) -> Self {
                $m::ln(self)
            }
            #[inline]
            fn log(self, base: Self) -> Self {
                $m::log(self, base)
            }
            #[inline]
            fn log2(self) -> Self {
                $m::log2(self)
            }
            #[inline]
            fn log10(self) -> Self {
                $m::log10(self)
            }
            #[inline]
            fn cbrt(self) -> Self {
                $m::cbrt(self)
            }
            #[inline]
            fn hypot(self, other: Self) -> Self {
                $m::hypot(self, other)
            }
            #[inline]
            fn sin(self) -> Self {
                $m::sin(self)
            }
            #[inline]
            fn cos(self) -> Self {
                $m::cos(self)
            }
            #[inline]
            fn tan(self) -> Self {
                $m::tan(self)
            }
            #[inline]
            fn asin(self) -> Self {
                $m::asin(self)
            }
            #[inline]
            fn acos(self) -> Self {
                $m::acos(self)
            }
            #[inline]
            fn atan(self) -> Self {
                $m::atan(self)
            }
            #[inline]
            fn atan2(self, other: Self) -> Self {
                $m::atan2(self, other)
            }
            #[inline]
            fn sin_cos(self) -> (Self, Self) {
                $m::sin_cos(self)
            }
            #[inline]
            fn exp_m1(self) -> Self {
                $m::exp_m1(self)
            }
            #[inline]
            fn ln_1p(self) -> Self {
                $m::ln_1p(self)
            }
            #[inline]
            fn sinh(self) -> Self {
                $m::sinh(self)
            }
            #[inline]
            fn cosh(self) -> Self {
                $m::cosh(self)
            }
            #[inline]
            fn tanh(self) -> Self {
                $m::tanh(self)
            }
            #[inline]
            fn asinh(self) -> Self {
                $m::asinh(self)
            }
            #[inline]
            fn acosh(self) -> Self {
                $m::acosh(self)
            }
            #[inline]
            fn atanh(self) -> Self {
                $m::atanh(self)
            }
        }
    };
}

impl_core_float!(f32, single);
impl_core_float!(f64, double);
