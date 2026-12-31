//! Reads the tree units of a slice (7.3.8 of the specification).

use super::coder::{Coder, State};
use super::map::{Change, Map, Offsets, Unit};
use super::quantizers::Quantizers;
use super::queue::Queue;
use super::tables::contexts::{OFFSETS_KIND, OFFSETS_MERGE};
use super::tree::Block;
use super::unit::Slice;
use crate::Error;

/// What parts of a slice go on with.
#[derive(Clone)]
pub(super) struct Carry {
    pub(super) state: State,
    /// What the next row of tree units starts with.
    pub(super) row: State,
    pub(super) quantizers: Quantizers,
}

/// Where a part of a slice is read to.
pub(super) struct Out<'a> {
    pub(super) map: &'a mut Map,
    pub(super) queue: &'a mut Queue,
    /// The last number that slices and tiles had.
    pub(super) owner: &'a mut u32,
}

pub(super) struct Reader<'a> {
    pub(super) slice: &'a Slice,
    pub(super) coder: Coder<'a>,
    pub(super) map: &'a mut Map,
    pub(super) queue: &'a mut Queue,
    owner: &'a mut u32,
    number: u32,
    row: State,
    pub(super) quantizers: Quantizers,
    /// The coding unit that is read.
    pub(super) cell: Block,
    /// Whether the edges at the left and above of the tree unit are smoothed.
    pub(super) borders: [bool; 2],
}

impl<'a> Reader<'a> {
    /// `number` is that of the slice, and `carry` is there when it goes on.
    pub(super) fn new(
        bytes: &'a [u8],
        (slice, number): (&'a Slice, u32),
        carry: Option<&Carry>,
        out: Out<'a>,
    ) -> Self {
        let Carry {
            state,
            row,
            quantizers,
        } = carry.cloned().unwrap_or_else(|| {
            let state = State::new(&slice.header);
            Carry {
                state,
                row: state,
                quantizers: Quantizers::new(slice.header.quantizer),
            }
        });
        if carry.is_none() {
            *out.owner += 1;
        }
        Self {
            slice,
            coder: Coder::new(bytes, state),
            map: out.map,
            queue: out.queue,
            owner: out.owner,
            number,
            row,
            quantizers,
            cell: Block::default(),
            borders: [false; 2],
        }
    }

    /// Reads the tree units from one on, up to the end.
    pub(super) fn read(mut self, first: usize) -> Result<Carry, Error> {
        let order = &*self.slice.order;
        let mut number = order.numbers[first] as usize;
        loop {
            let place = order.places[number] as usize;
            self.begin(number, place);
            self.unit(place)?;
            let is_second = !order.is_first(place) && order.is_first(place - 1);
            if self.slice.settings.synced && is_second {
                self.row = self.coder.state;
            }
            let is_end = self.coder.reader.end();
            number += 1;
            if is_end {
                break;
            }
            let next = *order.places.get(number).ok_or(Error::Damaged)? as usize;
            if self.is_apart(place, next) {
                if !self.coder.reader.end() {
                    return Err(Error::Damaged);
                }
                self.coder.skip(0);
            }
        }
        Ok(Carry {
            state: self.coder.state,
            row: self.row,
            quantizers: self.quantizers,
        })
    }

    /// Whether what comes next is stored apart.
    fn is_apart(&self, place: usize, next: usize) -> bool {
        let order = &self.slice.order;
        order.tiles[place] != order.tiles[next]
            || self.slice.settings.synced && order.is_first(next)
    }

    /// Sets what the first units of tiles and rows start with.
    fn begin(&mut self, number: usize, place: usize) {
        let order = &*self.slice.order;
        let header = &self.slice.header;
        let last = number
            .checked_sub(1)
            .map(|last| order.places[last] as usize);
        if last.is_some_and(|last| order.tiles[last] != order.tiles[place]) {
            *self.owner += 1;
            self.coder.state = State::new(header);
            self.quantizers.luma = header.quantizer;
        } else if self.slice.settings.synced && order.is_first(place) {
            let above = (place + 1).checked_sub(order.columns);
            let above = above.filter(|above| !above.is_multiple_of(order.columns));
            let is_there = above.is_some_and(|above| self.map.units[above].owner == *self.owner);
            self.coder.state = if is_there {
                self.row
            } else {
                State::new(header)
            };
            self.quantizers.luma = header.quantizer;
        }
    }

    fn unit(&mut self, place: usize) -> Result<(), Error> {
        if self.map.units[place].owner != 0 {
            return Err(Error::Damaged);
        }
        let columns = self.slice.order.columns;
        let (column, row) = (place % columns, place / columns);
        self.map.units[place] = Unit {
            owner: *self.owner,
            slice: self.number,
            from: self.queue.ends(),
            ..Unit::default()
        };
        let left = (column > 0).then(|| place - 1);
        let top = place.checked_sub(columns);
        self.borders = [left, top].map(|other| other.is_some_and(|at| self.is_smooth(place, at)));
        if self.slice.header.offsets != [false; 2] {
            self.map.units[place].offsets = self.read_offsets(left, top);
        }
        let size = self.slice.sequence.units.1;
        self.tree((column << size, row << size), size, 0)?;
        self.map.units[place].to = self.queue.ends();
        Ok(())
    }

    /// Whether the edge to a unit before is smoothed.
    fn is_smooth(&self, place: usize, other: usize) -> bool {
        let tiles = &self.slice.order.tiles;
        let slice = self.map.units[other].slice;
        (slice == self.number || self.slice.header.across)
            && (tiles[place] == tiles[other] || self.slice.settings.smooths_tiles)
    }

    /// How samples are changed at the end (7.3.8.3).
    fn read_offsets(&mut self, left: Option<usize>, top: Option<usize>) -> [Offsets; 3] {
        for other in [left, top].into_iter().flatten() {
            let other = self.map.units[other];
            if other.owner == *self.owner && self.coder.flag(OFFSETS_MERGE) {
                return other.offsets;
            }
        }
        let sequence = &self.slice.sequence;
        let mut all = [Offsets::default(); 3];
        for plane in 0..sequence.planes() {
            if !self.slice.header.offsets[usize::from(plane > 0)] {
                continue;
            }
            // both planes of chroma are changed alike
            let mut change = if plane == 2 {
                all[1].change
            } else {
                self.read_change()
            };
            if change == Change::None {
                continue;
            }
            let values = self.read_values(plane, &mut change);
            all[plane] = Offsets { change, values };
        }
        all
    }

    /// What is added to samples, with the rest of how they are chosen.
    fn read_values(&mut self, plane: usize, change: &mut Change) -> [i16; 4] {
        let most = (1 << (self.slice.sequence.depth(plane).min(10) - 5)) - 1;
        let mut values = [0; 4].map(|_: i16| self.coder.even_count(most) as i16);
        if let Change::Band(first) = change {
            for value in values.iter_mut().filter(|value| **value != 0) {
                if self.coder.even() {
                    *value = -*value;
                }
            }
            *first = self.coder.evens(5) as u8;
        } else {
            values[2] = -values[2];
            values[3] = -values[3];
            if plane < 2 {
                *change = Change::Edge(self.coder.evens(2) as u8);
            }
        }
        let shift = self.slice.settings.offset_shifts[usize::from(plane > 0)];
        values.map(|value| value << shift)
    }

    fn read_change(&mut self) -> Change {
        if !self.coder.flag(OFFSETS_KIND) {
            Change::None
        } else if self.coder.even() {
            Change::Edge(0)
        } else {
            Change::Band(0)
        }
    }
}
