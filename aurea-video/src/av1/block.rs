//! Reads a block: how it is predicted and transformed (5.11.5 to 5.11.17 and 5.11.42 to 5.11.45 of
//! the specification).

use super::Layout;
use super::cdf::Modes;
use super::frame::Cell;
use super::inter::Inter;
use super::mode::Mode;
use super::sizes::{Block, Transform};
use super::symbols::Symbols;
use super::tile::Tile;
use crate::Error;

/// The block that is decoded.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Current {
    pub(super) column: usize,
    pub(super) row: usize,
    pub(super) block: Block,
    /// Whether it has the chroma of its samples, and maybe of smaller blocks before it.
    pub(super) chroma: bool,
    /// Whether there are blocks above and at the left, for luma, then chroma.
    pub(super) above: [bool; 2],
    pub(super) left: [bool; 2],
    pub(super) skip: bool,
    pub(super) segment: u8,
    /// Whether that is the one the frame before had there.
    from_before: bool,
    pub(super) lossless: bool,
    pub(super) copied: bool,
    /// How it is, when it is copied.
    pub(super) inter: Inter,
    /// Of luma, then chroma.
    pub(super) modes: [Mode; 2],
    /// Steps of 3 degrees from the mode's angle.
    pub(super) angles: [i8; 2],
    /// Which filter predicts luma from what was just predicted.
    pub(super) recursive: Option<u8>,
    /// How much of luma Cb and Cr have, in eighths.
    pub(super) from_luma: [i8; 2],
    /// Colours of the palettes, 0 without.
    pub(super) palettes: [u8; 2],
    pub(super) transform: Transform,
}

impl Current {
    /// Whether it needs no samples of its own frame.
    pub(super) fn is_free(&self) -> bool {
        self.inter.references[0] > 0 && !self.inter.is_blended_with_intra()
    }

    /// What it leaves for others. `filter` is added to the loop filter's levels.
    fn cell(&self, filter: [i8; 4]) -> Cell {
        let inter = &self.inter;
        Cell {
            known: true,
            block: self.block,
            skip: self.skip,
            copied: self.copied,
            segment: self.segment,
            from_before: self.from_before,
            luma_mode: self.modes[0],
            chroma_mode: self.modes[1],
            palettes: self.palettes,
            transform: Transform::T4,
            filter,
            references: inter.references,
            vectors: inter.vectors,
            filters: inter.filters,
            global: inter.global,
            new: inter.new,
            silent: inter.silent,
            masked: inter.masked,
            even: inter.even,
        }
    }
}

impl Tile<'_> {
    pub(super) fn read_block(
        &mut self,
        column: usize,
        row: usize,
        block: Block,
    ) -> Result<(), Error> {
        if self.settings.sequence.layout == Layout::Yuv422 && block.down > block.across {
            // its chroma would have no size there is
            return Err(Error::Damaged);
        }
        let mut current = self.place(column, row, block);
        self.read_modes(&mut current);
        let current = &mut current;
        self.palettes.keep(current);
        self.read_palette_maps(current);
        let size = (block.columns(), block.rows());
        let cell = current.cell(self.filter);
        self.frame.cells.fill((column, row), size, cell);
        self.read_transforms(current);
        if current.skip {
            self.clear_edges(current);
        }
        self.read_residual(current)
    }

    fn place(&self, column: usize, row: usize, block: Block) -> Current {
        let (across, down) = self.settings.shifts(1);
        // the first of two blocks that share their chroma leaves it to the other
        let narrow = across > 0 && block.across == 0;
        let low = down > 0 && block.down == 0;
        let chroma = self.settings.planes() > 1
            && !(narrow && column.is_multiple_of(2))
            && !(low && row.is_multiple_of(2));
        let above = row > self.rows[0];
        let left = column > self.columns[0];
        Current {
            column,
            row,
            block,
            chroma,
            above: [above, row > self.rows[0] + usize::from(low)],
            left: [left, column > self.columns[0] + usize::from(narrow)],
            ..Current::default()
        }
    }

    /// The cells above and at the left.
    pub(super) fn neighbours(&self, current: &Current) -> [Option<&Cell>; 2] {
        let cells = &self.frame.cells;
        let (column, row) = (current.column, current.row);
        [
            current.above[0].then(|| cells.at(column, row - 1)),
            current.left[0].then(|| cells.at(column - 1, row)),
        ]
    }

    fn read_modes(&mut self, current: &mut Current) {
        let header = &self.settings.header;
        if !header.is_intra() {
            self.read_modes_inter(current);
            return;
        }
        let before_skip = header.segments.before_skip;
        if before_skip {
            self.read_segment(current);
        }
        self.read_skip(current);
        if !before_skip {
            self.read_segment(current);
        }
        self.read_settings(current);
        if header.block_copy && self.symbols.flag(&mut self.modes.copy) {
            current.copied = true;
            current.inter.vectors[0] = self.read_own_vector(current);
        } else {
            let [above, left] = self
                .neighbours(current)
                .map(|cell| cell.map_or(0, |cell| cell.luma_mode.context()));
            let mode = self.symbols.read(&mut self.modes.luma_mode[above][left]);
            self.read_prediction(current, Mode::ALL[mode]);
        }
    }

    /// The same in a frame that is predicted from others.
    fn read_modes_inter(&mut self, current: &mut Current) {
        self.read_segment_inter(current, true);
        self.read_silent(current);
        if current.inter.silent {
            current.skip = true;
        } else {
            self.read_skip(current);
        }
        if !self.settings.header.segments.before_skip {
            self.read_segment_inter(current, false);
        }
        self.read_settings(current);
        current.copied = self.read_is_copied(current);
        if current.copied {
            self.read_inter(current);
        } else {
            let group = usize::from(current.block.group());
            let mode = self.symbols.read(&mut self.moves.mode[group]);
            self.read_prediction(current, Mode::ALL[mode]);
        }
    }

    fn read_skip(&mut self, current: &mut Current) {
        let segments = &self.settings.header.segments;
        current.skip = if segments.before_skip && segments.all[usize::from(current.segment)].skip {
            true
        } else {
            let near = self.neighbours(current);
            let context = near.iter().flatten().filter(|cell| cell.skip).count();
            self.symbols.flag(&mut self.modes.skip[context])
        };
    }

    /// Reads what differs from the frame's settings.
    fn read_settings(&mut self, current: &mut Current) {
        let segments = &self.settings.header.segments;
        current.lossless = segments.all[usize::from(current.segment)].lossless;
        self.read_directional(current);
        self.read_changes(current);
    }

    /// Reads the segment in a frame that is predicted from others, before or after whether the
    /// block is skipped.
    fn read_segment_inter(&mut self, current: &mut Current, early: bool) {
        let segments = &self.settings.header.segments;
        if !segments.enabled {
            return;
        }
        let likely = self.segment_before(current);
        if !segments.told {
            current.segment = likely;
            return;
        }
        if early && !segments.before_skip {
            return;
        }
        if segments.from_before && !current.skip {
            let near = self.neighbours(current);
            let context = near.iter().flatten().filter(|cell| cell.from_before);
            let cdf = &mut self.moves.segment_predicted[context.count()];
            current.from_before = self.symbols.flag(cdf);
            if current.from_before {
                current.segment = likely;
                return;
            }
        }
        self.read_segment(current);
    }

    /// The segment the frame before had there, the lowest one.
    fn segment_before(&self, current: &Current) -> u8 {
        let Some(before) = &self.settings.segments else {
            return 0;
        };
        let end = (current.column + current.block.columns()).min(before.columns);
        let rows = before.values.chunks_exact(before.columns);
        let rows = rows.skip(current.row).take(current.block.rows());
        let segments = rows.flat_map(|row| &row[current.column..end]);
        segments.min().copied().unwrap_or(0)
    }

    fn read_segment(&mut self, current: &mut Current) {
        let segments = &self.settings.header.segments;
        if !segments.enabled {
            return;
        }
        let [above, left] = self
            .neighbours(current)
            .map(|cell| cell.map(|cell| cell.segment));
        let corner = above.and(left).map(|_| {
            let cells = &self.frame.cells;
            cells.at(current.column - 1, current.row - 1).segment
        });
        let likely = match (above, left) {
            (Some(above), Some(left)) if corner != Some(above) => left,
            (Some(above), _) => above,
            (None, left) => left.unwrap_or(0),
        };
        current.segment = likely;
        if current.skip {
            return;
        }
        let context = if corner.is_none() {
            0
        } else if corner == above && corner == left {
            2
        } else {
            usize::from(corner == above || corner == left || above == left)
        };
        let read = self.symbols.read(&mut self.modes.segment[context]) as u8;
        let segment = around(read, likely, segments.used);
        current.segment = segment.min(segments.used - 1);
    }

    /// Reads which directional filter the 64 by 64 samples of the block take, once.
    fn read_directional(&mut self, current: &Current) {
        let Some(cdef) = &self.settings.header.cdef else {
            return;
        };
        let at = (current.column / 16, current.row / 16);
        let directional = &mut self.frame.directional;
        if current.skip || directional.at(at.0, at.1).is_some() {
            return;
        }
        let read = self.symbols.bits(cdef.bits) as u8;
        let block = current.block;
        let size = (block.columns().div_ceil(16), block.rows().div_ceil(16));
        directional.fill(at, size, Some(read));
    }

    /// Reads changes of the quantizer and the loop filter, once in a superblock.
    fn read_changes(&mut self, current: &Current) {
        let deltas = &self.settings.header.deltas;
        let whole = current.block == self.settings.superblock();
        if !self.changes || (whole && current.skip) {
            self.changes = false;
            return;
        }
        self.changes = false;
        let (modes, symbols) = (&mut self.modes, &mut self.symbols);
        let mut change = |cdf: &mut [u16; 5]| {
            const ESCAPE: usize = 3;
            let mut size = symbols.read(cdf) as i32;
            if size == ESCAPE as i32 {
                let bits = symbols.bits(3) + 1;
                size = symbols.bits(bits) as i32 + (1 << bits) + 1;
            }
            if size > 0 && symbols.bit() {
                -size
            } else {
                size
            }
        };
        if let Some(step) = deltas.quantizer {
            let quantizer = i32::from(self.quantizer) + (change(&mut modes.delta_q) << step);
            self.quantizer = quantizer.clamp(1, 255) as u8;
        }
        let Some(step) = deltas.filter else {
            return;
        };
        let count = match (deltas.filter_multi, self.settings.planes()) {
            (false, _) => 1,
            (true, 1) => 2,
            _ => 4,
        };
        for at in 0..count {
            let cdf = if deltas.filter_multi {
                &mut modes.delta_filters[at]
            } else {
                &mut modes.delta_filter
            };
            let level = i32::from(self.filter[at]) + (change(cdf) << step);
            self.filter[at] = level.clamp(-63, 63) as i8;
        }
    }

    /// Reads how a block is predicted from the samples around it, after the mode of its luma.
    fn read_prediction(&mut self, current: &mut Current, luma: Mode) {
        let block = current.block;
        let (modes, symbols) = (&mut self.modes, &mut self.symbols);
        current.modes[0] = luma;
        current.angles[0] = read_angle(symbols, modes, block, luma);
        if current.chroma {
            let small = if current.lossless {
                block.on_plane(self.settings.shifts(1)) == Block::square(0)
            } else {
                block.longest() < 4
            };
            let chroma = Mode::ALL[if small {
                symbols.read(&mut modes.chroma_mode[luma as usize])
            } else {
                symbols.read(&mut modes.chroma_mode_large[luma as usize])
            }];
            current.modes[1] = chroma;
            if chroma == Mode::FromLuma {
                current.from_luma = read_from_luma(symbols, modes);
            }
            current.angles[1] = read_angle(symbols, modes, block, chroma);
        }
        if self.settings.header.screen_content && block.is_large() && block.longest() < 5 {
            self.read_palettes(current);
        }
        if self.settings.sequence.recursive_intra
            && luma == Mode::Dc
            && current.palettes[0] == 0
            && block.longest() < 4
        {
            let (modes, symbols) = (&mut self.modes, &mut self.symbols);
            if symbols.flag(&mut modes.recursive[block.number()]) {
                current.recursive = Some(symbols.read(&mut modes.recursive_mode) as u8);
            }
        }
    }

    /// Reads the sizes of the block's transforms.
    fn read_transforms(&mut self, current: &mut Current) {
        let largest = current.block.transform();
        let tells = self.settings.header.select_transforms && current.block.longest() > 0;
        current.transform = largest;
        if current.lossless {
            current.transform = Transform::T4;
        } else if tells && current.copied && !current.skip {
            self.read_transform_trees(current, largest);
            return;
        } else if tells && !current.copied {
            for _ in 0..self.read_depth(current, largest) {
                current.transform = current.transform.split();
            }
        }
        self.put_transform(
            current.column,
            current.row,
            current.block,
            current.transform,
        );
    }

    fn put_transform(&mut self, column: usize, row: usize, block: Block, transform: Transform) {
        let cells = &mut self.frame.cells;
        for row in cells.below_mut(column, row).take(block.rows()) {
            for cell in row.iter_mut().take(block.columns()) {
                cell.transform = transform;
            }
        }
    }

    /// Reads how often the largest transform is cut.
    fn read_depth(&mut self, current: &Current, largest: Transform) -> usize {
        let [above, left] = self.neighbours(current);
        let above = above.is_some_and(|cell| {
            let width = if cell.copied {
                cell.block.across
            } else {
                cell.transform.across
            };
            width >= largest.across
        });
        let left = left.is_some_and(|cell| {
            let height = if cell.copied {
                cell.block.down
            } else {
                cell.transform.down
            };
            height >= largest.down
        });
        let context = usize::from(above) + usize::from(left);
        let (modes, symbols) = (&mut self.modes, &mut self.symbols);
        match largest.longest() {
            1 => symbols.read(&mut modes.transform_8[context]),
            size => symbols.read(&mut modes.transform[usize::from(size) - 2][context]),
        }
    }

    /// Reads the transforms of a copied block, each cut on its own.
    fn read_transform_trees(&mut self, current: &Current, largest: Transform) {
        let block = current.block;
        for row in (0..block.rows()).step_by(largest.rows()) {
            for column in (0..block.columns()).step_by(largest.columns()) {
                let at = (current.column + column, current.row + row);
                self.read_transform_tree(current, at, largest, 0);
            }
        }
    }

    fn read_transform_tree(
        &mut self,
        current: &Current,
        (column, row): (usize, usize),
        transform: Transform,
        depth: u8,
    ) {
        const DEEPEST: u8 = 2;
        if row >= self.settings.rows || column >= self.settings.columns {
            return;
        }
        let split = transform != Transform::T4 && depth < DEEPEST && {
            let context = self.split_context(current, (column, row), transform);
            self.symbols.flag(&mut self.modes.transform_split[context])
        };
        if !split {
            let block = Block::new(transform.across, transform.down);
            self.put_transform(column, row, block, transform);
            return;
        }
        let smaller = transform.split();
        for down in (0..transform.rows()).step_by(smaller.rows()) {
            for across in (0..transform.columns()).step_by(smaller.columns()) {
                let at = (column + across, row + down);
                self.read_transform_tree(current, at, smaller, depth + 1);
            }
        }
    }

    fn split_context(
        &self,
        current: &Current,
        (column, row): (usize, usize),
        transform: Transform,
    ) -> usize {
        const LARGEST: u8 = 4;
        let cells = &self.frame.cells;
        let whole = |cell: &Cell, own: bool| !own && cell.skip && cell.copied;
        let above = if row == current.row && !current.above[0] {
            LARGEST
        } else {
            let cell = cells.at(column, row - 1);
            if whole(cell, row > current.row) {
                cell.block.across
            } else {
                cell.transform.across
            }
        };
        let left = if column == current.column && !current.left[0] {
            LARGEST
        } else {
            let cell = cells.at(column - 1, row);
            if whole(cell, column > current.column) {
                cell.block.down
            } else {
                cell.transform.down
            }
        };
        let largest = current.block.longest().min(LARGEST);
        usize::from(transform.longest() != largest) * 3
            + usize::from(LARGEST - largest) * 6
            + usize::from(above < transform.across)
            + usize::from(left < transform.down)
    }

    /// A block without coefficients leaves none at its edges.
    fn clear_edges(&mut self, current: &Current) {
        let block = current.block;
        let planes = if current.chroma { 3 } else { 1 };
        for plane in 0..planes {
            let (across, down) = self.settings.shifts(plane);
            let size = block.on_plane((across, down));
            let column = current.column >> across;
            let row = (current.row & 31) >> down;
            self.above[plane][column..][..size.columns()].fill(0);
            self.left[plane][row..][..size.rows()].fill(0);
        }
    }
}

/// Reads the steps from the angle of a mode that has one.
fn read_angle(symbols: &mut Symbols<'_>, modes: &mut Modes, block: Block, mode: Mode) -> i8 {
    if block.is_large() && mode.angle().is_some() {
        symbols.read(&mut modes.angle[mode as usize - 1]) as i8 - 3
    } else {
        0
    }
}

/// Reads how much of luma Cb and Cr have.
fn read_from_luma(symbols: &mut Symbols<'_>, modes: &mut Modes) -> [i8; 2] {
    // 0 none, 1 less, 2 more
    let signs = symbols.read(&mut modes.cfl_signs) + 1;
    let (cb, cr) = (signs / 3, signs % 3);
    let mut read = |sign: usize, other: usize| {
        if sign == 0 {
            return 0;
        }
        let size = symbols.read(&mut modes.cfl_alpha[(sign - 1) * 3 + other]) as i8 + 1;
        if sign == 1 { -size } else { size }
    };
    [read(cb, cr), read(cr, cb)]
}

/// The segment that differs from the `likely` one by `read`, of `count`: first those around it.
fn around(read: u8, likely: u8, count: u8) -> u8 {
    if likely == 0 {
        return read;
    }
    if likely >= count - 1 {
        return (count - 1).saturating_sub(read);
    }
    let near = 2 * likely.min(count - likely - 1);
    if read <= near {
        if read & 1 == 1 {
            likely + read.div_ceil(2)
        } else {
            likely - read / 2
        }
    } else if 2 * likely < count {
        read
    } else {
        count.saturating_sub(read + 1)
    }
}
