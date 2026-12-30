//! The picture that is decoded: its slices are read, then all of it is painted.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Range;

use super::bits::{Bits, Payload};
use super::cabac::Cabac;
use super::cavlc::Cavlc;
use super::cell::{Cell, Shape};
use super::deblock::Edges;
use super::levels::Queue;
use super::macroblock::{Cells, Reader};
use super::paint::{Painter, Rows, Target};
use super::picture::{Kept, Motion, order};
use super::pool::Pool;
use super::references::{References, anew};
use super::sets::Sequence;
use super::slice::{Header, Part};
use super::store::Active;
use super::unit::{Parts, Slice};
use crate::Error;
use crate::common::crew;
use crate::common::sample::{Picture, Sample};
use crate::frame::Planes;

/// Rows of macroblocks that are painted at once, whole pairs.
const ROWS: usize = 4;

/// Some rows of macroblocks, and which ones.
type Strip<'a, S> = (Range<usize>, Rows<'a, S>);

/// A field or a frame.
pub(super) struct Work {
    /// Of its first slice.
    pub(super) header: Header,
    pub(super) sequence: Arc<Sequence>,
    id: u32,
    orders: [i32; 2],
    shape: Shape,
    slices: Vec<Slice>,
    queues: Vec<Queue>,
    motion: Vec<Motion>,
    /// The field before it, when it is the second one of a frame.
    first: Option<Arc<Kept>>,
}

/// What a picture is started with.
pub(super) struct Start {
    pub(super) header: Header,
    pub(super) sequence: Arc<Sequence>,
    pub(super) id: u32,
    pub(super) orders: [i32; 2],
    /// The first field, for the second one.
    pub(super) first: Option<Arc<Kept>>,
    pub(super) motion: Vec<Motion>,
}

impl Work {
    pub(super) fn new(start: Start, cells: &mut [Cell]) -> Self {
        let Start {
            header,
            sequence,
            id,
            mut orders,
            first,
            motion,
        } = start;
        cells.fill(Cell::default());
        let part = header.part;
        if let Some(first) = &first {
            // the order of the other field is known
            let other = usize::from(part == Part::Top);
            orders[other] = first.orders[other];
        }
        let shape = Shape {
            columns: sequence.columns,
            rows: sequence.rows,
            step: if part.is_field() { 2 } else { 1 },
            first: usize::from(part == Part::Bottom),
            mixed: sequence.mixed && !part.is_field(),
        };
        Self {
            header,
            sequence,
            id,
            orders,
            shape,
            slices: Vec::new(),
            queues: Vec::new(),
            motion,
            first,
        }
    }

    pub(super) const fn is_second(&self) -> bool {
        self.first.is_some()
    }

    /// Reads a slice.
    pub(super) fn slice(
        &mut self,
        header: Header,
        active: &Active,
        references: &References,
        (payload, mut bits): (&Payload, Bits<'_>),
        (cells, mut queue): (&mut [Cell], Queue),
    ) -> Result<(), Error> {
        let own = order(self.orders, header.part);
        let lists = references.lists(&header, &self.sequence, own);
        let lists = lists.map(|list| list.into_iter().collect::<Option<Vec<_>>>());
        let [Some(first), Some(second)] = lists else {
            return Err(Error::Damaged);
        };
        let number = u16::try_from(self.slices.len() + 1).map_err(|_| Error::Damaged)?;
        let slice = Slice::new(Parts {
            header,
            number,
            shape: self.shape,
            sequence: Arc::clone(&self.sequence),
            settings: Arc::clone(&active.settings),
            scales: Arc::clone(&active.scales),
            lists: [first, second],
            orders: self.orders,
        });
        let out = Cells {
            cells,
            motion: &mut self.motion,
            queue: &mut queue,
        };
        if active.settings.arithmetic {
            bits.align();
            let (contexts, quantizer) = (slice.header.contexts, slice.header.quantizer);
            let coder = Cabac::new(payload, bits.byte(), contexts, quantizer);
            Reader::new(coder, &slice, out).read()?;
        } else {
            Reader::new(Cavlc::new(bits), &slice, out).read()?;
        }
        self.slices.push(slice);
        self.queues.push(queue);
        Ok(())
    }

    /// Paints it. Whether others may be predicted from it is up to `references`.
    pub(super) fn done(
        self,
        cells: &[Cell],
        references: &mut References,
        pool: &mut Pool,
    ) -> Result<Arc<Kept>, Error> {
        let picture = if self.sequence.depth.max(self.sequence.chroma_depth) > 8 {
            self.painted::<u16>(cells, pool)?
        } else {
            self.painted::<u8>(cells, pool)?
        };
        let orders = if self.header.drops_all() {
            anew(self.orders, self.header.part)
        } else {
            self.orders
        };
        let kept = Arc::new(Kept {
            id: self.id,
            picture,
            motion: Arc::new(self.motion),
            is_fields: self.header.part.is_field(),
            orders,
        });
        pool.add(&kept);
        pool.add_queues(self.queues);
        references.end(&self.header, &self.sequence, &kept);
        Ok(kept)
    }

    fn painted<S: Sample>(&self, cells: &[Cell], pool: &mut Pool) -> Result<Picture, Error> {
        let mut out = pool.planes::<S>(&self.sequence)?;
        if let Some(first) = &self.first {
            out.copy_from(S::planes(&first.picture).ok_or(Error::Damaged)?);
        }
        let shape = self.shape;
        let threads = crew::threads(256 * (shape.columns * shape.rows / shape.step) as u64);
        if threads == 1 {
            let whole = (0..shape.rows, out.all_mut());
            self.paint(cells, whole, |_| true)?;
        } else {
            // those from the samples beside them come after all others
            let strips = self.strips(&mut out, ROWS);
            crew::each(strips, threads, |strip| {
                self.paint(cells, strip, |cell| !cell.is_intra())
            })?;
            let whole = (0..shape.rows, out.all_mut());
            self.paint(cells, whole, Cell::is_intra)?;
        }
        let edges = Edges {
            shape: self.shape,
            sequence: &self.sequence,
            slices: &self.slices,
            cells,
            motion: &self.motion,
        };
        edges.smooth(&mut out, threads)?;
        Ok(S::picture(Arc::new(out)))
    }
    /// The picture in parts of so many rows of macroblocks.
    fn strips<'a, S: Sample>(&self, out: &'a mut Planes<S>, rows: usize) -> Vec<Strip<'a, S>> {
        let down = self.sequence.chroma.shifts().1;
        let [luma, u, v] = out.all_mut();
        let cut = |(samples, stride): (&'a mut [S], usize), height: usize| {
            let parts = samples.chunks_mut(rows * height * stride);
            parts.map(move |part| (part, stride))
        };
        let chroma = cut(u, 16 >> down).zip(cut(v, 16 >> down));
        let strips = cut(luma, 16).zip(chroma).enumerate();
        strips
            .map(|(at, (luma, (u, v)))| {
                let first = at * rows;
                (first..(first + rows).min(self.shape.rows), [luma, u, v])
            })
            .collect()
    }

    /// Paints the macroblocks in some rows that `is_meant` tells.
    fn paint<S: Sample>(
        &self,
        cells: &[Cell],
        (rows, mut out): Strip<'_, S>,
        is_meant: impl Fn(&Cell) -> bool,
    ) -> Result<(), Error> {
        let painters = self.slices.iter().zip(&self.queues);
        let painters = painters.map(|parts| Painter::<S>::new(parts, rows.start));
        let mut painters = painters.collect::<Result<Vec<_>, _>>()?;
        for place in self
            .shape
            .numbers(&rows)
            .filter_map(|number| self.shape.place(number))
        {
            let cell = &cells[place.index];
            if !is_meant(cell) {
                continue;
            }
            let painter = usize::from(cell.slice).checked_sub(1);
            let painter = painter.and_then(|at| painters.get_mut(at));
            let target = Target {
                cell,
                motion: &self.motion[place.index],
                column: place.column,
                row: place.row,
            };
            painter.ok_or(Error::Damaged)?.paint(&mut out, target)?;
        }
        Ok(())
    }
}
