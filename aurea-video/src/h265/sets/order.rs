//! The order of tree units (6.5 of the specification).

use alloc::vec;
use alloc::vec::Vec;

use super::sequence::Sequence;
use super::settings::{Settings, Tiles};
use crate::Error;

/// Where tree units are and in which order they are stored.
#[derive(Debug)]
pub(in crate::h265) struct Order {
    pub(in crate::h265) columns: usize,
    /// The place of each unit, a row after the other, as they are stored.
    pub(in crate::h265) places: Vec<u32>,
    /// When the unit at a place is stored.
    pub(in crate::h265) numbers: Vec<u32>,
    /// The tile of the unit at a place, from 0 on.
    pub(in crate::h265) tiles: Vec<u16>,
}

impl Order {
    pub(super) fn new(sequence: &Sequence, settings: &Settings) -> Result<Self, Error> {
        let side = 1 << sequence.units.1;
        let columns = sequence.width.div_ceil(side);
        let rows = sequence.height.div_ceil(side);
        let (across, down) = match &settings.tiles {
            None => (vec![0, columns], vec![0, rows]),
            Some(Tiles::Even(across, down)) => (even(columns, *across), even(rows, *down)),
            Some(Tiles::Sized(across, down)) => (sized(columns, across), sized(rows, down)),
        };
        let is_whole = |bounds: &[usize]| bounds.windows(2).all(|two| two[0] < two[1]);
        if !is_whole(&across) || !is_whole(&down) {
            return Err(Error::Damaged);
        }
        let mut order = Self {
            columns,
            places: Vec::with_capacity(columns * rows),
            numbers: vec![0; columns * rows],
            tiles: vec![0; columns * rows],
        };
        let mut tile = 0;
        for rows in down.windows(2) {
            for columns in across.windows(2) {
                for row in rows[0]..rows[1] {
                    for column in columns[0]..columns[1] {
                        let place = row * order.columns + column;
                        order.numbers[place] = order.places.len() as u32;
                        order.places.push(place as u32);
                        order.tiles[place] = tile;
                    }
                }
                tile += 1;
            }
        }
        Ok(order)
    }

    /// Whether the unit at a place is the first of its row in a tile.
    pub(in crate::h265) fn is_first(&self, place: usize) -> bool {
        place.is_multiple_of(self.columns) || self.tiles[place] != self.tiles[place - 1]
    }
}

/// Where parts of the same size start, and where the last ends.
fn even(all: usize, count: usize) -> Vec<usize> {
    (0..=count).map(|at| at * all / count).collect()
}

fn sized(all: usize, sizes: &[usize]) -> Vec<usize> {
    let mut at = 0;
    let starts = sizes.iter().map(|size| {
        at += size;
        at
    });
    [0].into_iter().chain(starts).chain([all]).collect()
}
