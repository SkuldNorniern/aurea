//! The blocks of a tile (6.4 of the specification).

use alloc::vec::Vec;

use super::block::{ACROSS, Cell, DOWN, SPLIT, Size};
use super::chances::{Counts, start, trees};
use super::deblock::{Levels, Rim};
use super::inter::{self, Area, Place, Reference};
use super::intra;
use super::mode::{Block, Reader, Settings};
use super::residual::{Kernel, Room, Source};
use super::sample::Sample;
use super::tables::chances::KEY_PARTITION;
use super::tables::steps::{AC, DC};
use super::transform::{self, add, add_lossless};
use crate::Error;
use crate::common::bool::BoolDecoder;
use crate::common::picture::zeroed;
use crate::common::window::Window;

/// Squares of 64 samples, as a power of two of cells.
const SQUARE: u8 = 3;

/// The steps of the first coefficient and the others, in luma and in chroma, by the segment.
pub(super) type Steps = [[[i32; 2]; 2]; 8];

pub(super) fn steps(settings: &Settings<'_>) -> Steps {
    let header = settings.header;
    let of_depth = usize::from(header.format.depth - 8) / 2;
    let mut steps = Steps::default();
    for (segment, planes) in steps.iter_mut().enumerate() {
        for (plane, steps) in planes.iter_mut().enumerate() {
            let indices = header
                .quantizer
                .indices(&header.segments, segment as u8, plane);
            let [first, others] = indices;
            *steps = [DC[of_depth][first].into(), AC[of_depth][others].into()];
        }
    }
    steps
}

/// What the blocks of all tiles are predicted from and scaled by.
pub(super) struct Shared<'a, S> {
    pub(super) settings: &'a Settings<'a>,
    pub(super) references: &'a [Option<Reference<S>>; 3],
    pub(super) steps: &'a Steps,
    pub(super) levels: &'a Levels,
}

/// The tiles below each other in a column of them.
pub(super) struct Column<'a, S> {
    shared: &'a Shared<'a, S>,
    reader: Reader<'a>,
    planes: [Window<'a, S>; 3],
    rims: Window<'a, Rim>,
    /// Whether the blocks around had coefficients, for each 4 samples of a plane.
    above: [Vec<bool>; 3],
    left: [[bool; 16]; 3],
    /// How the squares around were cut, by cell.
    cut_above: Vec<u8>,
    cut_left: [u8; 8],
    coefficients: Room,
    room: inter::Room<S>,
}

/// A block on one plane.
#[derive(Clone, Copy)]
struct Part {
    plane: usize,
    shifts: (u8, u8),
    /// Where it starts, in samples.
    x: usize,
    y: usize,
    /// Across and down in units of 4 samples, as powers of two.
    units: (u8, u8),
    /// The transform, as a power of two of 4 samples.
    transform: u8,
}

impl Size {
    /// Across and down on a plane in units of 4 samples, as powers of two, of the 8 by 8 samples it
    /// is in when it is small. `None` when that is no size of a block.
    fn on_plane(self, shifts: (u8, u8)) -> Option<(u8, u8)> {
        let (across, down) = self.max(Self::CELL).units();
        let (across, down) = (across - shifts.0, down - shifts.1);
        (across.abs_diff(down) < 2).then_some((across, down))
    }
}

impl Cell {
    /// The transform of its chroma, as a power of two of 4 samples.
    pub(super) fn chroma_transform(&self, shifts: (u8, u8)) -> u8 {
        if self.size.is_small() {
            return 0;
        }
        let (across, down) = self.size.on_plane(shifts).unwrap_or_default();
        self.transform.min(across).min(down)
    }
}

impl<'a, S: Sample> Column<'a, S> {
    /// The tiles of the cells from the first of `columns` to the second.
    pub(super) fn new(
        shared: &'a Shared<'a, S>,
        columns: [usize; 2],
        (cells, rims): (Window<'a, Cell>, Window<'a, Rim>),
        planes: [Window<'a, S>; 3],
    ) -> Result<Self, Error> {
        // whole squares
        let len = (columns[1] - columns[0]).next_multiple_of(8);
        Ok(Self {
            shared,
            reader: Reader {
                settings: shared.settings,
                bools: BoolDecoder::new(&[]),
                counts: Counts::default(),
                cells,
                columns,
                told_above: zeroed(len)?,
                told_left: [false; 8],
            },
            planes,
            rims,
            above: [zeroed(2 * len)?, zeroed(2 * len)?, zeroed(2 * len)?],
            left: [[false; 16]; 3],
            cut_above: zeroed(len)?,
            cut_left: [0; 8],
            coefficients: Room::new(),
            room: inter::Room::new(),
        })
    }

    /// Decodes the tile between two rows of cells.
    pub(super) fn tile(&mut self, data: &'a [u8], rows: [usize; 2]) -> Result<(), Error> {
        self.reader.bools = start(data)?;
        let [first, end] = self.reader.columns;
        for row in (rows[0]..rows[1]).step_by(8) {
            self.left = [[false; 16]; 3];
            self.cut_left = [0; 8];
            self.reader.told_left = [false; 8];
            for column in (first..end).step_by(8) {
                self.square(column, row, SQUARE)?;
            }
        }
        Ok(())
    }

    pub(super) fn into_counts(self) -> Counts {
        self.reader.counts
    }

    /// Decodes a square of `1 << square` cells on each side.
    fn square(&mut self, column: usize, row: usize, square: u8) -> Result<(), Error> {
        let settings = self.shared.settings;
        if column >= settings.columns || row >= settings.rows {
            return Ok(());
        }
        let half = 1 << square >> 1;
        let goes_right = column + half < settings.columns;
        let goes_down = row + half < settings.rows;
        let cut = self.cut(column, row, (square, goes_right, goes_down));
        let size = Size::part(square, cut);
        if square > 0 && cut == SPLIT {
            for (across, down) in [(0, 0), (half, 0), (0, half), (half, half)] {
                self.square(column + across, row + down, square - 1)?;
            }
            return Ok(());
        }
        self.block(column, row, size)?;
        if square > 0 && cut == ACROSS && goes_down {
            self.block(column, row + half, size)?;
        } else if square > 0 && cut == DOWN && goes_right {
            self.block(column + half, row, size)?;
        }
        let (across, down) = size.units();
        let (above, left) = (column - self.reader.columns[0], row % 8);
        self.cut_above[above..above + (1 << square)].fill(15 >> across);
        self.cut_left[left..left + (1 << square)].fill(15 >> down);
        Ok(())
    }

    /// Reads how a square is cut. One that leaves the picture is cut there.
    fn cut(
        &mut self,
        column: usize,
        row: usize,
        (square, goes_right, goes_down): (u8, bool, bool),
    ) -> u8 {
        let settings = self.shared.settings;
        let len = 1 << square;
        let is_cut = |around: &[u8]| {
            let all = around[..len].iter().fold(0, |all, &cut| all | cut);
            usize::from(all >> (3 - square) & 1)
        };
        let above = is_cut(&self.cut_above[column - self.reader.columns[0]..]);
        let left = is_cut(&self.cut_left[row % 8..]);
        let context = 4 * usize::from(square) + 2 * left + above;
        let chances = if settings.header.is_intra() {
            &KEY_PARTITION[context]
        } else {
            &settings.chances.partition[context]
        };
        let bools = &mut self.reader.bools;
        let cut = match (goes_right, goes_down) {
            (true, true) => bools.tree(&trees::PARTITION, chances),
            (true, false) if !bools.get(chances[1]) => ACROSS,
            (false, true) if !bools.get(chances[2]) => DOWN,
            _ => SPLIT,
        };
        self.reader.counts.partition[context][usize::from(cut)] += 1;
        cut
    }

    fn block(&mut self, column: usize, row: usize, size: Size) -> Result<(), Error> {
        let mut block = self.reader.block(column, row, size)?;
        let is_inter = block.cell.is_inter();
        let mut found = false;
        for plane in 0..3 {
            let part = self.part(&block, plane)?;
            if is_inter {
                self.predict(&block, part)?;
            }
            if is_inter && block.cell.skip {
                self.forget(part);
            } else {
                found |= self.transforms(&block, part);
            }
        }
        // such an edge is not smoothed
        block.cell.skip |= is_inter && !size.is_small() && !found;
        self.reader
            .cells
            .fill((column, row), size.cells(), block.cell);
        let shifts = self.shared.settings.header.format.shifts;
        let rim = Rim::new(&block.cell, self.shared.levels, shifts);
        self.rims.fill((column, row), size.cells(), rim);
        Ok(())
    }

    fn part(&self, block: &Block, plane: usize) -> Result<Part, Error> {
        let (shifts, transform) = if plane == 0 {
            ((0, 0), block.cell.transform)
        } else {
            let shifts = self.shared.settings.header.format.shifts;
            (shifts, block.cell.chroma_transform(shifts))
        };
        Ok(Part {
            plane,
            shifts,
            x: (8 * block.column) >> shifts.0,
            y: (8 * block.row) >> shifts.1,
            units: block.cell.size.on_plane(shifts).ok_or(Error::Damaged)?,
            transform,
        })
    }

    /// Samples of a plane that belong to cells, across and down.
    fn end(&self, part: Part) -> (usize, usize) {
        let settings = self.shared.settings;
        (
            (8 * settings.columns) >> part.shifts.0,
            (8 * settings.rows) >> part.shifts.1,
        )
    }

    fn predict(&mut self, block: &Block, part: Part) -> Result<(), Error> {
        let settings = self.shared.settings;
        let place = Place {
            column: block.column,
            row: block.row,
            columns: settings.columns,
            rows: settings.rows,
        };
        let end = self.end(part);
        let whole = (4 << part.units.0, 4 << part.units.1);
        let side = if block.cell.size.is_small() {
            (4, 4)
        } else {
            whole
        };
        let references = block
            .cell
            .references
            .into_iter()
            .filter(|&reference| reference > 0);
        for (at, reference) in references.enumerate() {
            let reference = self.shared.references[reference as usize - 1].as_ref();
            let reference = reference.ok_or(Error::Damaged)?;
            let ways = (0..whole.1).step_by(side.1);
            let places = ways.flat_map(|y| (0..whole.0).step_by(side.0).map(move |x| (x, y)));
            for (number, (x, y)) in places.enumerate() {
                let (x, y) = (part.x + x, part.y + y);
                let area = Area {
                    plane: part.plane,
                    shifts: part.shifts,
                    x,
                    y,
                    width: side.0.min(end.0 - x),
                    height: side.1.min(end.1 - y),
                    part: number,
                };
                inter::predict(
                    &mut self.planes[part.plane],
                    area,
                    (&block.cell, place),
                    (reference, at),
                    settings.header.format.depth,
                    &mut self.room,
                );
            }
        }
        Ok(())
    }

    /// Where a part is in what is kept of the planes around it.
    fn around(&self, part: Part) -> (usize, usize) {
        let first = (8 * self.reader.columns[0]) >> part.shifts.0;
        ((part.x - first) / 4, part.y / 4 % (16 >> part.shifts.1))
    }

    /// Notes that a part has no coefficients.
    fn forget(&mut self, part: Part) {
        let (above, left) = self.around(part);
        self.above[part.plane][above..above + (1 << part.units.0)].fill(false);
        self.left[part.plane][left..left + (1 << part.units.1)].fill(false);
    }

    /// Decodes the transforms of a part, and predicts it when it is from its own picture. Gives
    /// whether there were coefficients.
    fn transforms(&mut self, block: &Block, part: Part) -> bool {
        let step = 1 << part.transform;
        let end = self.end(part);
        let mut any = false;
        let mut number = 0;
        for y in (0..1 << part.units.1).step_by(step) {
            for x in (0..1 << part.units.0).step_by(step) {
                let place = (part.x + 4 * x, part.y + 4 * y);
                let mut found = false;
                if place.0 < end.0 && place.1 < end.1 {
                    if !block.cell.is_inter() {
                        self.predict_intra(block, part, (x, y), number);
                    }
                    found = !block.cell.skip && self.transform(block, part, place, number);
                }
                self.note(part, place, found);
                any |= found;
                number += 1;
            }
        }
        any
    }

    /// Notes whether a transform had coefficients, none for what is not in the picture.
    fn note(&mut self, part: Part, (x, y): (usize, usize), found: bool) {
        let (above, left) = self.around(Part { x, y, ..part });
        let (across, down) = self.end(part);
        let step = 1 << part.transform;
        let within = |at: usize, end: usize| step.min(end.saturating_sub(at) / 4);
        let above = &mut self.above[part.plane][above..above + step];
        let (inside, outside) = above.split_at_mut(within(x, across));
        inside.fill(found);
        outside.fill(false);
        let left = &mut self.left[part.plane][left..left + step];
        let (inside, outside) = left.split_at_mut(within(y, down));
        inside.fill(found);
        outside.fill(false);
    }

    fn predict_intra(&mut self, block: &Block, part: Part, (x, y): (usize, usize), number: usize) {
        let mode = if part.plane > 0 {
            block.chroma
        } else if block.cell.size.is_small() {
            block.cell.modes[number]
        } else {
            block.cell.mode
        };
        let step = 1 << part.transform;
        let target = intra::Target {
            x: part.x + 4 * x,
            y: part.y + 4 * y,
            side: 4 * step,
            has_above: block.row > 0 || y > 0,
            has_left: block.column > self.reader.columns[0] || x > 0,
            goes_on: part.transform == 0 && x + step < 1 << part.units.0,
            size: self.end(part),
            depth: self.shared.settings.header.format.depth,
        };
        intra::predict(&mut self.planes[part.plane], target, mode);
    }

    /// Reads the coefficients of a transform and adds them, if there are any.
    fn transform(
        &mut self,
        block: &Block,
        part: Part,
        (x, y): (usize, usize),
        number: usize,
    ) -> bool {
        let header = self.shared.settings.header;
        let lossless = header.quantizer.is_lossless();
        let is_inter = block.cell.is_inter();
        let kernel = match part.transform {
            _ if part.plane > 0 || lossless => Kernel::default(),
            0 if is_inter => Kernel::default(),
            0 if block.cell.size.is_small() => Kernel::of(block.cell.modes[number]),
            3 => Kernel::default(),
            _ => Kernel::of(block.cell.mode),
        };
        let step = 1 << part.transform;
        let (above, left) = self.around(Part { x, y, ..part });
        let above = self.above[part.plane][above..above + step].contains(&true);
        let left = self.left[part.plane][left..left + step].contains(&true);
        let (size, chroma) = (usize::from(part.transform), usize::from(part.plane > 0));
        let depth = header.format.depth;
        let mut source = Source {
            bools: &mut self.reader.bools,
            chances: &self.shared.settings.chances.coefficients[size][chroma]
                [usize::from(is_inter)],
            counts: &mut self.reader.counts.tokens[size][chroma][usize::from(is_inter)],
            depth,
        };
        let extent = source.read(
            (part.transform, kernel),
            usize::from(above) + usize::from(left),
            self.shared.steps[usize::from(block.cell.segment)][chroma],
            &mut self.coefficients,
        );
        if extent.count == 0 {
            return false;
        }
        let target = transform::Target {
            x,
            y,
            size: part.transform,
            depth,
        };
        let plane = &mut self.planes[part.plane];
        let values = &mut self.coefficients.values;
        if lossless {
            add_lossless(plane, target, values);
        } else {
            add(plane, target, kernel, extent, values);
        }
        true
    }
}
