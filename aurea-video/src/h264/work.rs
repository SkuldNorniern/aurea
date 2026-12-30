//! The picture that is decoded: its slices are read, then all of it is painted.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::bits::{Bits, Payload};
use super::cabac::Cabac;
use super::cavlc::Cavlc;
use super::cell::{Cell, Shape};
use super::deblock::Edges;
use super::levels::Queue;
use super::macroblock::{Cells, Reader};
use super::paint::{Painter, Target};
use super::picture::{Kept, Motion, order, planes};
use super::references::{References, anew};
use super::sets::Sequence;
use super::slice::{Header, Part};
use super::store::Active;
use super::unit::{Parts, Slice};
use crate::Error;
use crate::common::sample::{Picture, Sample};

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
        cells: &mut [Cell],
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
        let mut queue = Queue::default();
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
    ) -> Result<Arc<Kept>, Error> {
        let picture = if self.sequence.depth.max(self.sequence.chroma_depth) > 8 {
            self.painted::<u16>(cells)?
        } else {
            self.painted::<u8>(cells)?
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
        references.end(&self.header, &self.sequence, &kept);
        Ok(kept)
    }

    fn painted<S: Sample>(&self, cells: &[Cell]) -> Result<Picture, Error> {
        let mut out = match &self.first {
            Some(first) => S::planes(&first.picture).ok_or(Error::Damaged)?.copied()?,
            None => planes::<S>(&self.sequence)?,
        };
        let painters = self.slices.iter().zip(&self.queues);
        let painters = painters.map(|(slice, queue)| Painter::<S>::new(slice, queue));
        let mut painters = painters.collect::<Result<Vec<_>, _>>()?;
        for place in (0..).map_while(|number| self.shape.place(number)) {
            let cell = &cells[place.index];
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
        let edges = Edges {
            shape: self.shape,
            sequence: &self.sequence,
            slices: &self.slices,
            cells,
            motion: &self.motion,
        };
        edges.smooth(&mut out);
        Ok(S::picture(Arc::new(out)))
    }
}
