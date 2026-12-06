//! Malformed PNG, JPEG and GIF input, from truncations and random byte edits of the corpus.

use aurea_image::{Error, Limits, decode};

const FILES: &[&[u8]] = &[
    include_bytes!("corpus/png_rgba8.png"),
    include_bytes!("corpus/png_palette_trns_adam7.png"),
    include_bytes!("corpus/png_gray1.png"),
    include_bytes!("corpus/png_stored_blocks.png"),
    include_bytes!("corpus/jpeg_420.jpg"),
    include_bytes!("corpus/jpeg_444.jpg"),
    include_bytes!("corpus/jpeg_progressive_420.jpg"),
    include_bytes!("corpus/jpeg_restart_420.jpg"),
    include_bytes!("corpus/gif_interlaced.gif"),
    include_bytes!("corpus/gif_transparent.gif"),
];

const PREFIXES: &[&[u8]] = &[
    &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
    &[0xFF, 0xD8],
    b"GIF89a",
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn byte(&mut self) -> u8 {
        self.next().to_le_bytes()[0]
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound).unwrap_or(u64::MAX)).unwrap_or(0)
    }
}

fn check(bytes: &[u8]) {
    let limits = Limits {
        max_bytes: 1 << 20,
        max_side: 4096,
        max_pixels: 1 << 22,
        ..Limits::default()
    };
    let _ = decode(bytes, &limits);
}

#[test]
fn malformed_input_never_panics() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for file in FILES {
        for length in 0..file.len() {
            check(&file[..length]);
        }
        for _ in 0..4000 {
            let mut bytes = file.to_vec();
            for _ in 0..1 + rng.below(8) {
                let at = rng.below(bytes.len());
                bytes[at] = rng.byte();
            }
            check(&bytes);
        }
    }
    for prefix in PREFIXES {
        for _ in 0..4000 {
            let mut bytes = prefix.to_vec();
            for _ in 0..rng.below(512) {
                bytes.push(rng.byte());
            }
            check(&bytes);
        }
    }
}

/// A PNG of just a header for `width` by `height` at `depth` bits RGBA, and an empty end.
fn header_only(width: u32, height: u32, depth: u8) -> Vec<u8> {
    let mut png = PREFIXES[0].to_vec();
    let mut chunk = |tag: &[u8], body: &[u8]| {
        png.extend(u32::try_from(body.len()).unwrap_or(0).to_be_bytes());
        png.extend(tag);
        png.extend(body);
        // the decoder skips the checksum
        png.extend([0; 4]);
    };
    let mut header = Vec::new();
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    header.extend([depth, 6, 0, 0, 0]);
    chunk(b"IHDR", &header);
    chunk(b"IDAT", &[0x78, 0x9c, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]);
    chunk(b"IEND", &[]);
    png
}

#[test]
fn a_size_past_memory_is_too_large_under_any_caps() {
    let limits = Limits {
        max_side: u32::MAX,
        max_pixels: u64::MAX,
        ..Limits::default()
    };
    for (width, height, depth) in [(1 << 31, 1 << 31, 8), (1 << 31, 1 << 30, 16)] {
        let found = decode(&header_only(width, height, depth), &limits);
        assert!(
            matches!(found, Err(Error::TooLarge)),
            "{width}x{height} at {depth} bits: {found:?}"
        );
    }
}
