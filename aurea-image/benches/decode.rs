//! Decode time of a 1920x1080 PNG, JPEG, WebP, AVIF and BMP on the host, median and best of several runs.

use aurea_image::{Image, Limits, decode, encode_bmp};
use std::hint::black_box;
use std::time::Instant;

const PNG: &[u8] = include_bytes!("fixtures/bench1080.png");
const JPEG: &[u8] = include_bytes!("fixtures/bench1080.jpg");
const WEBP: &[u8] = include_bytes!("fixtures/bench1080.webp");
const WEBP_LOSSLESS: &[u8] = include_bytes!("fixtures/bench1080_lossless.webp");
const AVIF: &[u8] = include_bytes!("fixtures/bench1080.avif");
const RUNS: usize = 15;

const SIDE: (u32, u32) = (1920, 1080);

#[allow(clippy::cast_possible_truncation)]
/// A 24-bit BI_RGB BMP of noise, rows bottom first.
fn bmp24() -> Vec<u8> {
    let (width, height) = (SIDE.0 as usize, SIDE.1 as usize);
    let stride = (width * 3).div_ceil(4) * 4;
    let mut out = b"BM".to_vec();
    out.extend_from_slice(&((54 + stride * height) as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&54_u32.to_le_bytes());
    out.extend_from_slice(&40_u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&24_u16.to_le_bytes());
    out.extend_from_slice(&[0; 24]);
    let mut state = 1_u32;
    out.extend((0..stride * height).map(|_| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    }));
    out
}

fn bmp32() -> Vec<u8> {
    let pixels = (0..SIDE.0 * SIDE.1 * 4)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let image = Image::new((SIDE.0, SIDE.1), pixels);
    encode_bmp(&image).expect("encodes")
}

fn main() {
    let limits = Limits::default();
    let (bmp24, bmp32) = (bmp24(), bmp32());
    for (name, bytes) in [
        ("png", PNG),
        ("jpeg", JPEG),
        ("webp lossy", WEBP),
        ("webp lossless", WEBP_LOSSLESS),
        ("avif", AVIF),
        ("bmp 24-bit", &bmp24),
        ("bmp 32-bit", &bmp32),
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
        let rgba_mb = f64::from(SIDE.0 * SIDE.1 * 4) / 1e6;
        println!(
            "{name} 1920x1080: median {:.1} ms, best {:.1} ms over {RUNS} runs ({:.0} MB/s RGBA out at best)",
            times[RUNS / 2],
            times[0],
            rgba_mb / (times[0] / 1e3)
        );
    }
}
