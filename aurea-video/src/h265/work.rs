//! The picture that is decoded: its slices are read, then all of it is painted.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::map::Map;
use super::picture::{Kept, Moment};
use super::queue::Queue;
use super::reader::{Carry, Out, Reader};
use super::references::{Reference, Used};
use super::sets::{Active, Sequence};
use super::slice::Header;
use super::unit::Slice;
use super::wave::{Read, Wave};
use crate::Error;
use crate::common::pool::Pool;
use crate::common::sample::{Picture, Sample};

pub(super) struct Work {
    pub(super) sequence: Arc<Sequence>,
    pub(super) is_shown: bool,
    order: i32,
    used: Used,
    /// When the references are shown.
    moments: Vec<Moment>,
    slices: Vec<Slice>,
    /// What the next part of the last slice goes on with.
    carry: Option<Carry>,
    /// The last number that slices and tiles had.
    owner: u32,
}

impl Work {
    pub(super) fn new(active: &Active, order: i32, used: Used, is_shown: bool) -> Self {
        let missing = Moment {
            order,
            is_long: false,
        };
        let moment = |of: &Option<Reference>| of.as_ref().map_or(missing, Reference::moment);
        Self {
            sequence: Arc::clone(&active.sequence),
            is_shown,
            order,
            moments: used.all.iter().map(moment).collect(),
            used,
            slices: Vec::new(),
            carry: None,
            owner: 0,
        }
    }

    /// Reads a slice from a tree unit on, or a part that goes on with the last one.
    pub(super) fn slice(
        &mut self,
        active: &Active,
        (place, header): (usize, Option<Header>),
        bytes: &[u8],
        (map, queue): (&mut Map, &mut Queue),
    ) -> Result<(), Error> {
        if !Arc::ptr_eq(&active.sequence, &self.sequence) {
            return Err(Error::Damaged);
        }
        if let Some(header) = header {
            let lists = self.used.lists(&header)?;
            let moments = (self.order, self.moments.clone());
            let mut slice = Slice::new(header, active, lists, moments);
            if slice.header.temporal {
                let (list, number) = slice.header.collocated;
                let slot = slice.lists[list].get(number).copied();
                let from = slot.and_then(|slot| self.used.all[usize::from(slot)].as_ref());
                slice.collocated = from.map(|from| Arc::clone(&from.kept));
            }
            self.slices.push(slice);
            self.carry = None;
        } else if self.carry.is_none() {
            return Err(Error::Damaged);
        }
        let number = self.slices.len() - 1;
        let out = Out {
            map,
            queue,
            owner: &mut self.owner,
        };
        let slice = (&self.slices[number], number as u32);
        let reader = Reader::new(bytes, slice, self.carry.as_ref(), out);
        self.carry = Some(reader.read(place)?);
        Ok(())
    }

    /// Paints it.
    pub(super) fn done(
        self,
        (map, queue): (&Map, &Queue),
        pool: &mut Pool,
    ) -> Result<Arc<Kept>, Error> {
        if map.units.iter().any(|unit| unit.owner == 0) {
            return Err(Error::Damaged);
        }
        let picture = if self.sequence.depth.max(self.sequence.chroma_depth) > 8 {
            self.painted::<u16>((map, queue), pool)?
        } else {
            self.painted::<u8>((map, queue), pool)?
        };
        pool.add(&picture);
        let mut motion = Vec::new();
        map.kept_motion(&mut motion);
        Ok(Arc::new(Kept {
            order: self.order,
            picture,
            motion,
            moments: self.moments,
        }))
    }

    fn painted<S: Sample>(
        &self,
        (map, queue): (&Map, &Queue),
        pool: &mut Pool,
    ) -> Result<Picture, Error> {
        let sequence = &*self.sequence;
        let size = (sequence.width, sequence.height);
        let mut out = pool.planes::<S>(sequence.chroma, sequence.depth, size)?;
        let of = |reference: &Option<Reference>| {
            let picture = &reference.as_ref()?.kept.picture;
            S::planes(picture).cloned()
        };
        let read = Read {
            sequence,
            slices: &self.slices,
            map,
            queue,
        };
        let references: Vec<_> = self.used.all.iter().map(of).collect();
        Wave {
            read,
            references: &references,
        }
        .paint(&mut out)?;
        Ok(S::picture(Arc::new(out)))
    }
}
