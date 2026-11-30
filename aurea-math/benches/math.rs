//! Per-call cost of each `aurea-math` function next to the matching `std` call. Inputs are fixed
//! pseudo-random sets, and every result is fed to `black_box`.

use std::hint::black_box;
use std::time::Instant;

use aurea_math::{
    acos, atan2, ceil, cos, exp, floor, hypot, powf, rem_euclid, round, sin, sin_cos, sqrt, tan,
};

const SAMPLES: usize = 4096;
const ROUNDS: u32 = 2000;

struct Lcg(u64);

impl Lcg {
    fn unit(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 32) as f32 / u32::MAX as f32
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }
}

fn values(seed: u64, lo: f32, hi: f32) -> Vec<f32> {
    let mut rng = Lcg(seed);
    (0..SAMPLES).map(|_| rng.range(lo, hi)).collect()
}

fn pairs(seed: u64, a: (f32, f32), b: (f32, f32)) -> Vec<(f32, f32)> {
    let mut rng = Lcg(seed);
    (0..SAMPLES)
        .map(|_| (rng.range(a.0, a.1), rng.range(b.0, b.1)))
        .collect()
}

fn ns_per_call<T: Copy>(inputs: &[T], mut f: impl FnMut(T) -> u32) -> f64 {
    let start = Instant::now();
    let mut acc = 0u32;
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
        "{name:<12} aurea {ours:7.2} ns  std {std_ns:7.2} ns  x{:.2}",
        std_ns / ours
    );
}

fn unary(name: &str, xs: &[f32], ours: impl Fn(f32) -> f32, std_fn: impl Fn(f32) -> f32) {
    let a = ns_per_call(xs, |x| ours(x).to_bits());
    let s = ns_per_call(xs, |x| std_fn(x).to_bits());
    report(name, a, s);
}

fn binary(name: &str, ps: &[(f32, f32)], ours: fn(f32, f32) -> f32, std_fn: fn(f32, f32) -> f32) {
    let a = ns_per_call(ps, |(x, y)| ours(x, y).to_bits());
    let s = ns_per_call(ps, |(x, y)| std_fn(x, y).to_bits());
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

    println!("{:-<58}", "");
    unary("floor", &wide, floor, |x| x.floor());
    unary("ceil", &wide, ceil, |x| x.ceil());
    unary("round", &wide, round, |x| x.round());
    unary("sqrt", &roots, sqrt, |x| x.sqrt());
    binary("hypot", &pts, hypot, |x, y| x.hypot(y));
    binary("rem_euclid", &rems, rem_euclid, |x, y| x.rem_euclid(y));
    unary("sin", &angles, sin, |x| x.sin());
    unary("cos", &angles, cos, |x| x.cos());
    unary("tan", &angles, tan, |x| x.tan());
    let sc = ns_per_call(&angles, |x| {
        let (s, c) = sin_cos(x);
        (s + c).to_bits()
    });
    let sc_std = ns_per_call(&angles, |x| (x.sin() + x.cos()).to_bits());
    report("sin_cos", sc, sc_std);
    binary("atan2", &pts, atan2, |y, x| y.atan2(x));
    unary("acos", &unit, acos, |x| x.acos());
    unary("exp", &exps, exp, |x| x.exp());
    report(
        "powf(2.4)",
        ns_per_call(&transfer, |x| powf(x, 2.4).to_bits()),
        ns_per_call(&transfer, |x| x.powf(2.4).to_bits()),
    );
    println!("{:-<58}", "");
}
