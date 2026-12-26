//! What is known about a frame while its tiles are decoded.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::{self, Vec};

use super::Layout;
use super::cdf::Statistics;
use super::crew::threads;
use super::header::{FrameHeader, SLOTS, Tiles};
use super::inter::field::{Path, field};
use super::inter::{Scale, Source, Vector};
use super::mode::Mode;
use super::picture::{Plane, filled};
use super::quantize::Weights;
use super::reference::Reference;
use super::sequence::Sequence;
use super::sizes::{Block, Transform};
use super::window::Window;
use crate::Error;

/// What the headers tell.
#[derive(Debug)]
pub(super) struct Settings {
    pub(super) sequence: Sequence,
    pub(super) header: FrameHeader,
    /// Units of 4 samples across, always even.
    pub(super) columns: usize,
    pub(super) rows: usize,
    /// What the steps of each plane are weighed by.
    pub(super) weights: [Option<Box<Weights>>; 3],
    /// How many threads work on the frame.
    pub(super) threads: usize,
    /// What its tiles start from.
    pub(super) statistics: Arc<Statistics>,
    /// The segments of the frame it starts from, `None` when all are 0.
    pub(super) segments: Option<Arc<Grid<u8>>>,
    /// The seven it is predicted from, and how much larger they are.
    references: Vec<(Arc<Reference>, Option<Scale>)>,
    /// The paths of blocks in the references that go through it, when they are used.
    pub(super) field: Option<Grid<Path>>,
}

impl Settings {
    /// `kept` are the frames it may be predicted from.
    pub(super) fn new(
        sequence: Sequence,
        header: FrameHeader,
        kept: &[Option<Arc<Reference>>; SLOTS],
        most_threads: usize,
    ) -> Result<Self, Error> {
        let kept = |slot: u8| kept[usize::from(slot)].as_ref().ok_or(Error::Damaged);
        let mut references = Vec::new();
        if !header.is_intra() {
            for &slot in &header.references {
                let reference = Arc::clone(kept(slot)?);
                let other = &reference.sequence;
                if (other.layout, other.depth) != (sequence.layout, sequence.depth) {
                    return Err(Error::Damaged);
                }
                let scale = Scale::new(header.size, reference.header.size)?;
                references.push((reference, scale));
            }
        }
        let primary = header.primary.map(kept).transpose()?;
        let size = header.size;
        let pixels = u64::from(size.coded_width) * u64::from(size.height);
        let units = |pixels: u32| 2 * pixels.div_ceil(8) as usize;
        let (columns, rows) = (units(size.coded_width), units(size.height));
        let before = primary.and_then(|primary| primary.segments.as_ref());
        let before = before.filter(|before| (before.columns, before.rows()) == (columns, rows));
        let field = if header.motion.from_references {
            let paths = field(&header, &references, sequence.clock, (columns, rows))?;
            Some(paths)
        } else {
            None
        };
        Ok(Self {
            columns,
            rows,
            weights: [0, 1, 2].map(|plane| {
                let levels = header.quantizer.matrices?;
                Weights::new(levels[plane], plane)
            }),
            threads: threads(pixels).min(most_threads),
            statistics: primary.map_or_else(
                || Statistics::first(header.quantizer.base),
                |primary| Arc::clone(&primary.statistics),
            ),
            segments: before.filter(|_| header.segments.enabled).cloned(),
            references,
            field,
            sequence,
            header,
        })
    }

    /// How many frames before this one a reference is shown.
    pub(super) fn since(&self, reference: i8) -> i32 {
        let order = self.order(reference);
        self.sequence.clock.distance(self.header.order, order)
    }

    /// Whether a reference is shown after this one.
    pub(super) fn is_later(&self, reference: i8) -> bool {
        let order = self.order(reference);
        self.sequence.clock.distance(order, self.header.order) > 0
    }

    fn order(&self, reference: i8) -> u8 {
        let own = self.header.order;
        let at = usize::try_from(reference).ok().filter(|&at| at > 0);
        at.map_or(own, |at| self.header.orders[at])
    }

    fn reference(&self, reference: i8) -> Option<&(Arc<Reference>, Option<Scale>)> {
        self.references.get(usize::try_from(reference - 1).ok()?)
    }

    /// How much larger a reference is, `None` when it is not.
    pub(super) fn scale(&self, reference: i8) -> Option<Scale> {
        self.reference(reference)?.1
    }

    /// The samples of a reference.
    pub(super) fn source(&self, reference: i8, plane: usize) -> Option<Source<'_>> {
        let (reference, _) = self.reference(reference)?;
        let (width, height) = reference.size(plane);
        Some(Source {
            plane: &reference.planes[plane],
            width,
            height,
        })
    }

    pub(super) fn planes(&self) -> usize {
        self.sequence.layout.planes()
    }

    /// How much less samples `plane` has, across and down, as powers of two.
    #[inline(always)]
    pub(super) fn shifts(&self, plane: usize) -> (u8, u8) {
        if plane == 0 {
            (0, 0)
        } else {
            self.sequence.layout.shifts()
        }
    }

    /// Units of 4 samples in `plane`.
    pub(super) fn units(&self, plane: usize) -> (usize, usize) {
        let (across, down) = self.shifts(plane);
        (self.columns >> across, self.rows >> down)
    }

    /// The largest sample.
    pub(super) fn most(&self) -> i32 {
        (1 << self.sequence.depth) - 1
    }

    /// The samples `plane` shows, in the width it is coded in.
    pub(super) fn coded_size(&self, plane: usize) -> (usize, usize) {
        let size = self.header.size;
        self.plane_size(plane, size.coded_width)
    }

    /// The samples `plane` shows.
    pub(super) fn size(&self, plane: usize) -> (usize, usize) {
        self.plane_size(plane, self.header.size.width)
    }

    fn plane_size(&self, plane: usize, width: u32) -> (usize, usize) {
        let height = self.header.size.height;
        self.sequence.layout.plane_size(plane, (width, height))
    }

    /// Restoration units of `plane`, across and down.
    pub(super) fn restoration_units(&self, plane: usize) -> (usize, usize) {
        let Some(restoration) = &self.header.restoration else {
            return (0, 0);
        };
        let unit = restoration.units[plane] as usize;
        let (width, height) = self.size(plane);
        let count = |side: usize| ((side + unit / 2) / unit).max(1);
        (count(width), count(height))
    }
}

/// What a block leaves for those after it and for the filters, for each 4 by 4 samples.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cell {
    /// Whether its block was read.
    pub(super) known: bool,
    pub(super) block: Block,
    pub(super) skip: bool,
    /// Whether it is copied from another frame, or elsewhere in its own.
    pub(super) copied: bool,
    pub(super) segment: u8,
    /// Whether that is the one the frame before had there.
    pub(super) from_before: bool,
    pub(super) luma_mode: Mode,
    pub(super) chroma_mode: Mode,
    /// Colours of the palettes of luma and chroma, 0 without.
    pub(super) palettes: [u8; 2],
    pub(super) transform: Transform,
    /// What is added to the loop filter's levels.
    pub(super) filter: [i8; 4],
    // as in `Inter`
    pub(super) references: [i8; 2],
    pub(super) vectors: [Vector; 2],
    pub(super) filters: [u8; 2],
    pub(super) global: bool,
    pub(super) new: bool,
    pub(super) silent: bool,
    pub(super) masked: bool,
    pub(super) even: bool,
}

/// How a unit is restored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Unit {
    #[default]
    None,
    /// Taps of the filter down, then across.
    Wiener([[i32; 3]; 2]),
    SelfGuided {
        set: usize,
        weights: [i32; 2],
    },
}

/// Values for each unit of 4 samples, or larger ones.
#[derive(Debug, Default)]
pub(super) struct Grid<T> {
    pub(super) values: Vec<T>,
    pub(super) columns: usize,
}

impl<T: Copy> Grid<T> {
    pub(super) fn new((columns, rows): (usize, usize), value: T) -> Result<Self, Error> {
        Ok(Self {
            values: filled(columns * rows, value)?,
            columns,
        })
    }

    #[inline(always)]
    pub(super) fn at(&self, column: usize, row: usize) -> &T {
        &self.values[row * self.columns + column]
    }

    #[inline(always)]
    pub(super) fn at_mut(&mut self, column: usize, row: usize) -> &mut T {
        &mut self.values[row * self.columns + column]
    }

    /// The part of each tile. A value is for as many samples as a power of two tells, both ways.
    fn split(&mut self, tiles: &Tiles, shifts: (u8, u8)) -> vec::IntoIter<Window<'_, T>> {
        Window::split(&mut self.values, self.columns, tiles, shifts).into_iter()
    }

    pub(super) fn rows(&self) -> usize {
        self.values.len().checked_div(self.columns).unwrap_or(0)
    }
}

/// What the tiles leave.
#[derive(Debug)]
pub(super) struct Frame {
    pub(super) planes: Vec<Plane>,
    pub(super) cells: Grid<Cell>,
    /// Transform sizes of luma, then chroma, in units of 4 of their samples.
    pub(super) transforms: [Grid<Transform>; 2],
    /// Which strengths each 64 by 64 samples take, `None` if all of it was skipped.
    pub(super) directional: Grid<Option<u8>>,
    pub(super) units: [Grid<Unit>; 3],
}

/// What one tile changes of a frame.
#[derive(Debug)]
pub(super) struct Share<'a> {
    pub(super) planes: Vec<Window<'a, u16>>,
    pub(super) cells: Window<'a, Cell>,
    pub(super) transforms: [Window<'a, Transform>; 2],
    pub(super) directional: Window<'a, Option<u8>>,
    /// The restoration units it read, by plane and place. They do not end where tiles do.
    pub(super) units: Vec<Restored>,
}

pub(super) type Restored = (usize, (usize, usize), Unit);

impl Frame {
    /// The shares of all tiles.
    pub(super) fn split(&mut self, settings: &Settings) -> Vec<Share<'_>> {
        let tiles = &settings.header.tiles;
        let chroma = settings.shifts(1);
        let planes = self.planes.iter_mut().enumerate();
        let mut planes: Vec<_> = planes
            .map(|(at, plane)| {
                let shifts = settings.shifts(at);
                Window::split(&mut plane.samples, plane.stride, tiles, shifts).into_iter()
            })
            .collect();
        let [luma, below] = &mut self.transforms;
        let luma = luma.split(tiles, (2, 2));
        let below = below.split(tiles, (2 + chroma.0, 2 + chroma.1));
        let grids = self.cells.split(tiles, (2, 2)).zip(luma.zip(below));
        let shares = grids.zip(self.directional.split(tiles, (6, 6)));
        shares
            .map(|((cells, (luma, below)), directional)| Share {
                planes: planes.iter_mut().filter_map(Iterator::next).collect(),
                cells,
                transforms: [luma, below],
                directional,
                units: Vec::new(),
            })
            .collect()
    }

    pub(super) fn new(settings: &Settings) -> Result<Self, Error> {
        /// Samples across the largest block.
        const LARGEST: usize = 128;
        let (columns, rows) = (settings.columns, settings.rows);
        let mut planes = Vec::new();
        let mut units: [Grid<Unit>; 3] = Default::default();
        for plane in 0..settings.planes() {
            let (across, down) = settings.shifts(plane);
            let whole = |units: usize| (4 * units).next_multiple_of(LARGEST);
            planes.push(Plane::new(whole(columns) >> across, whole(rows) >> down)?);
            units[plane] = Grid::new(settings.restoration_units(plane), Unit::None)?;
        }
        let chroma = if settings.sequence.layout == Layout::Mono {
            (0, 0)
        } else {
            settings.units(1)
        };
        Ok(Self {
            planes,
            cells: Grid::new((columns, rows), Cell::default())?,
            transforms: [
                Grid::new((columns, rows), Transform::T4)?,
                Grid::new(chroma, Transform::T4)?,
            ],
            directional: Grid::new((columns.div_ceil(16), rows.div_ceil(16)), None)?,
            units,
        })
    }
}
