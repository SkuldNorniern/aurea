//! Malformed PNG, JPEG and GIF input, from truncations and random byte edits of the corpus.

use aurea_image::{Limits, decode};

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
