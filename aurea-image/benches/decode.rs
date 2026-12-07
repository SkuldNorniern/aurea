//! Decode time of a 1920x1080 PNG, JPEG and WebP on the host, median and best of several runs.

use aurea_image::{Limits, decode};
use std::hint::black_box;
use std::time::Instant;

const PNG: &[u8] = include_bytes!("fixtures/bench1080.png");
const JPEG: &[u8] = include_bytes!("fixtures/bench1080.jpg");
const WEBP: &[u8] = include_bytes!("fixtures/bench1080.webp");
const WEBP_LOSSLESS: &[u8] = include_bytes!("fixtures/bench1080_lossless.webp");
const RUNS: usize = 15;

fn main() {
    let limits = Limits::default();
    for (name, bytes) in [
        ("png", PNG),
        ("jpeg", JPEG),
        ("webp lossy", WEBP),
        ("webp lossless", WEBP_LOSSLESS),
    ] {
        black_box(decode(black_box(bytes), &limits).expect("fixture decodes"));
        let mut times: Vec<f64> = (0..RUNS)
            .map(|_| {
                let start = Instant::now();
                black_box(decode(black_box(bytes), &limits).expect("fixture decodes"));
                start.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!(
            "{name} 1920x1080: median {:.1} ms, best {:.1} ms over {RUNS} runs",
            times[RUNS / 2],
            times[0]
        );
    }
}
