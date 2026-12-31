//! Blocks of few colours: their palettes and which colour each sample has (5.11.46, 5.11.49 and
//! 5.11.50 of the specification).

use alloc::boxed::Box;
use alloc::vec::Vec;

use super::block::Current;
use super::cdf::Modes;
use super::frame::Settings;
use super::mode::Mode;
use super::symbols::Symbols;
use super::tile::Tile;
use crate::Error;
use crate::common::picture::filled;
use crate::common::sample::Sample;

/// Samples across the largest block with a palette.
const SIDE: usize = 64;

type Colors = [u16; 8];

/// The palettes of the block, and those around it for the next ones to take colours from.
pub(super) struct Palettes {
    /// Of Y, Cb and Cr.
    colors: [Colors; 3],
    /// Of Y and Cb, for each 4 samples across the frame.
    above: Vec<[Colors; 2]>,
    /// For each 4 samples down the superblock.
    left: [[Colors; 2]; 32],
    /// Which colour each sample of luma has, then of chroma, in rows of 64.
    maps: [Box<[u8]>; 2],
}

impl Palettes {
    pub(super) fn new(settings: &Settings) -> Result<Self, Error> {
        let used = settings.header.screen_content;
        let map = || filled(if used { SIDE * SIDE } else { 0 }, 0).map(Vec::into_boxed_slice);
        Ok(Self {
            colors: Default::default(),
            above: filled(if used { settings.columns } else { 0 }, Default::default())?,
            left: Default::default(),
            maps: [map()?, map()?],
        })
    }

    /// Keeps the colours of the block for those after it.
    pub(super) fn keep(&mut self, current: &Current) {
        if current.palettes == [0; 2] {
            return;
        }
        let colors = [self.colors[0], self.colors[1]];
        let end = (current.column + current.block.columns()).min(self.above.len());
        self.above[current.column..end].fill(colors);
        let row = current.row & 31;
        self.left[row..row + current.block.rows()].fill(colors);
    }

    /// The palettes of the block that was just read.
    pub(super) fn palette(&self, current: &Current) -> Palette {
        let len = SIDE * 4 * current.block.rows();
        let map = |at: usize| match current.palettes[at] {
            0 => Vec::new(),
            _ => self.maps[at][..len].to_vec(),
        };
        Palette {
            colors: self.colors,
            maps: [map(0), map(1)],
        }
    }
}

/// The colours of a block, and which one each sample has.
pub(super) struct Palette {
    colors: [Colors; 3],
    maps: [Vec<u8>; 2],
}

impl Palette {
    /// The colours of samples of a row, `x` and `y` in the block.
    pub(super) fn row<S: Sample>(&self, plane: usize, (x, y): (usize, usize), out: &mut [S]) {
        let colors = self.colors[plane].map(|color| S::of(color.into()));
        let map = &self.maps[usize::from(plane > 0)][y * SIDE + x..];
        for (out, &color) in out.iter_mut().zip(map) {
            *out = colors[usize::from(color & 7)];
        }
    }
}

impl Tile<'_> {
    pub(super) fn read_palettes(&mut self, current: &mut Current) {
        let depth = u32::from(self.settings.sequence.depth);
        let block = current.block;
        let size = usize::from(block.across + block.down) - 2;
        if current.modes[0] == Mode::Dc {
            let near = self.neighbours(current);
            let context = near.iter().flatten().filter(|cell| cell.palettes[0] > 0);
            let context = context.count();
            let (modes, symbols) = (&mut self.modes, &mut self.symbols);
            if symbols.flag(&mut modes.has_palette_luma[size][context]) {
                let count = symbols.read(&mut modes.palette_size_luma[size]) + 2;
                current.palettes[0] = count as u8;
                self.read_colors(current, 0, count, depth);
            }
        }
        if current.chroma && current.modes[1] == Mode::Dc {
            let context = usize::from(current.palettes[0] > 0);
            let (modes, symbols) = (&mut self.modes, &mut self.symbols);
            if symbols.flag(&mut modes.has_palette_chroma[context]) {
                let count = symbols.read(&mut modes.palette_size_chroma[size]) + 2;
                current.palettes[1] = count as u8;
                self.read_colors(current, 1, count, depth);
                self.read_cr(count, depth);
            }
        }
    }

    /// Reads the colours of Y or Cb: some of the neighbours', then new ones, each above the last.
    fn read_colors(&mut self, current: &Current, plane: usize, count: usize, depth: u32) {
        let (known, known_count) = self.known_colors(current, plane);
        let symbols = &mut self.symbols;
        let colors = &mut self.palettes.colors[plane];
        let mut at = 0;
        for &color in &known[..known_count] {
            if at < count && symbols.bit() {
                colors[at] = color;
                at += 1;
            }
        }
        if at < count {
            colors[at] = symbols.bits(depth) as u16;
            at += 1;
        }
        if at < count {
            // no color of luma is there twice
            let least = u32::from(plane == 0);
            let end = 1 << depth;
            let mut bits = depth - 3 + symbols.bits(2);
            for at in at..count {
                let color = u32::from(colors[at - 1]) + symbols.bits(bits) + least;
                let color = color.min(end - 1);
                colors[at] = color as u16;
                let range = end - color - least;
                bits = bits.min(range.max(1).next_power_of_two().ilog2());
            }
        }
        colors[..count].sort_unstable();
    }

    fn read_cr(&mut self, count: usize, depth: u32) {
        let symbols = &mut self.symbols;
        let colors = &mut self.palettes.colors[2][..count];
        if !symbols.bit() {
            for color in colors {
                *color = symbols.bits(depth) as u16;
            }
            return;
        }
        let bits = depth - 4 + symbols.bits(2);
        let mut color = symbols.bits(depth) as i32;
        colors[0] = color as u16;
        for out in &mut colors[1..] {
            let change = symbols.bits(bits) as i32;
            if change != 0 {
                color += if symbols.bit() { -change } else { change };
            }
            color &= (1 << depth) - 1;
            *out = color as u16;
        }
    }

    /// The colours above and at the left, each once, the lowest first.
    fn known_colors(&self, current: &Current, plane: usize) -> ([u16; 16], usize) {
        let [above, left] = self
            .neighbours(current)
            .map(|cell| cell.map_or(0, |cell| usize::from(cell.palettes[plane])));
        // not from another row of 64 samples
        let above = if current.row.is_multiple_of(16) {
            0
        } else {
            above
        };
        let mut known = [0; 16];
        if above + left == 0 {
            return (known, 0);
        }
        let palettes = &self.palettes;
        known[..above].copy_from_slice(&palettes.above[current.column][plane][..above]);
        known[above..above + left].copy_from_slice(&palettes.left[current.row & 31][plane][..left]);
        known[..above + left].sort_unstable();
        let mut count = 0;
        for at in 0..above + left {
            if count == 0 || known[at] != known[count - 1] {
                known[count] = known[at];
                count += 1;
            }
        }
        (known, count)
    }

    /// Reads which colour each sample has.
    pub(super) fn read_palette_maps(&mut self, current: &Current) {
        let block = current.block;
        for plane in 0..2 {
            let colors = usize::from(current.palettes[plane]);
            if colors == 0 {
                continue;
            }
            let (across, down) = self.settings.shifts(plane);
            // chroma of 4 samples a side at least
            let side = |units: usize, whole: usize, shift: u8| {
                let more = if (4 * units) >> shift < 4 { 2 } else { 0 };
                let seen = units.min(whole);
                [((4 * units) >> shift) + more, ((4 * seen) >> shift) + more]
            };
            let map = Map {
                width: side(
                    block.columns(),
                    self.settings.columns - current.column,
                    across,
                ),
                height: side(block.rows(), self.settings.rows - current.row, down),
                colors,
            };
            map.read(
                &mut self.symbols,
                &mut self.modes,
                plane > 0,
                &mut self.palettes.maps[plane],
            );
        }
        if current.palettes != [0; 2] {
            self.strip.palettes.push(self.palettes.palette(current));
        }
    }
}

/// The samples of a block, all of them and those in the frame.
struct Map {
    width: [usize; 2],
    height: [usize; 2],
    colors: usize,
}

impl Map {
    fn read(&self, symbols: &mut Symbols<'_>, modes: &mut Modes, chroma: bool, map: &mut [u8]) {
        let cdfs = if chroma {
            &mut modes.palette_chroma[self.colors - 2]
        } else {
            &mut modes.palette_luma[self.colors - 2]
        };
        let ([width, seen_width], [height, seen_height]) = (self.width, self.height);
        map[0] = symbols.below(self.colors as u32) as u8;
        // along diagonals, from the top right
        for diagonal in 1..seen_width + seen_height - 1 {
            let first = (diagonal + 1).saturating_sub(seen_height);
            for x in (first..=diagonal.min(seen_width - 1)).rev() {
                let at = (diagonal - x) * SIDE + x;
                let (order, context) = near(map, at, x > 0, diagonal > x);
                let read = symbols.read_any(&mut cdfs[context][..=self.colors]);
                map[at] = order[read];
            }
        }
        for row in map.as_chunks_mut::<SIDE>().0.iter_mut().take(seen_height) {
            let last = row[seen_width - 1];
            row[seen_width..width].fill(last);
        }
        for y in seen_height..height {
            map.copy_within((seen_height - 1) * SIDE..seen_height * SIDE, y * SIDE);
        }
    }
}

/// The colours, those around a sample first, and which statistics tell its own.
fn near(map: &[u8], at: usize, has_left: bool, has_above: bool) -> ([u8; 8], usize) {
    let mut scores = [0_u8; 8];
    let mut add = |at: usize, score| scores[usize::from(map[at] & 7)] += score;
    if has_left {
        add(at - 1, 2);
    }
    if has_left && has_above {
        add(at - SIDE - 1, 1);
    }
    if has_above {
        add(at - SIDE, 2);
    }
    let mut order = [0, 1, 2, 3, 4, 5, 6, 7];
    let mut context = 0;
    for first in 0..3 {
        // the first of those with the most
        let mut best = first;
        for at in first + 1..8 {
            if scores[at] > scores[best] {
                best = at;
            }
        }
        scores[first..=best].rotate_right(1);
        order[first..=best].rotate_right(1);
        context += usize::from(scores[first]) * [1, 2, 2][first];
    }
    // by how they agree: 2 for one, 5 for all three apart, 6, 7 and 8 for more alike
    let context = [0, 0, 0, 0, 0, 4, 3, 2, 1][context.min(8)];
    (order, context)
}
