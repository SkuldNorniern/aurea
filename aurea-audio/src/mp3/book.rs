//! The amplitudes of a granule.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use aurea_math::cbrt;

use super::HALF;
use super::bands::Bands;
use super::header::{Granule, Window};
use super::tables::{Codes, FOURS, PAIRS};
use crate::bits::Bits;

/// Codes up to this many bits are looked up at once.
const FAST: u32 = 9;

/// The book of each number, and how many bits are added to its largest amplitude.
const BOOKS: [(usize, u32); 32] = [
    (0, 0),
    (0, 0),
    (1, 0),
    (2, 0),
    (0, 0),
    (3, 0),
    (4, 0),
    (5, 0),
    (6, 0),
    (7, 0),
    (8, 0),
    (9, 0),
    (10, 0),
    (11, 0),
    (0, 0),
    (12, 0),
    (13, 1),
    (13, 2),
    (13, 3),
    (13, 4),
    (13, 6),
    (13, 8),
    (13, 10),
    (13, 13),
    (14, 4),
    (14, 5),
    (14, 6),
    (14, 7),
    (14, 8),
    (14, 9),
    (14, 11),
    (14, 13),
];

struct Book {
    /// For each start of `FAST` bits, the value shifted by 8 and the length, 0 when longer.
    fast: Box<[u16]>,
    /// The codes longer than that, from the top of 32 bits, with value and length.
    long: Vec<(u32, u16)>,
}

impl Book {
    /// The value of a pair has its first number above the second, in 4 bits each.
    fn new(codes: &Codes) -> Self {
        let mut book = Self {
            fast: vec![0; 1 << FAST].into(),
            long: Vec::new(),
        };
        let all = (0_u16..).zip(codes.codes.iter().zip(codes.lengths));
        for (at, (code, len)) in all {
            let side = u16::try_from(codes.side).unwrap_or(1);
            let value = ((at / side) << 4) | (at % side);
            let entry = value << 8 | u16::from(*len);
            let code = u32::from(*code) << (32 - len);
            if u32::from(*len) > FAST {
                book.long.push((code, entry));
            } else {
                let first = (code >> (32 - FAST)) as usize;
                book.fast[first..first + (1 << (FAST - u32::from(*len)))].fill(entry);
            }
        }
        book.long.sort_unstable();
        book
    }

    #[inline(always)]
    fn read(&self, bits: &mut Bits<'_>) -> usize {
        let next = bits.peek();
        let mut entry = self.fast[(next >> (32 - FAST)) as usize];
        if entry == 0 {
            let after = self.long.partition_point(|(code, _)| *code <= next);
            entry = self.long[after.saturating_sub(1)].1;
        }
        bits.skip(usize::from(entry & 255));
        usize::from(entry >> 8)
    }
}

pub(super) struct Books {
    pairs: Vec<Book>,
    fours: Vec<Book>,
    /// The first amplitudes.
    powers: Box<[f32]>,
}

/// An amplitude is a number to the power of 4/3.
fn power(number: u32) -> f32 {
    #[allow(clippy::cast_precision_loss)]
    let number = number as f32;
    number * cbrt(number)
}

impl Books {
    pub(super) fn new() -> Self {
        Self {
            pairs: PAIRS.iter().map(Book::new).collect(),
            fours: FOURS.iter().map(Book::new).collect(),
            powers: (0..256).map(power).collect(),
        }
    }

    /// Reads amplitudes up to the bit `end`, times the level of their band, and gives how many
    /// there are up to the last that is not 0.
    pub(super) fn read(
        &self,
        bits: &mut Bits<'_>,
        end: usize,
        granule: &Granule,
        bands: &Bands,
        levels: &[f32],
        out: &mut [f32; HALF],
    ) -> usize {
        let (mut band, mut at) = (0, 0);
        for (number, part_end) in granule.books.into_iter().zip(part_ends(granule, bands)) {
            let (book, extra) = BOOKS[number];
            let book = &self.pairs[book];
            // book 0 has only zeros
            if number == 0 {
                at = at.max(part_end);
            }
            while at < part_end {
                band = bands.find(at, band);
                let stop = bands.edges[band + 1].min(part_end);
                for pair in out[at..stop].as_chunks_mut::<2>().0 {
                    let value = book.read(bits);
                    pair[0] = self.amplitude(bits, value >> 4, extra) * levels[band];
                    pair[1] = self.amplitude(bits, value & 15, extra) * levels[band];
                    if bits.place() > end {
                        *pair = [0.0; 2];
                        return last(out, at);
                    }
                    at += 2;
                }
            }
        }
        let fours = &self.fours[granule.fours];
        Self::read_fours(bits, end, fours, bands, levels, out, at)
    }

    /// Reads the amplitudes that are 1 at most, from the `at`th on.
    fn read_fours(
        bits: &mut Bits<'_>,
        end: usize,
        book: &Book,
        bands: &Bands,
        levels: &[f32],
        out: &mut [f32; HALF],
        mut at: usize,
    ) -> usize {
        let mut band = 0;
        while bits.place() < end && at + 4 <= HALF {
            let value = book.read(bits);
            // in 2 bits and 2 more
            let value = ((value >> 4) << 2) | (value & 3);
            let mut four = [0.0; 4];
            for (nth, x) in four.iter_mut().enumerate() {
                if (value << nth) & 8 != 0 {
                    band = bands.find(at + nth, band);
                    *x = if bits.flag() {
                        -levels[band]
                    } else {
                        levels[band]
                    };
                }
            }
            if bits.place() > end {
                break;
            }
            out[at..at + 4].copy_from_slice(&four);
            at += 4;
        }
        last(out, at)
    }

    #[inline(always)]
    fn amplitude(&self, bits: &mut Bits<'_>, number: usize, extra: u32) -> f32 {
        if number == 0 {
            return 0.0;
        }
        let size = if number == 15 && extra > 0 {
            let number = bits.take(extra) + 15;
            match self.powers.get(number as usize) {
                Some(power) => *power,
                None => power(number),
            }
        } else {
            self.powers[number]
        };
        if bits.flag() { -size } else { size }
    }
}

/// Where each of the three parts with a book of its own ends.
fn part_ends(granule: &Granule, bands: &Bands) -> [usize; 3] {
    let end = (granule.pairs * 2).min(HALF);
    let edge = |band: usize| bands.edges[band.min(bands.count)].min(end);
    let first = match granule.window {
        Window::Short if granule.is_mixed => bands.long,
        // three bands with their windows
        Window::Short => 9,
        _ => granule.parts[0],
    };
    [edge(first), edge(granule.parts[1]), end]
}

fn last(amplitudes: &[f32], end: usize) -> usize {
    let found = amplitudes[..end.min(amplitudes.len())]
        .iter()
        .rposition(|x| *x != 0.0);
    found.map_or(0, |at| at + 1)
}
