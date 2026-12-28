extern crate std;

use super::*;
use std::eprintln;
use std::f32::consts::PI;
use std::vec::Vec;

fn ordered(v: f32) -> i64 {
    let bits = i64::from(v.to_bits());
    if bits & 0x8000_0000 != 0 {
        -(bits & 0x7fff_ffff)
    } else {
        bits
    }
}

fn ulps(a: f32, b: f32) -> u64 {
    if a.is_nan() || b.is_nan() {
        return if a.is_nan() && b.is_nan() {
            0
        } else {
            u64::MAX
        };
    }
    (ordered(a) - ordered(b)).unsigned_abs()
}

fn ordered64(v: f64) -> i128 {
    let bits = i128::from(v.to_bits());
    if bits & (1 << 63) != 0 {
        -(bits & ((1 << 63) - 1))
    } else {
        bits
    }
}

fn ulps64(a: f64, b: f64) -> u64 {
    if a.is_nan() || b.is_nan() {
        return if a.is_nan() && b.is_nan() {
            0
        } else {
            u64::MAX
        };
    }
    u64::try_from((ordered64(a) - ordered64(b)).unsigned_abs()).unwrap_or(u64::MAX)
}

struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    fn unit(&mut self) -> f32 {
        self.next_u32() as f32 / u32::MAX as f32
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    fn range64(&mut self, lo: f64, hi: f64) -> f64 {
        let u = (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
        lo + (hi - lo) * u
    }

    fn finite(&mut self) -> f32 {
        loop {
            let v = f32::from_bits(self.next_u32());
            if v.is_finite() {
                return v;
            }
        }
    }

    fn finite64(&mut self) -> f64 {
        loop {
            let v = f64::from_bits(self.next_u64());
            if v.is_finite() {
                return v;
            }
        }
    }
}

/// Every 40 009th bit pattern: about 107k values per sign, covering all exponents.
fn dense_bits() -> impl Iterator<Item = f32> {
    (0..u32::MAX).step_by(40_009).map(f32::from_bits)
}

fn dense_finite() -> impl Iterator<Item = f32> {
    dense_bits().filter(|v| v.is_finite())
}

/// About a million bit patterns per sign, covering all exponents.
fn dense_bits64() -> impl Iterator<Item = f64> {
    (0..u64::MAX).step_by(1 << 44).map(f64::from_bits)
}

fn dense_finite64() -> impl Iterator<Item = f64> {
    dense_bits64().filter(|v| v.is_finite())
}

/// Largest ulp error over the points, with the input that produced it. Prints the result so a run
/// with `--nocapture` shows the measured accuracy.
fn worst(name: &str, points: impl Iterator<Item = (f32, f32, f32)>) -> (u64, f32) {
    let mut max = (0, 0.0);
    for (input, got, want) in points {
        let d = ulps(got, want);
        if d > max.0 {
            max = (d, input);
        }
    }
    eprintln!("{name}: max {} ulp at {}", max.0, max.1);
    max
}

fn assert_within(name: &str, bound: u64, points: impl Iterator<Item = (f32, f32, f32)>) {
    let (d, at) = worst(name, points);
    assert!(d <= bound, "{name} worst {d} ulp at {at}, bound {bound}");
}

fn worst64(name: &str, points: impl Iterator<Item = (f64, f64, f64)>) -> (u64, f64) {
    let mut max = (0, 0.0);
    for (input, got, want) in points {
        let d = ulps64(got, want);
        if d > max.0 {
            max = (d, input);
        }
    }
    eprintln!("{name}: max {} ulp at {}", max.0, max.1);
    max
}

fn assert_within64(name: &str, bound: u64, points: impl Iterator<Item = (f64, f64, f64)>) {
    let (d, at) = worst64(name, points);
    assert!(d <= bound, "{name} worst {d} ulp at {at}, bound {bound}");
}

/// Ulp bounds against `std`, as stated in each public function's doc. `f32` bounds are the
/// measured sweeps; `f64` bounds are for the `f64` kernels in `double`.
const HYPOT_ULP: u64 = 2;
const TRIG_ULP: u64 = 1;
const ATAN_ULP: u64 = 1;
const EXP_ULP: u64 = 1;
const POW_ULP: u64 = 2;
const HYP_ULP: u64 = 1;
const LOG_ULP: u64 = 1;

#[test]
fn remainders_match_std_bit_for_bit() {
    use crate::rem::{rem32, rem64};
    let ys = [
        1.0f32,
        -3.0,
        0.1,
        7.5e-39,
        1e-45,
        3.4e38,
        f32::MIN_POSITIVE,
        2.5,
    ];
    for x in dense_bits().flat_map(|v| [-v, v]) {
        for y in ys {
            let (got, want) = (rem32(x, y), x % y);
            assert!(
                got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()),
                "{x} % {y}: {got} want {want}"
            );
        }
    }
    let ys = [
        1.0f64,
        -3.0,
        0.1,
        1e-310,
        5e-324,
        1.7e308,
        f64::MIN_POSITIVE,
        2.5,
    ];
    for x in dense_bits64().flat_map(|v| [-v, v]) {
        for y in ys {
            let (got, want) = (rem64(x, y), x % y);
            assert!(
                got.to_bits() == want.to_bits() || (got.is_nan() && want.is_nan()),
                "{x} % {y}: {got} want {want}"
            );
        }
    }
    for (x, y) in [
        (1.0f32, 0.0),
        (f32::INFINITY, 1.0),
        (f32::NAN, 1.0),
        (1.0, f32::NAN),
    ] {
        assert!(rem32(x, y).is_nan());
    }
    assert_eq!(rem32(5.0, f32::INFINITY), 5.0);
}

#[test]
fn rounding_matches_std_over_a_dense_sweep() {
    for v in dense_bits().filter(|v| !v.is_nan()).flat_map(|v| [-v, v]) {
        assert_eq!(floor(v).to_bits(), v.floor().to_bits(), "floor({v})");
        assert_eq!(ceil(v).to_bits(), v.ceil().to_bits(), "ceil({v})");
        assert_eq!(round(v).to_bits(), v.round().to_bits(), "round({v})");
        assert_eq!(trunc(v).to_bits(), v.trunc().to_bits(), "trunc({v})");
        assert_eq!(fract(v).to_bits(), v.fract().to_bits(), "fract({v})");
    }
}

#[test]
fn rounding_preserves_signed_zero_infinity_and_nan() {
    for v in [0.0f32, -0.0, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(floor(v).to_bits(), v.to_bits());
        assert_eq!(ceil(v).to_bits(), v.to_bits());
        assert_eq!(round(v).to_bits(), v.to_bits());
    }
    assert_eq!(ceil(-0.5).to_bits(), (-0.0f32).to_bits());
    assert_eq!(round(-0.4).to_bits(), (-0.0f32).to_bits());
    assert_eq!(round(-0.5), -1.0);
    assert_eq!(round(2.5), 3.0);
    assert!(floor(f32::NAN).is_nan() && ceil(f32::NAN).is_nan() && round(f32::NAN).is_nan());
}

#[test]
#[allow(clippy::cognitive_complexity)] // a flat list of checks
fn sign_operations_match_std() {
    for v in dense_bits().flat_map(|v| [-v, v]) {
        assert_eq!(abs(v).to_bits(), v.abs().to_bits(), "abs({v})");
        assert_eq!(copysign(1.5, v).to_bits(), 1.5f32.copysign(v).to_bits());
        if !v.is_nan() {
            assert_eq!(signum(v).to_bits(), v.signum().to_bits(), "signum({v})");
        }
    }
    assert!(signum(f32::NAN).is_nan());
    assert_eq!(div_euclid(7.0, 4.0), 1.0);
    assert_eq!(div_euclid(-7.0, 4.0), -2.0);
    assert_eq!(rem_euclid(-7.0, 4.0), 1.0);
    assert_eq!(mul_add(2.0, 3.0, 1.0), 7.0);
    assert_eq!(powi(3.0, 4), 81.0);
    assert_eq!(powi(2.0, -2), 0.25);
}

#[test]
fn sqrt_is_correctly_rounded_on_every_path() {
    for v in dense_bits().chain([1e-45, 3.4e38, f32::MIN_POSITIVE]) {
        let want = v.sqrt();
        for got in [sqrt(v), sqrt_soft(v)] {
            if want.is_nan() {
                assert!(got.is_nan(), "sqrt({v})");
            } else {
                assert_eq!(got.to_bits(), want.to_bits(), "sqrt({v})");
            }
        }
    }
    assert_eq!(sqrt(-0.0).to_bits(), (-0.0f32).to_bits());
    assert!(sqrt(-1.0).is_nan() && sqrt_soft(-1.0).is_nan());
}

#[test]
fn hypot_stays_within_bound_for_any_operands() {
    let mut rng = Lcg(7);
    let pairs: Vec<(f32, f32)> = (0..200_000).map(|_| (rng.finite(), rng.finite())).collect();
    assert_within(
        "hypot",
        HYPOT_ULP,
        pairs.iter().map(|&(a, b)| (a, hypot(a, b), a.hypot(b))),
    );
    let dense: Vec<f32> = dense_finite().collect();
    assert_within(
        "hypot dense",
        HYPOT_ULP,
        dense.iter().map(|&a| (a, hypot(a, 0.75), a.hypot(0.75))),
    );
    assert_eq!(hypot(3e38, 3e38), f32::INFINITY);
    assert_eq!(hypot(3e-38, 4e-38), 5e-38);
    assert_eq!(hypot(f32::INFINITY, f32::NAN), f32::INFINITY);
    assert!(hypot(f32::NAN, 1.0).is_nan());
}

#[test]
fn trig_stays_within_bound_over_every_finite_input() {
    let xs: Vec<f32> = dense_finite().collect();
    assert_within("sin", TRIG_ULP, xs.iter().map(|&x| (x, sin(x), x.sin())));
    assert_within("cos", TRIG_ULP, xs.iter().map(|&x| (x, cos(x), x.cos())));
    assert_within("tan", TRIG_ULP, xs.iter().map(|&x| (x, tan(x), x.tan())));
    assert_within(
        "sin_cos.0",
        TRIG_ULP,
        xs.iter().map(|&x| (x, sin_cos(x).0, x.sin())),
    );
    assert_within(
        "sin_cos.1",
        TRIG_ULP,
        xs.iter().map(|&x| (x, sin_cos(x).1, x.cos())),
    );
}

#[test]
fn trig_stays_within_bound_for_random_arguments() {
    let mut rng = Lcg(11);
    let near: Vec<f32> = (0..300_000).map(|_| rng.range(-1e5, 1e5)).collect();
    assert_within(
        "sin near",
        TRIG_ULP,
        near.iter().map(|&x| (x, sin(x), x.sin())),
    );
    assert_within(
        "cos near",
        TRIG_ULP,
        near.iter().map(|&x| (x, cos(x), x.cos())),
    );
    assert_within(
        "tan near",
        TRIG_ULP,
        near.iter().map(|&x| (x, tan(x), x.tan())),
    );
    let far: Vec<f32> = (0..300_000).map(|_| rng.finite()).collect();
    assert_within(
        "sin far",
        TRIG_ULP,
        far.iter().map(|&x| (x, sin(x), x.sin())),
    );
    assert_within(
        "cos far",
        TRIG_ULP,
        far.iter().map(|&x| (x, cos(x), x.cos())),
    );
}

#[test]
fn trig_handles_zero_infinity_and_nan() {
    assert_eq!(sin(0.0).to_bits(), 0.0f32.to_bits());
    assert_eq!(sin(-0.0).to_bits(), (-0.0f32).to_bits());
    assert_eq!(tan(-0.0).to_bits(), (-0.0f32).to_bits());
    assert_eq!(cos(0.0), 1.0);
    assert!(sin(f32::INFINITY).is_nan() && cos(f32::NEG_INFINITY).is_nan());
    assert!(tan(f32::NAN).is_nan());
    assert!((sin(PI) - 0.0).abs() < 1e-7);
    assert_eq!(sin_cos(0.0), (0.0, 1.0));
}

#[test]
fn atan2_and_acos_stay_within_bound() {
    let mut rng = Lcg(13);
    let pairs: Vec<(f32, f32)> = (0..200_000)
        .map(|_| (rng.range(-1e3, 1e3), rng.range(-1e3, 1e3)))
        .collect();
    assert_within(
        "atan2",
        ATAN_ULP,
        pairs.iter().map(|&(y, x)| (y, atan2(y, x), y.atan2(x))),
    );
    let wild: Vec<(f32, f32)> = (0..200_000).map(|_| (rng.finite(), rng.finite())).collect();
    assert_within(
        "atan2 wide",
        ATAN_ULP,
        wild.iter().map(|&(y, x)| (y, atan2(y, x), y.atan2(x))),
    );
    let xs: Vec<f32> = (0..200_000).map(|_| rng.range(-1.0, 1.0)).collect();
    assert_within("acos", ATAN_ULP, xs.iter().map(|&x| (x, acos(x), x.acos())));
    assert_within("asin", ATAN_ULP, xs.iter().map(|&x| (x, asin(x), x.asin())));
    assert_within("atan", ATAN_ULP, xs.iter().map(|&x| (x, atan(x), x.atan())));
    let tiny: Vec<f32> = dense_finite().filter(|v| v.abs() <= 1.0).collect();
    assert_within(
        "acos dense",
        ATAN_ULP,
        tiny.iter().map(|&x| (x, acos(x), x.acos())),
    );
    assert_within(
        "asin dense",
        ATAN_ULP,
        tiny.iter().map(|&x| (x, asin(x), x.asin())),
    );
}

#[test]
fn atan2_and_acos_handle_edge_cases() {
    let inf = f32::INFINITY;
    let cases = [
        (0.0, 1.0),
        (-0.0, 1.0),
        (0.0, -1.0),
        (-0.0, -1.0),
        (1.0, 0.0),
        (-1.0, 0.0),
        (1.0, -0.0),
        (-1.0, -0.0),
        (inf, inf),
        (-inf, inf),
        (inf, -inf),
        (-inf, -inf),
        (inf, 1.0),
        (-inf, 1.0),
        (inf, -1.0),
        (1.0, inf),
        (1.0, -inf),
        (-1.0, -inf),
        (0.0, 0.0),
        (-0.0, -0.0),
        (f32::MIN_POSITIVE, f32::MAX),
        (f32::MAX, f32::MIN_POSITIVE),
        (1e-45, -1e-45),
    ];
    for (y, x) in cases {
        let (got, want) = (atan2(y, x), y.atan2(x));
        assert!(
            ulps(got, want) <= ATAN_ULP,
            "atan2({y}, {x}) = {got}, want {want}"
        );
    }
    assert!(atan2(f32::NAN, 1.0).is_nan());
    assert_eq!(acos(1.0), 0.0);
    assert_eq!(acos(-1.0), PI);
    assert!((acos(0.0) - PI / 2.0).abs() < 1e-7);
    assert!(acos(1.5).is_nan() && acos(-1.5).is_nan() && acos(f32::NAN).is_nan());
    assert!(asin(1.5).is_nan() && asin(f32::NAN).is_nan());
    assert_eq!(atan(f32::INFINITY), PI / 2.0);
}

#[test]
fn exp_stays_within_bound_and_saturates() {
    let mut rng = Lcg(17);
    let xs: Vec<f32> = (0..300_000).map(|_| rng.range(-104.0, 89.0)).collect();
    assert_within("exp", EXP_ULP, xs.iter().map(|&x| (x, exp(x), x.exp())));
    let dense: Vec<f32> = dense_finite()
        .filter(|v| (-104.0..=89.0).contains(v))
        .collect();
    assert_within(
        "exp dense",
        EXP_ULP,
        dense.iter().map(|&x| (x, exp(x), x.exp())),
    );
    assert_within("exp2", EXP_ULP, xs.iter().map(|&x| (x, exp2(x), x.exp2())));
    assert_within("exp_m1", 2, xs.iter().map(|&x| (x, exp_m1(x), x.exp_m1())));
    assert_eq!(exp(100.0), f32::INFINITY);
    assert_eq!(exp(-200.0), 0.0);
    assert_eq!(exp(0.0), 1.0);
    assert!(exp(f32::NAN).is_nan());
}

#[test]
fn logarithms_stay_within_bound() {
    let mut rng = Lcg(29);
    let xs: Vec<f32> = (0..300_000)
        .map(|_| rng.range(1e-30, 1e30))
        .chain(dense_finite().filter(|v| *v > 0.0))
        .collect();
    assert_within("ln", LOG_ULP, xs.iter().map(|&x| (x, ln(x), x.ln())));
    assert_within("log2", LOG_ULP, xs.iter().map(|&x| (x, log2(x), x.log2())));
    assert_within(
        "log10",
        LOG_ULP,
        xs.iter().map(|&x| (x, log10(x), x.log10())),
    );
    assert_within(
        "log base 3",
        LOG_ULP * 2,
        xs.iter().map(|&x| (x, log(x, 3.0), x.log(3.0))),
    );
    let small: Vec<f32> = (0..200_000).map(|_| rng.range(-0.5, 2.0)).collect();
    assert_within(
        "ln_1p",
        LOG_ULP,
        small.iter().map(|&x| (x, ln_1p(x), x.ln_1p())),
    );
    assert_within("cbrt", 2, xs.iter().map(|&x| (x, cbrt(x), x.cbrt())));
    assert!(ln(-1.0).is_nan() && ln_1p(-2.0).is_nan());
    assert_eq!(ln(0.0), f32::NEG_INFINITY);
    assert_eq!(log2(8.0), 3.0);
    assert_eq!(log10(1000.0), 3.0);
    assert_eq!(cbrt(-27.0), -3.0);
}

#[test]
fn hyperbolic_functions_stay_within_bound() {
    let mut rng = Lcg(31);
    let xs: Vec<f32> = (0..300_000).map(|_| rng.range(-20.0, 20.0)).collect();
    // against f64 rounded to f32: the C library's f32 ones are off by 2 ulp on older glibc
    let wide = |f: fn(f64) -> f64| move |x: f32| narrow(f(f64::from(x)));
    let (sinh64, cosh64, tanh64) = (wide(f64::sinh), wide(f64::cosh), wide(f64::tanh));
    assert_within("sinh", HYP_ULP, xs.iter().map(|&x| (x, sinh(x), sinh64(x))));
    assert_within("cosh", HYP_ULP, xs.iter().map(|&x| (x, cosh(x), cosh64(x))));
    assert_within("tanh", HYP_ULP, xs.iter().map(|&x| (x, tanh(x), tanh64(x))));
    assert_within("asinh", 2, xs.iter().map(|&x| (x, asinh(x), x.asinh())));
    let up: Vec<f32> = xs.iter().map(|x| x.abs() + 1.0).collect();
    assert_within("acosh", 2, up.iter().map(|&x| (x, acosh(x), x.acosh())));
    let unit: Vec<f32> = xs
        .iter()
        .map(|x| x / 20.0)
        .filter(|x| x.abs() < 0.99)
        .collect();
    assert_within(
        "atanh",
        HYP_ULP,
        unit.iter()
            .map(|&x| (x, atanh(x), narrow(f64::from(x).atanh()))),
    );
    assert!(acosh(0.5).is_nan() && atanh(1.5).is_nan());
    // near 1, where std's f32 atanh is off by up to 24 ulp
    let near = -0.9999973f32;
    assert_eq!(atanh(near), narrow(f64::from(near).atanh()));
    assert_eq!(atanh(1.0), f32::INFINITY);
    assert_eq!(sinh(0.0).to_bits(), 0.0f32.to_bits());
    assert_eq!(tanh(100.0), 1.0);
}

#[test]
fn powf_stays_within_bound_on_the_transfer_domain() {
    let mut rng = Lcg(19);
    let xs: Vec<f32> = (0..300_000).map(|_| rng.range(0.0, 4.0)).collect();
    for y in [2.4f32, 1.0 / 2.4, 3.0, 0.5] {
        assert_within(
            "powf",
            POW_ULP,
            xs.iter().map(|&x| (x, powf(x, y), x.powf(y))),
        );
    }
}

#[test]
fn powf_stays_within_bound_for_general_operands() {
    let mut rng = Lcg(23);
    let pairs: Vec<(f32, f32)> = (0..200_000)
        .map(|_| (rng.range(1e-3, 1e3), rng.range(-12.0, 12.0)))
        .collect();
    assert_within(
        "powf general",
        POW_ULP,
        pairs.iter().map(|&(x, y)| (x, powf(x, y), x.powf(y))),
    );
    let signed: Vec<(f32, f32)> = (0..50_000)
        .map(|_| (rng.range(-50.0, 50.0), (rng.range(-20.0, 20.0)).round()))
        .collect();
    assert_within(
        "powf integer",
        POW_ULP,
        signed.iter().map(|&(x, y)| (x, powf(x, y), x.powf(y))),
    );
    let powi_in: Vec<f32> = (0..100_000).map(|_| rng.range(0.5, 2.0)).collect();
    for n in [-7i32, -2, 3, 5, 12] {
        assert_within(
            "powi",
            POW_ULP,
            // std's f32 powi multiplies in f32 and differs by platform; f64 is the reference
            powi_in
                .iter()
                .map(|&x| (x, powi(x, n), narrow(f64::from(x).powi(n)))),
        );
    }
}

#[test]
#[allow(clippy::cognitive_complexity)] // a flat list of checks
fn powf_covers_special_operands() {
    assert_eq!(powf(0.0, 2.4), 0.0);
    assert_eq!(powf(0.0, -1.0), f32::INFINITY);
    assert_eq!(powf(f32::INFINITY, 2.0), f32::INFINITY);
    assert_eq!(powf(-2.0, 3.0), -8.0);
    assert_eq!(powf(-2.0, 2.0), 4.0);
    assert!(powf(-2.0, 2.5).is_nan());
    assert_eq!(powf(5.0, 0.0), 1.0);
    assert_eq!(powf(1.0, f32::NAN), 1.0);
    assert!(powf(f32::NAN, 2.0).is_nan());
    // Huge exponents are even integers, so a negative base gives a positive result.
    assert_eq!(powf(-1.0, 1e20), 1.0);
    assert_eq!(powf(-1.0, 3e38), 1.0);
    assert_eq!(powf(-0.5, 1e20), 0.0);
}

#[test]
#[allow(clippy::cognitive_complexity)] // a flat list of checks
fn f64_rounding_matches_std_over_a_dense_sweep() {
    for v in dense_bits64().filter(|v| !v.is_nan()).flat_map(|v| [-v, v]) {
        assert_eq!(
            double::floor(v).to_bits(),
            v.floor().to_bits(),
            "floor({v})"
        );
        assert_eq!(double::ceil(v).to_bits(), v.ceil().to_bits(), "ceil({v})");
        assert_eq!(
            double::round(v).to_bits(),
            v.round().to_bits(),
            "round({v})"
        );
        assert_eq!(
            double::trunc(v).to_bits(),
            v.trunc().to_bits(),
            "trunc({v})"
        );
        assert_eq!(
            double::fract(v).to_bits(),
            v.fract().to_bits(),
            "fract({v})"
        );
        assert_eq!(double::abs(v).to_bits(), v.abs().to_bits(), "abs({v})");
    }
    assert_eq!(double::round(-0.5), -1.0);
    assert_eq!(double::round(2.5), 3.0);
    assert_eq!(double::ceil(-0.5).to_bits(), (-0.0f64).to_bits());
    assert_eq!(double::round(-0.4).to_bits(), (-0.0f64).to_bits());
    assert!(double::floor(f64::NAN).is_nan());
}

#[test]
fn f64_sqrt_is_correctly_rounded_on_every_path() {
    for v in dense_bits64().chain([5e-324, 1e-310, f64::MIN_POSITIVE, 1.7e308]) {
        let want = v.sqrt();
        for got in [double::sqrt(v), sqrt64_soft(v)] {
            if want.is_nan() {
                assert!(got.is_nan(), "sqrt({v})");
            } else {
                assert_eq!(got.to_bits(), want.to_bits(), "sqrt({v})");
            }
        }
    }
    assert!(double::sqrt(-1.0).is_nan() && sqrt64_soft(-1.0).is_nan());
}

#[test]
fn f64_hypot_stays_within_bound() {
    let mut rng = Lcg(37);
    let pairs: Vec<(f64, f64)> = (0..200_000)
        .map(|_| (rng.finite64(), rng.finite64()))
        .collect();
    assert_within64(
        "f64 hypot",
        HYPOT_ULP,
        pairs
            .iter()
            .map(|&(a, b)| (a, double::hypot(a, b), a.hypot(b))),
    );
    assert_eq!(double::hypot(f64::INFINITY, f64::NAN), f64::INFINITY);
    assert_eq!(double::hypot(3.0, 4.0), 5.0);
}

#[test]
fn f64_trig_stays_within_bound() {
    let mut rng = Lcg(41);
    let near: Vec<f64> = (0..200_000).map(|_| rng.range64(-1e5, 1e5)).collect();
    let far: Vec<f64> = (0..200_000).map(|_| rng.finite64()).collect();
    let dense: Vec<f64> = dense_finite64().collect();
    for set in [&near, &far, &dense] {
        assert_within64(
            "f64 sin",
            TRIG64_ULP,
            set.iter().map(|&x| (x, double::sin(x), x.sin())),
        );
        assert_within64(
            "f64 cos",
            TRIG64_ULP,
            set.iter().map(|&x| (x, double::cos(x), x.cos())),
        );
        assert_within64(
            "f64 tan",
            TRIG64_ULP,
            set.iter().map(|&x| (x, double::tan(x), x.tan())),
        );
    }
    assert!(double::sin(f64::INFINITY).is_nan());
    assert_eq!(double::sin(0.0).to_bits(), 0.0f64.to_bits());
}

#[test]
fn f64_inverse_trig_stays_within_bound() {
    let mut rng = Lcg(43);
    let pairs: Vec<(f64, f64)> = (0..200_000)
        .map(|_| (rng.range64(-1e3, 1e3), rng.range64(-1e3, 1e3)))
        .collect();
    assert_within64(
        "f64 atan2",
        ATAN64_ULP,
        pairs
            .iter()
            .map(|&(y, x)| (y, double::atan2(y, x), y.atan2(x))),
    );
    let unit: Vec<f64> = (0..200_000).map(|_| rng.range64(-1.0, 1.0)).collect();
    assert_within64(
        "f64 asin",
        ATAN64_ULP,
        unit.iter().map(|&x| (x, double::asin(x), x.asin())),
    );
    assert_within64(
        "f64 acos",
        ATAN64_ULP,
        unit.iter().map(|&x| (x, double::acos(x), x.acos())),
    );
    assert_within64(
        "f64 atan",
        ATAN64_ULP,
        unit.iter().map(|&x| (x, double::atan(x), x.atan())),
    );
}

#[test]
fn f64_exp_and_logs_stay_within_bound() {
    let mut rng = Lcg(47);
    let xs: Vec<f64> = (0..200_000).map(|_| rng.range64(-700.0, 700.0)).collect();
    assert_within64(
        "f64 exp",
        EXP64_ULP,
        xs.iter().map(|&x| (x, double::exp(x), x.exp())),
    );
    assert_within64(
        "f64 exp2",
        EXP64_ULP,
        xs.iter().map(|&x| (x, double::exp2(x), x.exp2())),
    );
    let small: Vec<f64> = (0..200_000).map(|_| rng.range64(-1.0, 1.0)).collect();
    assert_within64(
        "f64 exp_m1",
        EXP64_ULP,
        small.iter().map(|&x| (x, double::exp_m1(x), x.exp_m1())),
    );
    let pos: Vec<f64> = dense_finite64().filter(|v| *v > 0.0).collect();
    assert_within64(
        "f64 ln",
        EXP64_ULP,
        pos.iter().map(|&x| (x, double::ln(x), x.ln())),
    );
    assert_within64(
        "f64 log2",
        EXP64_ULP,
        pos.iter().map(|&x| (x, double::log2(x), x.log2())),
    );
    assert_within64(
        "f64 log10",
        EXP64_ULP,
        pos.iter().map(|&x| (x, double::log10(x), x.log10())),
    );
    assert_within64(
        "f64 ln_1p",
        EXP64_ULP,
        small.iter().map(|&x| (x, double::ln_1p(x), x.ln_1p())),
    );
    assert_within64(
        "f64 cbrt",
        EXP64_ULP,
        pos.iter().map(|&x| (x, double::cbrt(x), x.cbrt())),
    );
    let bases: Vec<f64> = (0..200_000).map(|_| rng.range64(1e-3, 1e3)).collect();
    let exps: Vec<f64> = (0..200_000).map(|_| rng.range64(-12.0, 12.0)).collect();
    let logs: Vec<f64> = pos.iter().map(|&x| x * 0.75 + 0.1).collect();
    assert_within64(
        "f64 log base 3",
        EXP64_ULP * 2,
        logs.iter().map(|&x| (x, double::log(x, 3.0), x.log(3.0))),
    );
    assert_within64(
        "f64 powf",
        POW64_ULP,
        bases
            .iter()
            .zip(&exps)
            .map(|(&x, &y)| (x, double::powf(x, y), x.powf(y))),
    );
    assert_eq!(double::exp(1000.0), f64::INFINITY);
    assert_eq!(double::exp(-1000.0), 0.0);
    assert!(double::ln(-1.0).is_nan());
    assert_eq!(double::ln(0.0), f64::NEG_INFINITY);
    assert_eq!(double::powf(-1.0, f64::INFINITY), 1.0);
}

#[test]
fn f64_hyperbolic_stays_within_bound() {
    let mut rng = Lcg(53);
    let xs: Vec<f64> = (0..200_000).map(|_| rng.range64(-30.0, 30.0)).collect();
    assert_within64(
        "f64 sinh",
        EXP64_ULP,
        xs.iter().map(|&x| (x, double::sinh(x), x.sinh())),
    );
    assert_within64(
        "f64 cosh",
        EXP64_ULP,
        xs.iter().map(|&x| (x, double::cosh(x), x.cosh())),
    );
    assert_within64(
        "f64 tanh",
        EXP64_ULP,
        xs.iter().map(|&x| (x, double::tanh(x), x.tanh())),
    );
    assert_within64(
        "f64 asinh",
        EXP64_ULP,
        xs.iter().map(|&x| (x, double::asinh(x), x.asinh())),
    );
    let up: Vec<f64> = xs.iter().map(|x| x.abs() + 1.0).collect();
    assert_within64(
        "f64 acosh",
        EXP64_ULP,
        up.iter().map(|&x| (x, double::acosh(x), x.acosh())),
    );
    let unit: Vec<f64> = xs
        .iter()
        .map(|x| x / 30.0)
        .filter(|x| x.abs() < 0.99)
        .collect();
    assert_within64(
        "f64 atanh",
        ATANH64_ULP,
        unit.iter().map(|&x| (x, double::atanh(x), x.atanh())),
    );
}

#[test]
fn f64_powi_and_euclid_match_std() {
    let mut rng = Lcg(59);
    let xs: Vec<f64> = (0..100_000).map(|_| rng.range64(0.5, 2.0)).collect();
    for n in [-7i32, -2, 3, 5, 12, 64] {
        assert_within64(
            "f64 powi",
            POWI64_ULP,
            xs.iter().map(|&x| (x, double::powi(x, n), x.powi(n))),
        );
    }
    assert_eq!(double::div_euclid(-7.0, 4.0), -2.0);
    assert_eq!(double::rem_euclid(-7.0, 4.0), 1.0);
    assert_eq!(double::mul_add(2.0, 3.0, 1.0), 7.0);
    assert_eq!(double::copysign(1.0, -0.0), -1.0);
    assert!(double::signum(f64::NAN).is_nan());
}

/// Ulp bounds for the `f64` kernels, measured on the sweeps above.
const TRIG64_ULP: u64 = 4;
const EXP64_ULP: u64 = 4;
const POW64_ULP: u64 = 2;
const ATAN64_ULP: u64 = 3;
const POWI64_ULP: u64 = 64;
const ATANH64_ULP: u64 = 32;

/// Zeros, infinities, `NaN`, whole numbers and the ends of the range.
const EDGES: [f64; 17] = [
    0.0,
    -0.0,
    1.0,
    -1.0,
    2.0,
    -2.0,
    3.0,
    -3.0,
    0.5,
    -0.5,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NAN,
    f64::MIN_POSITIVE,
    5e-324,
    f64::MAX,
    f64::MIN,
];

/// Infinities, `NaN` and signed zeros as in `std`, all else within 4 ulp.
fn assert_like_std(name: &str, at: (f64, f64), got: f64, want: f64) {
    let same = if want.is_nan() {
        got.is_nan()
    } else if want == 0.0 || want.is_infinite() {
        got.to_bits() == want.to_bits()
    } else {
        ulps64(got, want) <= 4
    };
    assert!(same, "{name} at {at:?}: {got}, std {want}");
}

#[test]
fn f64_functions_match_std_at_the_edges() {
    type Pair = (&'static str, fn(f64) -> f64, fn(f64) -> f64);
    let one: [Pair; 24] = [
        ("trunc", double::trunc, f64::trunc),
        ("floor", double::floor, f64::floor),
        ("ceil", double::ceil, f64::ceil),
        ("round", double::round, f64::round),
        ("exp", double::exp, f64::exp),
        ("exp2", double::exp2, f64::exp2),
        ("exp_m1", double::exp_m1, f64::exp_m1),
        ("ln", double::ln, f64::ln),
        ("ln_1p", double::ln_1p, f64::ln_1p),
        ("log2", double::log2, f64::log2),
        ("log10", double::log10, f64::log10),
        ("cbrt", double::cbrt, f64::cbrt),
        ("sin", double::sin, f64::sin),
        ("cos", double::cos, f64::cos),
        ("tan", double::tan, f64::tan),
        ("asin", double::asin, f64::asin),
        ("acos", double::acos, f64::acos),
        ("atan", double::atan, f64::atan),
        ("sinh", double::sinh, f64::sinh),
        ("cosh", double::cosh, f64::cosh),
        ("tanh", double::tanh, f64::tanh),
        ("asinh", double::asinh, f64::asinh),
        ("acosh", double::acosh, f64::acosh),
        ("atanh", double::atanh, f64::atanh),
    ];
    for x in EDGES {
        for (name, ours, std) in one {
            assert_like_std(name, (x, 0.0), ours(x), std(x));
        }
        for y in EDGES {
            assert_like_std("powf", (x, y), double::powf(x, y), x.powf(y));
            assert_like_std("atan2", (x, y), double::atan2(x, y), x.atan2(y));
        }
    }
}

#[test]
fn f32_pow_and_atan2_match_std_at_the_edges() {
    for (x, y) in EDGES
        .iter()
        .flat_map(|&x| EDGES.map(|y| (narrow(x), narrow(y))))
    {
        let at = (f64::from(x), f64::from(y));
        assert_like_std(
            "powf",
            at,
            powf(x, y).into(),
            narrow(at.0.powf(at.1)).into(),
        );
        assert_like_std(
            "atan2",
            at,
            atan2(x, y).into(),
            narrow(at.0.atan2(at.1)).into(),
        );
    }
}
