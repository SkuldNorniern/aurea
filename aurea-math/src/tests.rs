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

struct Lcg(u64);

impl Lcg {
    fn next_u32(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 32) as u32
    }

    fn unit(&mut self) -> f32 {
        self.next_u32() as f32 / u32::MAX as f32
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    fn finite(&mut self) -> f32 {
        loop {
            let v = f32::from_bits(self.next_u32());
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

/// Ulp bounds against `std`, as stated in each public function's doc. The sweeps measured
/// 1 ulp for every transcendental; `hypot` keeps its older two-ulp bound.
const HYPOT_ULP: u64 = 2;
const TRIG_ULP: u64 = 1;
const ATAN_ULP: u64 = 1;
const EXP_ULP: u64 = 1;
const POW_ULP: u64 = 2;

#[test]
fn rounding_matches_std_over_a_dense_sweep() {
    for v in dense_bits().filter(|v| !v.is_nan()).flat_map(|v| [-v, v]) {
        assert_eq!(floor(v).to_bits(), v.floor().to_bits(), "floor({v})");
        assert_eq!(ceil(v).to_bits(), v.ceil().to_bits(), "ceil({v})");
        assert_eq!(round(v).to_bits(), v.round().to_bits(), "round({v})");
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
    let tiny: Vec<f32> = dense_finite().filter(|v| v.abs() <= 1.0).collect();
    assert_within(
        "acos dense",
        ATAN_ULP,
        tiny.iter().map(|&x| (x, acos(x), x.acos())),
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
    assert_eq!(exp(100.0), f32::INFINITY);
    assert_eq!(exp(-200.0), 0.0);
    assert_eq!(exp(0.0), 1.0);
    assert!(exp(f32::NAN).is_nan());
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
}

#[test]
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
}
