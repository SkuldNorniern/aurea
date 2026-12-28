//! Per-call cost of each `mantissa` function next to the matching `std` call. Inputs are fixed
//! pseudo-random sets, and every result is fed to `black_box`. Each family prints an `f32` row
//! set, then the same functions on `f64` from `mantissa::double`.

#![allow(clippy::absolute_paths)] // the bench sets `mantissa::*` against `f32::*` in one table

use std::hint::black_box;
use std::time::Instant;

use mantissa as m;
use mantissa::double as d;

const SAMPLES: usize = 4096;
const ROUNDS: u32 = 2000;

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
}

fn values(seed: u64, lo: f64, hi: f64) -> Vec<f64> {
    let mut rng = Lcg(seed);
    (0..SAMPLES).map(|_| rng.range(lo, hi)).collect()
}

fn pairs(seed: u64, a: (f64, f64), b: (f64, f64)) -> Vec<(f64, f64)> {
    let mut rng = Lcg(seed);
    (0..SAMPLES)
        .map(|_| (rng.range(a.0, a.1), rng.range(b.0, b.1)))
        .collect()
}

fn ns_per_call<T: Copy>(inputs: &[T], mut f: impl FnMut(T) -> u64) -> f64 {
    let start = Instant::now();
    let mut acc = 0u64;
    for _ in 0..ROUNDS {
        for &x in inputs {
            acc = acc.wrapping_add(f(black_box(x)));
        }
    }
    black_box(acc);
    start.elapsed().as_secs_f64() * 1e9 / (f64::from(ROUNDS) * SAMPLES as f64)
}

fn report(name: &str, ours: f64, std_ns: f64) {
    println!(
        "{name:<14} aurea {ours:7.2} ns  std {std_ns:7.2} ns  x{:.2}",
        std_ns / ours
    );
}

/// One-argument `f32` function against `std`. The inputs are the `f64` sets narrowed once.
#[allow(clippy::cast_possible_truncation)]
fn to32(xs: &[f64]) -> Vec<f32> {
    xs.iter().map(|&x| x as f32).collect()
}

#[allow(clippy::cast_possible_truncation)]
fn to32_pairs(ps: &[(f64, f64)]) -> Vec<(f32, f32)> {
    ps.iter().map(|&(x, y)| (x as f32, y as f32)).collect()
}

fn unary32(name: &str, xs: &[f64], ours: impl Fn(f32) -> f32, std_fn: impl Fn(f32) -> f32) {
    let xs = to32(xs);
    let a = ns_per_call(&xs, |x| u64::from(ours(x).to_bits()));
    let s = ns_per_call(&xs, |x| u64::from(std_fn(x).to_bits()));
    report(name, a, s);
}

fn binary32(
    name: &str,
    ps: &[(f64, f64)],
    ours: impl Fn(f32, f32) -> f32,
    std_fn: impl Fn(f32, f32) -> f32,
) {
    let ps = to32_pairs(ps);
    let a = ns_per_call(&ps, |(x, y)| u64::from(ours(x, y).to_bits()));
    let s = ns_per_call(&ps, |(x, y)| u64::from(std_fn(x, y).to_bits()));
    report(name, a, s);
}

fn unary64(name: &str, xs: &[f64], ours: impl Fn(f64) -> f64, std_fn: impl Fn(f64) -> f64) {
    let a = ns_per_call(xs, |x| ours(x).to_bits());
    let s = ns_per_call(xs, |x| std_fn(x).to_bits());
    report(name, a, s);
}

fn binary64(
    name: &str,
    ps: &[(f64, f64)],
    ours: impl Fn(f64, f64) -> f64,
    std_fn: impl Fn(f64, f64) -> f64,
) {
    let a = ns_per_call(ps, |(x, y)| ours(x, y).to_bits());
    let s = ns_per_call(ps, |(x, y)| std_fn(x, y).to_bits());
    report(name, a, s);
}

/// One `f32` function over a whole slice, where the loop can vectorize.
fn slice32(name: &str, xs: &[f64], ours: impl Fn(f32) -> f32, std_fn: impl Fn(f32) -> f32) {
    let xs = to32(xs);
    let mut out = vec![0.0f32; SAMPLES];
    let mut time = |f: &dyn Fn(&mut [f32])| {
        let start = Instant::now();
        for _ in 0..ROUNDS {
            f(black_box(&mut out));
        }
        start.elapsed().as_secs_f64() * 1e9 / (f64::from(ROUNDS) * SAMPLES as f64)
    };
    let a = time(&|out| out.iter_mut().zip(&xs).for_each(|(o, &x)| *o = ours(x)));
    let s = time(&|out| out.iter_mut().zip(&xs).for_each(|(o, &x)| *o = std_fn(x)));
    report(name, a, s);
}

fn main() {
    let wide = values(1, -1e4, 1e4);
    let roots = values(2, 0.0, 1e6);
    let angles = values(3, -100.0, 100.0);
    let unit = values(4, -1.0, 1.0);
    let exps = values(6, -20.0, 20.0);
    let pts = pairs(7, (-1e3, 1e3), (-1e3, 1e3));
    let rems = pairs(8, (-1e3, 1e3), (0.5, 7.0));
    let transfer = values(9, 0.0, 4.0);
    let positive = values(10, 1e-3, 1e3);
    let small = values(11, -0.9, 0.9);
    let hyp = values(12, -20.0, 20.0);
    let big_pos = values(13, 1.0, 1e3);
    let bases = pairs(14, (1e-3, 1e3), (-12.0, 12.0));

    println!("{:-<64}", "");
    println!("f32 (mantissa::*)");
    unary32("floor", &wide, m::floor, f32::floor);
    unary32("ceil", &wide, m::ceil, f32::ceil);
    unary32("round", &wide, m::round, f32::round);
    unary32("trunc", &wide, m::trunc, f32::trunc);
    unary32("fract", &wide, m::fract, f32::fract);
    unary32("abs", &wide, m::abs, f32::abs);
    unary32("signum", &wide, m::signum, f32::signum);
    unary32("sqrt", &roots, m::sqrt, f32::sqrt);
    binary32("copysign", &pts, m::copysign, f32::copysign);
    binary32("hypot", &pts, m::hypot, f32::hypot);
    binary32("rem_euclid", &rems, m::rem_euclid, f32::rem_euclid);
    binary32("div_euclid", &rems, m::div_euclid, f32::div_euclid);
    binary32(
        "mul_add",
        &pts,
        |x, y| m::mul_add(x, y, 0.5),
        |x, y| x.mul_add(y, 0.5),
    );
    unary32("powi(3)", &wide, |x| m::powi(x, 3), |x| x.powi(3));
    unary32("sin", &angles, m::sin, f32::sin);
    unary32("cos", &angles, m::cos, f32::cos);
    unary32("tan", &angles, m::tan, f32::tan);
    unary32("asin", &unit, m::asin, f32::asin);
    unary32("acos", &unit, m::acos, f32::acos);
    unary32("atan", &angles, m::atan, f32::atan);
    binary32("atan2", &pts, m::atan2, f32::atan2);
    let angles32 = to32(&angles);
    let sc = ns_per_call(&angles32, |x| {
        let (s, c) = m::sin_cos(x);
        u64::from((s + c).to_bits())
    });
    let sc_std = ns_per_call(&angles32, |x| u64::from((x.sin() + x.cos()).to_bits()));
    report("sin_cos", sc, sc_std);
    unary32("exp", &exps, m::exp, f32::exp);
    unary32("exp2", &exps, m::exp2, f32::exp2);
    unary32("exp_m1", &small, m::exp_m1, f32::exp_m1);
    unary32("ln", &positive, m::ln, f32::ln);
    unary32("ln_1p", &small, m::ln_1p, f32::ln_1p);
    binary32("log(base)", &bases, m::log, f32::log);
    unary32("log2", &positive, m::log2, f32::log2);
    unary32("log10", &positive, m::log10, f32::log10);
    unary32("cbrt", &wide, m::cbrt, f32::cbrt);
    binary32("powf", &bases, m::powf, f32::powf);
    unary32("powf(2.4)", &transfer, |x| m::powf(x, 2.4), |x| x.powf(2.4));
    unary32("sinh", &hyp, m::sinh, f32::sinh);
    unary32("cosh", &hyp, m::cosh, f32::cosh);
    unary32("tanh", &hyp, m::tanh, f32::tanh);
    unary32("asinh", &hyp, m::asinh, f32::asinh);
    unary32("acosh", &big_pos, m::acosh, f32::acosh);
    unary32("atanh", &small, m::atanh, f32::atanh);

    println!("{:-<64}", "");
    println!("f32 over a slice");
    slice32("exp", &exps, m::exp, f32::exp);
    slice32("exp2", &exps, m::exp2, f32::exp2);
    slice32("exp_m1", &small, m::exp_m1, f32::exp_m1);
    slice32("ln", &positive, m::ln, f32::ln);
    slice32("log2", &positive, m::log2, f32::log2);
    slice32("tanh", &hyp, m::tanh, f32::tanh);
    slice32("sin", &angles, m::sin, f32::sin);
    slice32("atan", &angles, m::atan, f32::atan);
    slice32("cbrt", &wide, m::cbrt, f32::cbrt);
    slice32("powf(2.4)", &transfer, |x| m::powf(x, 2.4), |x| x.powf(2.4));

    println!("{:-<64}", "");
    println!("f64 (mantissa::double::*)");
    unary64("floor", &wide, d::floor, f64::floor);
    unary64("ceil", &wide, d::ceil, f64::ceil);
    unary64("round", &wide, d::round, f64::round);
    unary64("trunc", &wide, d::trunc, f64::trunc);
    unary64("fract", &wide, d::fract, f64::fract);
    unary64("abs", &wide, d::abs, f64::abs);
    unary64("signum", &wide, d::signum, f64::signum);
    unary64("sqrt", &roots, d::sqrt, f64::sqrt);
    binary64("copysign", &pts, d::copysign, f64::copysign);
    binary64("hypot", &pts, d::hypot, f64::hypot);
    binary64("rem_euclid", &rems, d::rem_euclid, f64::rem_euclid);
    binary64("div_euclid", &rems, d::div_euclid, f64::div_euclid);
    binary64(
        "mul_add",
        &pts,
        |x, y| d::mul_add(x, y, 0.5),
        |x, y| x.mul_add(y, 0.5),
    );
    unary64("powi(3)", &wide, |x| d::powi(x, 3), |x| x.powi(3));
    unary64("sin", &angles, d::sin, f64::sin);
    unary64("cos", &angles, d::cos, f64::cos);
    unary64("tan", &angles, d::tan, f64::tan);
    unary64("asin", &unit, d::asin, f64::asin);
    unary64("acos", &unit, d::acos, f64::acos);
    unary64("atan", &angles, d::atan, f64::atan);
    binary64("atan2", &pts, d::atan2, f64::atan2);
    let sc64 = ns_per_call(&angles, |x| {
        let (s, c) = d::sin_cos(x);
        (s + c).to_bits()
    });
    let sc64_std = ns_per_call(&angles, |x| (x.sin() + x.cos()).to_bits());
    report("sin_cos", sc64, sc64_std);
    unary64("exp", &exps, d::exp, f64::exp);
    unary64("exp2", &exps, d::exp2, f64::exp2);
    unary64("exp_m1", &small, d::exp_m1, f64::exp_m1);
    unary64("ln", &positive, d::ln, f64::ln);
    unary64("ln_1p", &small, d::ln_1p, f64::ln_1p);
    binary64("log(base)", &bases, d::log, f64::log);
    unary64("log2", &positive, d::log2, f64::log2);
    unary64("log10", &positive, d::log10, f64::log10);
    unary64("cbrt", &wide, d::cbrt, f64::cbrt);
    binary64("powf", &bases, d::powf, f64::powf);
    unary64("powf(2.4)", &transfer, |x| d::powf(x, 2.4), |x| x.powf(2.4));
    unary64("sinh", &hyp, d::sinh, f64::sinh);
    unary64("cosh", &hyp, d::cosh, f64::cosh);
    unary64("tanh", &hyp, d::tanh, f64::tanh);
    unary64("asinh", &hyp, d::asinh, f64::asinh);
    unary64("acosh", &big_pos, d::acosh, f64::acosh);
    unary64("atanh", &small, d::atanh, f64::atanh);
    println!("{:-<64}", "");
}
