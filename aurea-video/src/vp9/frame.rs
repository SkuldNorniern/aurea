//! Decodes one frame: its tiles, then the edges in it.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use super::block::{Cell, Motion};
use super::chances::{self, Chances, Counts};
use super::deblock::{Rim, deblock, levels};
use super::header::Header;
use super::inter::Reference;
use super::mode::Settings;
use super::picture::Kept;
use super::sample::Sample;
use super::tile::{Column, Shared, steps};
use crate::Error;
use crate::common::crew::each;
use crate::common::grid::Grid;
use crate::common::sample::Picture;
use crate::common::window::Window;
use crate::frame::Planes;

/// What a frame takes from those before it.
pub(super) struct Before<'a> {
    pub(super) chances: &'a Chances,
    /// Where vectors are predicted from the frame before.
    pub(super) motion: Option<&'a Grid<Motion>>,
    /// Those of the last frame that told them.
    pub(super) segments: Option<&'a Grid<u8>>,
    pub(super) slots: &'a [Option<Kept>; 8],
    pub(super) threads: usize,
}

/// A decoded frame, and what it leaves for the next ones.
pub(super) struct Done {
    pub(super) picture: Picture,
    pub(super) motion: Grid<Motion>,
    /// If the frame told them.
    pub(super) segments: Option<Grid<u8>>,
    /// As the frame had them.
    pub(super) chances: Box<Chances>,
    /// `None` when nothing is learnt from the frame.
    pub(super) counts: Option<Box<Counts>>,
}

/// Decodes the frame in `data`. Its picture takes the place of one in `spares` that nobody has.
pub(super) fn decode(
    data: &[u8],
    header: &Header,
    before: &Before<'_>,
    spares: &mut Vec<Picture>,
) -> Result<Done, Error> {
    let data = &data[header.len..];
    let (compressed, tiles) = data
        .split_at_checked(header.compressed)
        .ok_or(Error::Damaged)?;
    let mut chances = Box::new(before.chances.clone());
    let modes = chances::read(compressed, header, &mut chances)?;
    let settings = Settings {
        header,
        columns: header.size.0.div_ceil(8) as usize,
        rows: header.size.1.div_ceil(8) as usize,
        chances: &chances,
        modes,
        motion: before.motion,
        segments: before.segments,
    };
    let (picture, cells, counts) = if header.format.depth > 8 {
        paint::<u16>(&settings, before, tiles, spares)?
    } else {
        paint::<u8>(&settings, before, tiles, spares)?
    };
    let motion = cells.values.iter().map(|cell| Motion {
        references: cell.references,
        vectors: cell.vectors.map(|vectors| vectors[3]),
    });
    let motion = Grid {
        values: motion.collect(),
        columns: cells.columns,
    };
    let segments = header.segments.update_map.then(|| Grid {
        values: cells.values.iter().map(|cell| cell.segment).collect(),
        columns: cells.columns,
    });
    Ok(Done {
        picture,
        motion,
        segments,
        chances,
        counts,
    })
}

type Painted = (Picture, Grid<Cell>, Option<Box<Counts>>);

fn paint<S: Sample>(
    settings: &Settings<'_>,
    before: &Before<'_>,
    data: &[u8],
    spares: &mut Vec<Picture>,
) -> Result<Painted, Error> {
    let header = settings.header;
    let mut planes = free::<S>(header, spares)?;
    let mut cells = Grid::new((settings.columns, settings.rows), Cell::default())?;
    let mut rims = Grid::new((settings.columns, settings.rows), Rim::default())?;
    let references = references(header, before.slots);
    let shared = Shared {
        settings,
        references: &references,
        steps: &steps(settings),
        levels: &levels(header),
    };
    let tiles = Tiles::new(settings, data)?;
    let mut jobs = tiles.columns(&shared, (&mut cells, &mut rims), &mut planes)?;
    // the last ones first, as they are often the largest
    jobs.reverse();
    let counts = each(jobs, before.threads, |(mut column, parts)| {
        for (data, rows) in parts {
            column.tile(data, rows)?;
        }
        Ok(Box::new(column.into_counts()))
    })?;
    deblock(settings, &rims, &mut planes, before.threads)?;
    let counts = counts.into_iter().reduce(|mut all, counts| {
        all.merge(&counts);
        all
    });
    let counts = counts.filter(|_| !header.parallel);
    Ok((S::picture(Arc::new(planes)), cells, counts))
}

/// Planes of whole squares of 64 samples.
fn free<S: Sample>(header: &Header, spares: &mut Vec<Picture>) -> Result<Planes<S>, Error> {
    let (across, down) = header.format.shifts;
    let whole = |side: u32| side.next_multiple_of(64) as usize;
    let luma = (whole(header.size.0), whole(header.size.1));
    let chroma = (luma.0 >> across, luma.1 >> down);
    for at in (0..spares.len()).rev() {
        let picture = spares.swap_remove(at);
        let fits = S::planes(&picture).is_some_and(|planes| {
            let sizes = (planes.y.len(), planes.u.len());
            (planes.y_stride, planes.uv_stride) == (luma.0, chroma.0)
                && sizes == (luma.0 * luma.1, chroma.0 * chroma.1)
        });
        if !fits {
            continue;
        }
        match S::free(picture) {
            Ok(planes) => return Ok(planes),
            Err(picture) => spares.push(picture),
        }
    }
    Planes::sized(luma, chroma)
}

/// The pictures that the frame is predicted from, without those that it can't be.
fn references<S: Sample>(header: &Header, slots: &[Option<Kept>; 8]) -> [Option<Reference<S>>; 3] {
    header.references.map(|slot| {
        let kept = slots[slot].as_ref()?;
        let is_alike =
            (kept.format.depth, kept.format.shifts) == (header.format.depth, header.format.shifts);
        if header.is_intra() || !is_alike {
            return None;
        }
        Reference::new(
            Arc::clone(S::planes(&kept.picture)?),
            kept.size,
            header.size,
        )
    })
}

/// Where tiles start, in cells, and what is in them, a row after the other.
struct Tiles<'a> {
    columns: Vec<usize>,
    rows: Vec<usize>,
    data: Vec<&'a [u8]>,
}

/// The tiles below each other, with the rows that each has.
type Job<'a, S> = (Column<'a, S>, Vec<(&'a [u8], [usize; 2])>);

impl<'a> Tiles<'a> {
    fn new(settings: &Settings<'_>, data: &'a [u8]) -> Result<Self, Error> {
        let cuts = |cells: usize, count: u8| -> Vec<usize> {
            let squares = cells.div_ceil(8);
            let cuts = 0..=1_usize << count;
            cuts.map(|at| (8 * ((at * squares) >> count)).min(cells))
                .collect()
        };
        let (across, down) = settings.header.tiles;
        let (columns, rows) = (cuts(settings.columns, across), cuts(settings.rows, down));
        let mut parts = Vec::new();
        let mut rest = data;
        for _ in 1..(columns.len() - 1) * (rows.len() - 1) {
            let (size, after) = rest.split_first_chunk().ok_or(Error::Damaged)?;
            let size = u32::from_be_bytes(*size) as usize;
            let (part, after) = after.split_at_checked(size).ok_or(Error::Damaged)?;
            parts.push(part);
            rest = after;
        }
        parts.push(rest);
        Ok(Self {
            columns,
            rows,
            data: parts,
        })
    }

    fn columns<S: Sample>(
        &self,
        shared: &'a Shared<'a, S>,
        (cells, rims): (&'a mut Grid<Cell>, &'a mut Grid<Rim>),
        planes: &'a mut Planes<S>,
    ) -> Result<Vec<Job<'a, S>>, Error> {
        let (stride, height) = (cells.columns, cells.rows());
        let count = self.columns.len() - 1;
        let cells = Window::split(&mut cells.values, stride, &self.columns, &[0, height]);
        let rims = Window::split(&mut rims.values, stride, &self.columns, &[0, height]);
        let shifts = shared.settings.header.format.shifts.0;
        let [y, u, v] = planes
            .all_mut()
            .map(|(samples, stride)| (samples, stride, shifts));
        let split = |(samples, stride, shift): (&'a mut [S], usize, u8)| {
            let starts = self.columns[..count].iter().map(|&at| (8 * at) >> shift);
            let columns: Vec<_> = starts.chain([stride]).collect();
            let rows = samples.len() / stride;
            Window::split(samples, stride, &columns, &[0, rows]).into_iter()
        };
        let (mut y, mut u, mut v) = (split((y.0, y.1, 0)), split(u), split(v));
        let mut jobs = Vec::new();
        for (at, cells) in cells.into_iter().zip(rims).enumerate() {
            let (Some(y), Some(u), Some(v)) = (y.next(), u.next(), v.next()) else {
                return Err(Error::Damaged);
            };
            let columns = [self.columns[at], self.columns[at + 1]];
            let column = Column::new(shared, columns, cells, [y, u, v])?;
            let data = self.data[at..].iter().step_by(count).copied();
            let rows = self.rows.windows(2).map(|rows| [rows[0], rows[1]]);
            jobs.push((column, data.zip(rows).collect()));
        }
        Ok(jobs)
    }
}
