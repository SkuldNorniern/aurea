//! The transforms of WebP's lossless pictures, undone a few rows at a time, while they are in the
//! nearest cache.

use alloc::vec::Vec;
use core::ops::Range;

use crate::webp::wrap::Low;
use crate::{Error, filled};

/// The rows that all transforms are undone for before the next.
const ROWS: usize = 16;

const BLACK: u32 = 0xFF00_0000;

/// A transform as the bitstream gave it.
pub(super) enum Transform {
    Predictor {
        blocks: Blocks,
        /// The row before the next one, and the first pixel of that.
        above: Vec<u32>,
    },
    CrossColor(Blocks),
    SubtractGreen,
    ColorIndexing(Palette),
}

/// What a transform does in each block of the picture.
pub(super) struct Blocks {
    /// A block has `1 << bits` pixels a side.
    pub(super) bits: u32,
    pub(super) columns: usize,
    pub(super) data: Vec<u32>,
}

pub(super) struct Palette {
    pub(super) colors: Vec<u32>,
    /// A pixel holds `1 << width_bits` indices.
    pub(super) width_bits: u32,
    /// The width of the picture it restores.
    pub(super) width: usize,
}

/// A picture as it was coded.
pub(super) struct Coded {
    pub(super) transforms: Vec<Transform>,
    pub(super) pixels: Vec<u32>,
    pub(super) width: usize,
}

impl Coded {
    /// Undoes the transforms, the last first. `out` gets what `convert` makes of each ARGB pixel.
    pub(super) fn undo<const N: usize>(
        self,
        out: &mut [[u8; N]],
        convert: impl Fn(u32) -> [u8; N],
    ) -> Result<(), Error> {
        let Self {
            mut transforms,
            mut pixels,
            mut width,
        } = self;
        // where the last palette is, whose picture is wider than what comes after it
        let is_palette = |one: &Transform| matches!(one, Transform::ColorIndexing(_));
        while let Some(at) = transforms.iter().rposition(is_palette) {
            let mut after = transforms.split_off(at + 1);
            let Some(Transform::ColorIndexing(palette)) = transforms.pop() else {
                break;
            };
            if transforms.is_empty() {
                let colors = palette.colors().map(convert);
                let lines = out.chunks_mut(palette.width * ROWS);
                for (nth, (rows, out)) in pixels.chunks_mut(width * ROWS).zip(lines).enumerate() {
                    undo_rows(&mut after, rows, width, nth * ROWS);
                    palette.expand(&colors, rows, width, out);
                }
                return Ok(());
            }
            let mut wide = filled(palette.width * (pixels.len() / width), 0)?;
            let lines = wide.chunks_mut(palette.width * ROWS);
            for (nth, (rows, out)) in pixels.chunks_mut(width * ROWS).zip(lines).enumerate() {
                undo_rows(&mut after, rows, width, nth * ROWS);
                palette.expand(&palette.colors(), rows, width, out);
            }
            (pixels, width) = (wide, palette.width);
        }
        let lines = out.chunks_mut(width * ROWS);
        for (nth, (rows, out)) in pixels.chunks_mut(width * ROWS).zip(lines).enumerate() {
            undo_rows(&mut transforms, rows, width, nth * ROWS);
            for (out, px) in out.iter_mut().zip(rows) {
                *out = convert(*px);
            }
        }
        Ok(())
    }
}

fn undo_rows(transforms: &mut [Transform], rows: &mut [u32], width: usize, y: usize) {
    for transform in transforms.iter_mut().rev() {
        transform.undo_rows(rows, width, y);
    }
}

impl Transform {
    /// Undoes it in `rows`, the first of which is row `y`.
    fn undo_rows(&mut self, rows: &mut [u32], width: usize, y: usize) {
        for (y, row) in (y..).zip(rows.chunks_exact_mut(width)) {
            match self {
                Self::Predictor { blocks, above } => {
                    if y == 0 {
                        row[0] = add_argb(row[0], BLACK);
                        unpredict(1, row, above);
                    } else {
                        row[0] = add_argb(row[0], above[0]);
                        // right of the last pixel above is the first one of this row
                        above[width] = row[0];
                        blocks.each(y, 1..width, |data, x, end| {
                            let mode = data >> 8 & 0xF;
                            unpredict(mode, &mut row[x - 1..end], &above[x - 1..=end]);
                        });
                    }
                    above[..width].copy_from_slice(row);
                }
                Self::CrossColor(blocks) => blocks.each(y, 0..width, |data, x, end| {
                    uncross(data, &mut row[x..end]);
                }),
                Self::SubtractGreen => {
                    for px in row {
                        let green = *px >> 8 & 0xFF;
                        *px = add_argb(*px, green << 16 | green);
                    }
                }
                Self::ColorIndexing(_) => {}
            }
        }
    }
}

impl Blocks {
    /// Calls `run` for each block in row `y`, with what is told for it and which of the pixels in
    /// `row` it has.
    #[inline(always)]
    fn each(&self, y: usize, row: Range<usize>, mut run: impl FnMut(u32, usize, usize)) {
        let line = (y >> self.bits) * self.columns;
        let mut x = row.start;
        while x < row.end {
            let column = x >> self.bits;
            let end = ((column + 1) << self.bits).min(row.end);
            run(self.data[line + column], x, end);
            x = end;
        }
    }
}

impl Palette {
    /// The colour of every index. Those past the palette are transparent black.
    fn colors(&self) -> [u32; 256] {
        let mut colors = [0; 256];
        for (color, told) in colors.iter_mut().zip(&self.colors) {
            *color = *told;
        }
        colors
    }

    /// Puts the `colors` of the indices in `packed`, whose rows are `coded_width` long, into `out`.
    fn expand<T: Copy>(
        &self,
        colors: &[T; 256],
        packed: &[u32],
        coded_width: usize,
        out: &mut [T],
    ) {
        let index_bits = 8_u32 >> self.width_bits;
        let mask = u8::MAX >> (8 - index_bits);
        let lines = out.chunks_exact_mut(self.width);
        for (line, packed) in lines.zip(packed.chunks_exact(coded_width)) {
            if self.width_bits == 0 {
                for (px, packed) in line.iter_mut().zip(packed) {
                    *px = colors[usize::from((packed >> 8).low_u8())];
                }
                continue;
            }
            for (pixels, packed) in line.chunks_mut(1 << self.width_bits).zip(packed) {
                let mut indices = u32::from((packed >> 8).low_u8());
                for px in pixels {
                    *px = colors[usize::from(indices.low_u8() & mask)];
                    indices >>= index_bits;
                }
            }
        }
    }
}

/// Channel-wise addition of two ARGB pixels, modulo 256 per channel.
#[inline(always)]
pub(super) fn add_argb(a: u32, b: u32) -> u32 {
    let alpha_green = (a & 0xFF00_FF00).wrapping_add(b & 0xFF00_FF00) & 0xFF00_FF00;
    let red_blue = (a & 0x00FF_00FF).wrapping_add(b & 0x00FF_00FF) & 0x00FF_00FF;
    alpha_green | red_blue
}

/// Channel-wise floor average of two ARGB pixels.
#[inline(always)]
fn average(a: u32, b: u32) -> u32 {
    (((a ^ b) & 0xFEFE_FEFE) >> 1) + (a & b)
}

/// The pixels around one that was not decoded yet.
#[derive(Clone, Copy)]
struct Near {
    left: u32,
    top_left: u32,
    top: u32,
    top_right: u32,
}

/// Adds to the pixels in `row` but the first, which is done, what `mode` predicts them to be.
/// `above` has the pixels above all of them, and one more.
fn unpredict(mode: u32, row: &mut [u32], above: &[u32]) {
    match mode {
        1 => with_left(row, above, |near| near.left),
        2 => without_left(row, above, |near| near.top),
        3 => without_left(row, above, |near| near.top_right),
        4 => without_left(row, above, |near| near.top_left),
        5 => with_left(row, above, |near| {
            average(average(near.left, near.top_right), near.top)
        }),
        6 => with_left(row, above, |near| average(near.left, near.top_left)),
        7 => with_left(row, above, |near| average(near.left, near.top)),
        8 => without_left(row, above, |near| average(near.top_left, near.top)),
        9 => without_left(row, above, |near| average(near.top, near.top_right)),
        10 => with_left(row, above, |near| {
            let left = average(near.left, near.top_left);
            average(left, average(near.top, near.top_right))
        }),
        11 => with_left(row, above, Near::closer),
        12 => with_left(row, above, Near::slope),
        13 => with_left(row, above, Near::half_slope),
        // mode 0 and the unused ones
        _ => without_left(row, above, |_| BLACK),
    }
}

#[inline(always)]
fn with_left(row: &mut [u32], above: &[u32], predict: impl Fn(Near) -> u32) {
    let Some((left, row)) = row.split_first_mut() else {
        return;
    };
    let mut left = *left;
    for (px, [top_left, top, top_right]) in row.iter_mut().zip(threes(above)) {
        let near = Near {
            left,
            top_left,
            top,
            top_right,
        };
        left = add_argb(*px, predict(near));
        *px = left;
    }
}

/// For a prediction that does not look at the pixel before, so many are done at once.
#[inline(always)]
fn without_left(row: &mut [u32], above: &[u32], predict: impl Fn(Near) -> u32) {
    let Some((_, row)) = row.split_first_mut() else {
        return;
    };
    for (px, [top_left, top, top_right]) in row.iter_mut().zip(threes(above)) {
        let near = Near {
            left: 0,
            top_left,
            top,
            top_right,
        };
        *px = add_argb(*px, predict(near));
    }
}

/// Each three pixels that follow each other.
#[inline(always)]
fn threes(pixels: &[u32]) -> impl Iterator<Item = [u32; 3]> {
    let from = |at| pixels.get(at..).unwrap_or_default().iter();
    let pairs = from(0).zip(from(1));
    pairs.zip(from(2)).map(|((a, b), c)| [*a, *b, *c])
}

impl Near {
    /// Whichever of left and top is closer to left + top - top left.
    #[inline(always)]
    fn closer(self) -> u32 {
        let [left, top, corner] = [self.left, self.top, self.top_left].map(u32::to_le_bytes);
        let mut to_top = 0;
        let mut to_left = 0;
        for n in 0..4 {
            to_top += u32::from(top[n].abs_diff(corner[n]));
            to_left += u32::from(left[n].abs_diff(corner[n]));
        }
        if to_top < to_left {
            self.left
        } else {
            self.top
        }
    }

    /// Left + top - top left.
    #[inline(always)]
    fn slope(self) -> u32 {
        let [left, top, corner] = [self.left, self.top, self.top_left].map(wide);
        narrow([0, 1, 2, 3].map(|n| left[n] + top[n] - corner[n]))
    }

    /// The average of left and top, and half as far on from top left.
    #[inline(always)]
    fn half_slope(self) -> u32 {
        let [middle, corner] = [average(self.left, self.top), self.top_left].map(wide);
        narrow([0, 1, 2, 3].map(|n| middle[n] + (middle[n] - corner[n]) / 2))
    }
}

#[inline(always)]
fn wide(px: u32) -> [i16; 4] {
    px.to_le_bytes().map(i16::from)
}

#[inline(always)]
fn narrow(channels: [i16; 4]) -> u32 {
    u32::from_le_bytes(channels.map(|value| value.clamp(0, 255).low_u8()))
}

/// Undoes the cross-colour transform in the pixels of a block. `data` tells how much of the green
/// is in the red, and of the green and the red in the blue.
fn uncross(data: u32, pixels: &mut [u32]) {
    let green_to_red = i32::from(data.low_i8());
    let green_to_blue = i32::from((data >> 8).low_i8());
    let red_to_blue = i32::from((data >> 16).low_i8());
    // a byte with its sign, from the top of the pixel
    let signed = |px: u32, up: u32| (px << up).cast_signed() >> 24;
    for px in pixels {
        let green = signed(*px, 16);
        let red = (*px >> 16).wrapping_add(((green_to_red * green) >> 5).cast_unsigned());
        let from_green = (green_to_blue * green) >> 5;
        let from_red = (red_to_blue * signed(red, 24)) >> 5;
        let blue = px.wrapping_add((from_green + from_red).cast_unsigned());
        *px = (*px & 0xFF00_FF00) | (red & 0xFF) << 16 | blue & 0xFF;
    }
}
