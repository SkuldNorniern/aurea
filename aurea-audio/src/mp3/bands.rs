//! The bands of a granule and how loud each is.

use core::array::from_fn;

use aurea_math::exp2;

use super::HALF;
use super::header::{Granule, Header, Window};
use crate::bits::Bits;

/// The most bands with their windows: three for each short one.
pub(super) const MOST: usize = 39;

/// The width of each band for the rates of the last version, the second and the first.
const LONG: [[u8; 22]; 9] = {
    const LOW: [u8; 22] = [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54,
    ];
    [
        LOW,
        LOW,
        [
            12, 12, 12, 12, 12, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64, 76, 90, 2, 2, 2, 2, 2,
        ],
        LOW,
        [
            6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 18, 22, 26, 32, 38, 46, 54, 62, 70, 76, 36,
        ],
        LOW,
        [
            4, 4, 4, 4, 4, 4, 6, 6, 8, 8, 10, 12, 16, 20, 24, 28, 34, 42, 50, 54, 76, 158,
        ],
        [
            4, 4, 4, 4, 4, 4, 6, 6, 6, 8, 10, 12, 16, 18, 22, 28, 34, 40, 46, 54, 54, 192,
        ],
        [
            4, 4, 4, 4, 4, 4, 6, 6, 8, 10, 12, 16, 20, 24, 30, 38, 46, 56, 68, 84, 102, 26,
        ],
    ]
};

/// The same for short blocks, one window of three.
const SHORT: [[u8; 13]; 9] = [
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 30, 40, 18],
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 30, 40, 18],
    [8, 8, 8, 12, 16, 20, 24, 28, 36, 2, 2, 2, 26],
    [4, 4, 4, 6, 6, 8, 10, 14, 18, 26, 32, 42, 18],
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 32, 44, 12],
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 30, 40, 18],
    [4, 4, 4, 4, 6, 8, 10, 12, 14, 18, 22, 30, 56],
    [4, 4, 4, 4, 6, 6, 10, 12, 14, 16, 20, 26, 66],
    [4, 4, 4, 4, 6, 8, 12, 16, 20, 26, 34, 42, 12],
];

/// What is added to the scales of the highest bands when they are steep.
const STEEP: [u8; 22] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0,
];

/// The bands of a granule: long ones, then short ones, each three times for its windows.
pub(super) struct Bands {
    /// Where each starts, and where the last ends.
    pub(super) edges: [usize; MOST + 1],
    pub(super) count: usize,
    pub(super) long: usize,
}

impl Bands {
    pub(super) fn of(header: &Header, granule: &Granule) -> Self {
        let mixed = if header.is_full { 8 } else { 6 };
        let (long, short) = match granule.window {
            Window::Short if granule.is_mixed => (mixed, 3),
            Window::Short => (0, 0),
            _ => (22, 13),
        };
        let low = LONG[header.rate][..long].iter().copied();
        let high = SHORT[header.rate][short..]
            .iter()
            .flat_map(|width| [*width; 3]);
        let mut edges = [HALF; MOST + 1];
        let (mut at, mut count) = (0, 0);
        for (edge, width) in edges.iter_mut().zip(low.chain(high)) {
            *edge = at;
            at += usize::from(width);
            count += 1;
        }
        Self { edges, count, long }
    }

    /// The band of the amplitude `at`, looked for from `band` on.
    pub(super) fn find(&self, at: usize, mut band: usize) -> usize {
        while self.edges[band + 1] <= at {
            band += 1;
        }
        band
    }

    pub(super) fn window(&self, band: usize) -> usize {
        band.saturating_sub(self.long) % 3
    }
}

/// The scale of each band. In the right channel those of the bands without amplitudes tell the
/// direction.
#[derive(Clone, Copy)]
pub(super) struct Scales {
    pub(super) values: [u8; MOST],
    /// For each, the number that stands for no direction.
    pub(super) none: [u8; MOST],
}

/// How many scales each of four parts has: for long, short and mixed blocks.
type Parts = [[usize; 4]; 3];

/// For the later versions: up to where the number of bits goes, what it is made of, and the parts.
const LATER: [(u32, [u32; 4], Parts); 6] = [
    (
        400,
        [5, 5, 4, 4],
        [[6, 5, 5, 5], [9, 9, 9, 9], [6, 9, 9, 9]],
    ),
    (
        100,
        [5, 5, 4, 1],
        [[6, 5, 7, 3], [9, 9, 12, 6], [6, 9, 12, 6]],
    ),
    (
        12,
        [4, 3, 1, 1],
        [[11, 10, 0, 0], [18, 18, 0, 0], [15, 18, 0, 0]],
    ),
    // for a channel that tells directions
    (
        180,
        [5, 6, 6, 1],
        [[7, 7, 7, 0], [12, 12, 12, 0], [6, 15, 12, 0]],
    ),
    (
        64,
        [4, 4, 4, 1],
        [[6, 6, 6, 3], [12, 9, 9, 6], [6, 12, 9, 6]],
    ),
    (
        12,
        [4, 3, 1, 1],
        [[8, 8, 5, 0], [15, 12, 9, 0], [6, 18, 9, 0]],
    ),
];

impl Scales {
    pub(super) const NONE: Self = Self {
        values: [0; MOST],
        none: [7; MOST],
    };

    /// `before` are those of the granule before, and `has_places` is set for a channel that tells
    /// directions.
    pub(super) fn read(
        bits: &mut Bits<'_>,
        header: &Header,
        granule: &Granule,
        before: &Self,
        has_places: bool,
    ) -> Self {
        let layout = match granule.window {
            Window::Short => 1 + usize::from(granule.is_mixed),
            _ => 0,
        };
        if header.is_full {
            Self::read_first(bits, granule, before, layout)
        } else {
            Self::read_later(bits, granule, layout, has_places)
        }
    }

    fn read_first(bits: &mut Bits<'_>, granule: &Granule, before: &Self, layout: usize) -> Self {
        const LOW: [u32; 16] = [0, 0, 0, 0, 3, 1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4];
        const HIGH: [u32; 16] = [0, 1, 2, 3, 0, 1, 2, 3, 1, 2, 3, 1, 2, 3, 2, 3];
        const PARTS: Parts = [[6, 5, 5, 5], [9, 9, 9, 9], [8, 9, 9, 9]];
        let place = granule.scale_bits as usize % 16;
        let widths = [LOW[place], LOW[place], HIGH[place], HIGH[place]];
        let mut scales = Self::NONE;
        let mut at = 0;
        for (part, (count, width)) in PARTS[layout].into_iter().zip(widths).enumerate() {
            let values = &mut scales.values[at..at + count];
            if granule.kept << part & 8 != 0 && layout == 0 {
                values.copy_from_slice(&before.values[at..at + count]);
            } else {
                read_all(bits, width, values);
            }
            at += count;
        }
        scales
    }

    fn read_later(bits: &mut Bits<'_>, granule: &Granule, layout: usize, has_places: bool) -> Self {
        let mut number = granule.scale_bits;
        let mut kinds = &LATER[..3];
        if has_places {
            number >>= 1;
            kinds = &LATER[3..];
        }
        let mut scales = Self::NONE;
        for (count, factors, parts) in kinds {
            if number >= *count {
                number -= count;
                continue;
            }
            let mut at = 0;
            let mut left = factors.iter().product::<u32>();
            for (factor, count) in factors.iter().zip(parts[layout]) {
                left /= factor;
                let width = number / left % factor;
                read_all(bits, width, &mut scales.values[at..at + count]);
                let none = if width == 0 {
                    u8::MAX
                } else {
                    (1 << width) - 1
                };
                scales.none[at..at + count].fill(none);
                at += count;
            }
            break;
        }
        scales
    }

    /// How loud each band is.
    pub(super) fn levels(&self, header: &Header, granule: &Granule, bands: &Bands) -> [f32; MOST] {
        // the last kind of the later versions has steep scales too
        let is_steep = granule.is_steep || !header.is_full && granule.scale_bits >= 500;
        let step = if granule.has_coarse_scales { 4 } else { 2 };
        from_fn(|band| {
            let mut scale = i32::from(self.values[band]);
            let mut gain = granule.gain;
            if band < bands.long {
                if is_steep {
                    scale += i32::from(STEEP[band]);
                }
            } else {
                gain -= 8 * granule.short_gains[bands.window(band)];
            }
            // quarters of a power of two
            #[allow(clippy::cast_precision_loss)]
            let quarters = (gain - scale * step) as f32;
            exp2(quarters / 4.0)
        })
    }
}

fn read_all(bits: &mut Bits<'_>, width: u32, values: &mut [u8]) {
    if width == 0 {
        values.fill(0);
        return;
    }
    for value in values {
        *value = bits.byte(width);
    }
}
