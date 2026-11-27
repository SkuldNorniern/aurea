//! Constant-alpha sRGB source-over across a row. `memo` is the span loop as it stood before the
//! SIMD kernel (one blend per run of equal destinations); `span` is `over_span_at_alpha` now.

use std::hint::black_box;
use std::time::Instant;

use aurea_raster::raster::blend::{BlendSpace, ConstSrc};

const WIDTH: usize = 1280;
const ROWS: usize = 800;
const ROUNDS: u32 = 20;
const ALPHA: u32 = 0x90;

fn row(distinct: bool) -> Vec<u32> {
    (0..WIDTH)
        .map(|x| {
            if distinct {
                0xff00_0000
                    | (u32::try_from(x).unwrap_or(0).wrapping_mul(2_654_435_761) & 0x00ff_ffff)
            } else {
                0xff14_1418
            }
        })
        .collect()
}

fn memo(src: ConstSrc, pixels: &mut [u32]) {
    let Some(&first) = pixels.first() else {
        return;
    };
    let (mut last_dst, mut last_out) = (first, src.over_at_alpha(first, ALPHA));
    for p in pixels {
        if *p != last_dst {
            last_dst = *p;
            last_out = src.over_at_alpha(last_dst, ALPHA);
        }
        *p = last_out;
    }
}

fn ns_per_px(distinct: bool, mut run: impl FnMut(&mut [u32])) -> f64 {
    let template = row(distinct);
    let mut rows = vec![template; ROWS];
    let start = Instant::now();
    for _ in 0..ROUNDS {
        for r in rows.iter_mut() {
            run(black_box(r));
        }
    }
    black_box(&rows);
    start.elapsed().as_secs_f64() * 1e9 / f64::from(ROUNDS) / (ROWS * WIDTH) as f64
}

fn main() {
    let src = ConstSrc::new(0x80d0_6020, BlendSpace::Srgb);
    for (name, distinct) in [("distinct", true), ("uniform", false)] {
        let before = ns_per_px(distinct, |r| memo(src, r));
        let after = ns_per_px(distinct, |r| src.over_span_at_alpha(r, ALPHA));
        println!(
            "{name:<9} memo {before:6.2} ns/px  span {after:6.2} ns/px  x{:.2}",
            before / after
        );
    }
}
