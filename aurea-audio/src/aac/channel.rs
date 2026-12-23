//! One channel of a packet, as sent.

use aurea_math::cbrt;
use core::f32::consts::SQRT_2;

use super::bands::Bands;
use super::books;
use super::huffman::Book;
use super::shaping::{Shaping, read_shaping};
use crate::Error;
use crate::bits::Bits;

/// Samples of a channel in a packet.
pub(super) const FRAME: usize = 1024;
/// Those of each of the eight short blocks a packet may have instead.
pub(super) const SHORT: usize = FRAME / 8;
/// The most bands: 15 in each of eight groups.
pub(super) const MAX_BANDS: usize = 120;

/// The blocks of a packet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Blocks {
    #[default]
    Long,
    /// A long one, before short ones.
    Start,
    Short,
    /// A long one, after short ones.
    Stop,
}

/// The layout of a spectrum, which the two channels of a pair may share.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Layout {
    pub(super) blocks: Blocks,
    /// The shape of the window, of two.
    pub(super) shape: usize,
    /// How many bands each block has.
    pub(super) bands: usize,
    /// How many short blocks each group has, the ones without at the end.
    groups: [u8; 8],
}

impl Layout {
    pub(super) fn read(bits: &mut Bits<'_>, bands: &Bands) -> Result<Self, Error> {
        bits.skip(1);
        let blocks = match bits.take(2) {
            0 => Blocks::Long,
            1 => Blocks::Start,
            2 => Blocks::Short,
            _ => Blocks::Stop,
        };
        let shape = bits.index(1);
        let mut out = Self {
            blocks,
            shape,
            bands: 0,
            groups: [1, 0, 0, 0, 0, 0, 0, 0],
        };
        if blocks == Blocks::Short {
            out.bands = bits.index(4);
            let mut group = 0;
            for _ in 1..8 {
                // a set bit joins the block to the one before
                group += usize::from(!bits.flag());
                out.groups[group] += 1;
            }
        } else {
            out.bands = bits.index(6);
            // prediction from the packet before, which the low complexity kind has not
            if bits.flag() {
                return Err(Error::Unsupported);
            }
        }
        if out.bands >= out.starts(bands).len() {
            return Err(Error::Damaged);
        }
        Ok(out)
    }

    pub(super) fn is_short(&self) -> bool {
        self.blocks == Blocks::Short
    }

    /// Where the bands start in a block.
    pub(super) fn starts(&self, bands: &Bands) -> &'static [u16] {
        if self.is_short() {
            bands.short
        } else {
            bands.long
        }
    }

    fn groups(&self) -> impl Iterator<Item = usize> + use<> {
        let groups = self.groups.into_iter().map(usize::from);
        groups.take_while(|&count| count > 0)
    }

    /// How many bands there are, over all groups.
    pub(super) fn count(&self) -> usize {
        self.groups().count() * self.bands
    }

    /// Calls `each` with the number of a band and where in the spectrum it is, for each block of a
    /// group in turn.
    pub(super) fn each_part(
        &self,
        bands: &Bands,
        mut each: impl FnMut(usize, usize, usize) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let starts = self.starts(bands);
        let (mut band, mut first) = (0, 0);
        for count in self.groups() {
            for pair in starts[..=self.bands].windows(2) {
                let (from, to) = (usize::from(pair[0]), usize::from(pair[1]));
                for block in first..first + count {
                    each(band, block * SHORT + from, block * SHORT + to)?;
                }
                band += 1;
            }
            first += count;
        }
        Ok(())
    }
}

/// What a band holds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Band {
    #[default]
    Empty,
    /// Amplitudes in the book of this number, to be multiplied by the factor.
    Coded(u8, f32),
    /// Noise this loud.
    Noise(f32),
    /// The other channel's band times this.
    Copied(f32),
}

pub(super) struct Channel {
    pub(super) layout: Layout,
    pub(super) bands: [Band; MAX_BANDS],
    pub(super) shaping: Shaping,
    pub(super) spectrum: [f32; FRAME],
    /// The spectrum in steps, before the factors.
    steps: [i16; FRAME],
}

impl Channel {
    pub(super) const fn new() -> Self {
        Self {
            layout: Layout {
                blocks: Blocks::Long,
                shape: 0,
                bands: 0,
                groups: [0; 8],
            },
            bands: [Band::Empty; MAX_BANDS],
            shaping: Shaping::new(),
            spectrum: [0.0; FRAME],
            steps: [0; FRAME],
        }
    }

    /// Reads the channel, in the `layout` of its pair when they share one.
    pub(super) fn read(
        &mut self,
        bits: &mut Bits<'_>,
        bands: &Bands,
        layout: Option<Layout>,
    ) -> Result<(), Error> {
        let gain = bits.take(8).cast_signed();
        self.layout = match layout {
            Some(layout) => layout,
            None => Layout::read(bits, bands)?,
        };
        let mut books = [0; MAX_BANDS];
        read_books(bits, &self.layout, &mut books)?;
        self.bands = [Band::Empty; MAX_BANDS];
        read_factors(bits, gain, &books, &mut self.bands)?;
        let pulses = if bits.flag() {
            self.read_pulses(bits, bands)?
        } else {
            [(0, 0); 4]
        };
        self.shaping = if bits.flag() {
            read_shaping(bits, &self.layout, bands)?
        } else {
            Shaping::new()
        };
        // a gain in time, which the low complexity kind has not
        if bits.flag() {
            return Err(Error::Unsupported);
        }
        self.read_steps(bits, bands)?;
        for (at, height) in pulses {
            let step = &mut self.steps[at];
            *step += if *step > 0 { height } else { -height };
        }
        self.scale(bands)
    }

    /// Reads where up to four steps are higher than coded, and by how much.
    fn read_pulses(&self, bits: &mut Bits<'_>, bands: &Bands) -> Result<[(usize, i16); 4], Error> {
        if self.layout.is_short() {
            return Err(Error::Damaged);
        }
        let count = bits.index(2) + 1;
        let start = bands.long.get(bits.index(6)).ok_or(Error::Damaged)?;
        let mut at = usize::from(*start);
        let mut pulses = [(0, 0); 4];
        for pulse in &mut pulses[..count] {
            at += bits.index(5);
            *pulse = (at, i16::from(bits.byte(4)));
        }
        if at >= FRAME {
            return Err(Error::Damaged);
        }
        Ok(pulses)
    }

    fn read_steps(&mut self, bits: &mut Bits<'_>, bands: &Bands) -> Result<(), Error> {
        self.steps.fill(0);
        let steps = &mut self.steps;
        self.layout.each_part(bands, |band, from, to| {
            if let Band::Coded(book, _) = self.bands[band] {
                read_part(bits, book, &mut steps[from..to]);
            }
            Ok(())
        })?;
        bits.check()
    }

    fn scale(&mut self, bands: &Bands) -> Result<(), Error> {
        self.spectrum.fill(0.0);
        self.layout.each_part(bands, |band, from, to| {
            if let Band::Coded(_, factor) = self.bands[band] {
                let steps = &self.steps[from..to];
                for (out, step) in self.spectrum[from..to].iter_mut().zip(steps) {
                    *out = raised(*step) * factor;
                }
            }
            Ok(())
        })
    }
}

/// `step` to the power of 4/3, its sign kept.
fn raised(step: i16) -> f32 {
    /// Those of the books without an escape.
    const SMALL: [f32; 16] = [
        0.0, 1.0, 2.519_842, 4.326_749, 6.349_604, 8.549_88, 10.902_724, 13.390_518, 16.0,
        18.720_755, 21.544_348, 24.463_781, 27.473_143, 30.567_35, 33.741_99, 36.993_18,
    ];
    let size = step.unsigned_abs();
    let raised = match SMALL.get(usize::from(size)) {
        Some(raised) => *raised,
        None => f32::from(size) * cbrt(f32::from(size)),
    };
    if step < 0 { -raised } else { raised }
}

/// `2 ^ (quarters / 4)`.
pub(super) fn gain(quarters: i32) -> f32 {
    const STEPS: [f32; 4] = [1.0, 1.189_207_1, SQRT_2, 1.681_792_9];
    let power = (127 + quarters.div_euclid(4)).clamp(1, 254).cast_unsigned();
    STEPS[(quarters & 3).cast_unsigned() as usize] * f32::from_bits(power << 23)
}

/// The numbers of the books that mean something else.
const NOISE: u8 = 13;
const COPIED_NEGATED: u8 = 14;
const COPIED: u8 = 15;

/// Reads which book each band uses: runs of bands share one.
fn read_books(bits: &mut Bits<'_>, layout: &Layout, books: &mut [u8]) -> Result<(), Error> {
    let len_bits = if layout.is_short() { 3 } else { 5 };
    let open = (1 << len_bits) - 1;
    for group in books
        .chunks_mut(layout.bands.max(1))
        .take(layout.groups().count())
    {
        let mut rest = &mut group[..layout.bands];
        while !rest.is_empty() {
            let book = bits.byte(4);
            let mut len = 0;
            loop {
                let more = bits.index(len_bits);
                len += more;
                if more != open {
                    break;
                }
                bits.check()?;
            }
            // 12 is no book
            let (run, after) = rest.split_at_mut_checked(len).ok_or(Error::Damaged)?;
            if book == 12 || len == 0 {
                return Err(Error::Damaged);
            }
            run.fill(book);
            rest = after;
        }
    }
    Ok(())
}

/// Reads the factor of each band, sent as the difference to the last one of the same kind.
fn read_factors(
    bits: &mut Bits<'_>,
    gain_start: i32,
    books: &[u8],
    bands: &mut [Band],
) -> Result<(), Error> {
    let (mut factor, mut place, mut noise) = (gain_start, 0, None);
    let step = |bits: &mut Bits<'_>| i32::from(books::SCALE.read(bits)) - 60;
    for (book, band) in books.iter().zip(bands) {
        *band = match *book {
            0 => continue,
            NOISE => {
                let next = match noise {
                    Some(noise) => noise + step(bits),
                    None => gain_start - 90 + bits.take(9).cast_signed() - 256,
                };
                noise = Some(next);
                Band::Noise(gain(next))
            }
            COPIED | COPIED_NEGATED => {
                place += step(bits);
                let size = gain(-place);
                Band::Copied(if *book == COPIED { size } else { -size })
            }
            book => {
                factor += step(bits);
                if !(0..256).contains(&factor) {
                    return Err(Error::Damaged);
                }
                Band::Coded(book, gain(factor - 100))
            }
        };
    }
    Ok(())
}

/// Reads the steps of a band in one block.
fn read_part(bits: &mut Bits<'_>, book: u8, steps: &mut [i16]) {
    match book {
        1 => read_fours(bits, &books::BOOK_1, 1, steps),
        2 => read_fours(bits, &books::BOOK_2, 1, steps),
        3 => read_fours(bits, &books::BOOK_3, 0, steps),
        4 => read_fours(bits, &books::BOOK_4, 0, steps),
        5 => read_signed_pairs(bits, &books::BOOK_5, steps),
        6 => read_signed_pairs(bits, &books::BOOK_6, steps),
        7 => read_pairs(bits, &books::BOOK_7, steps),
        8 => read_pairs(bits, &books::BOOK_8, steps),
        9 => read_pairs(bits, &books::BOOK_9, steps),
        10 => read_pairs(bits, &books::BOOK_10, steps),
        _ => read_open_pairs(bits, steps),
    }
}

/// `size` with the sign that follows, when it is not 0.
#[inline(always)]
fn signed(bits: &mut Bits<'_>, size: u16) -> i16 {
    let size = size.cast_signed();
    if size != 0 && bits.flag() {
        -size
    } else {
        size
    }
}

/// `offset` is what the values of a book with signs are above.
fn read_fours(bits: &mut Bits<'_>, book: &Book, offset: i16, steps: &mut [i16]) {
    for four in steps.as_chunks_mut::<4>().0 {
        let entry = book.read(bits);
        let sizes = [entry >> 6, entry >> 4 & 3, entry >> 2 & 3, entry & 3];
        for (step, size) in four.iter_mut().zip(sizes) {
            *step = if offset == 0 {
                signed(bits, size)
            } else {
                size.cast_signed() - offset
            };
        }
    }
}

fn read_signed_pairs(bits: &mut Bits<'_>, book: &Book, steps: &mut [i16]) {
    for pair in steps.as_chunks_mut::<2>().0 {
        let entry = book.read(bits);
        *pair = [entry >> 5, entry & 31].map(|value| value.cast_signed() - 4);
    }
}

fn read_pairs(bits: &mut Bits<'_>, book: &Book, steps: &mut [i16]) {
    for pair in steps.as_chunks_mut::<2>().0 {
        let entry = book.read(bits);
        *pair = [entry >> 5, entry & 31].map(|size| signed(bits, size));
    }
}

/// Pairs whose sizes from 16 on follow the signs.
fn read_open_pairs(bits: &mut Bits<'_>, steps: &mut [i16]) {
    for pair in steps.as_chunks_mut::<2>().0 {
        let entry = books::BOOK_11.read(bits);
        *pair = [entry >> 5, entry & 31].map(|size| signed(bits, size));
        for step in pair {
            if step.unsigned_abs() == 16 {
                *step = step.signum() * read_open(bits);
            }
        }
    }
}

/// A size of 16 to 8191: as many ones as it has bits above four, a zero, and those bits.
fn read_open(bits: &mut Bits<'_>) -> i16 {
    let more = bits.peek().leading_ones().min(8);
    bits.skip(more as usize + 1);
    let size = (1 << (more + 4)) + bits.take(more + 4);
    i16::try_from(size).unwrap_or(i16::MAX)
}
