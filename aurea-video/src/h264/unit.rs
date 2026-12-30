//! A slice with all it takes to read and paint it.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::cell::Shape;
use super::picture::{Reference, order};
use super::sets::{Scales, Sequence, Settings};
use super::slice::{Header, Kind, Part};

/// How samples of two references are weighed, of 64.
const EVEN: i32 = 32;
/// The whole way between two pictures.
const FAR: i32 = 256;

pub(super) struct Slice {
    pub(super) header: Header,
    pub(super) number: u16,
    pub(super) shape: Shape,
    pub(super) sequence: Arc<Sequence>,
    pub(super) settings: Arc<Settings>,
    pub(super) scales: Arc<Scales>,
    pub(super) lists: [Vec<Reference>; 2],
    /// When the fields of the picture are shown.
    pub(super) orders: [i32; 2],
    /// How far the picture is on the way from each reference to the first one of the other list, of
    /// [`FAR`]. For the picture and for macroblocks of each field.
    pub(super) ways: [Vec<i32>; 3],
    /// The weights of the second reference for each pair, by the first one.
    pairs: [Vec<Vec<i32>>; 3],
}

/// What [`Slice`] is made of.
pub(super) struct Parts {
    pub(super) header: Header,
    pub(super) number: u16,
    pub(super) shape: Shape,
    pub(super) sequence: Arc<Sequence>,
    pub(super) settings: Arc<Settings>,
    pub(super) scales: Arc<Scales>,
    pub(super) lists: [Vec<Reference>; 2],
    pub(super) orders: [i32; 2],
}

impl Slice {
    pub(super) fn new(parts: Parts) -> Self {
        let Parts {
            header,
            number,
            shape,
            sequence,
            settings,
            scales,
            lists,
            orders,
        } = parts;
        let mut slice = Self {
            header,
            number,
            shape,
            sequence,
            settings,
            scales,
            lists,
            orders,
            ways: Default::default(),
            pairs: Default::default(),
        };
        if slice.header.kind == Kind::Two {
            slice.measure();
        }
        slice
    }

    /// Finds how far the references are.
    fn measure(&mut self) {
        let modes = if self.shape.mixed { 3 } else { 1 };
        for mode in 0_usize..modes {
            let split = mode.checked_sub(1).map(Part::field);
            let count = |list: usize| self.lists[list].len() << u32::from(split.is_some());
            let way = |first: usize, second: usize| {
                let own = order(self.orders, split.unwrap_or(self.header.part));
                self.way(own, [first, second], split)
            };
            let ways = (0..count(0)).map(|first| way(first, 0).unwrap_or(FAR));
            let ways = ways.collect();
            if self.settings.weighted_pairs == 2 {
                let weight = |first: usize, second: usize| {
                    let weight = way(first, second).map(|way| way >> 2);
                    let weight = weight.filter(|weight| (-64..=128).contains(weight));
                    weight.unwrap_or(EVEN)
                };
                let pairs = (0..count(0))
                    .map(|first| (0..count(1)).map(|second| weight(first, second)).collect());
                self.pairs[mode] = pairs.collect();
            }
            self.ways[mode] = ways;
        }
    }

    /// How far a picture is on the way between two references (8.4.1.2.3), if that can be told.
    fn way(&self, own: i32, numbers: [usize; 2], split: Option<Part>) -> Option<i32> {
        let [first, second] = [0, 1].map(|list| self.order(list, numbers[list], split));
        let is_long = self.reference(0, numbers[0], split).is_long
            || self.reference(1, numbers[1], split).is_long;
        let whole = second.wrapping_sub(first).clamp(-128, 127);
        if is_long || whole == 0 {
            return None;
        }
        let part = own.wrapping_sub(first).clamp(-128, 127);
        let scale = (16384 + (whole / 2).abs()) / whole;
        Some(((part * scale + 32) >> 6).clamp(-1024, 1023))
    }

    /// A reference by its number, for a macroblock of the field `split` twice as many.
    pub(super) fn reference(&self, list: usize, number: usize, split: Option<Part>) -> &Reference {
        &self.lists[list][if split.is_some() { number / 2 } else { number }]
    }

    /// Which part of the picture is meant.
    pub(super) fn part_of(&self, list: usize, number: usize, split: Option<Part>) -> Part {
        match split {
            Some(part) if number.is_multiple_of(2) => part,
            Some(part) => part.other(),
            None => self.lists[list][number].part,
        }
    }

    fn order(&self, list: usize, number: usize, split: Option<Part>) -> i32 {
        let part = self.part_of(list, number, split);
        order(self.reference(list, number, split).kept.orders, part)
    }

    /// Tells the picture from others.
    pub(super) fn id(&self, list: usize, number: usize, split: Option<Part>) -> u32 {
        let id = self.reference(list, number, split).kept.id;
        id << 2 | u32::from(self.part_of(list, number, split).fields())
    }

    /// The weights of samples of both references, of 64. `None` when they are even.
    pub(super) fn pair_weights(
        &self,
        numbers: [usize; 2],
        split: Option<Part>,
    ) -> Option<[i32; 2]> {
        let second = *self.pairs[mode(split)].get(numbers[0])?.get(numbers[1])?;
        (second != EVEN).then_some([64 - second, second])
    }

    /// The quantizers of all planes for that of luma.
    pub(super) fn quantizers(&self, luma: i32) -> [i8; 3] {
        let least = -6 * (i32::from(self.sequence.chroma_depth) - 8);
        let chroma = |plane: usize| {
            let value = luma + self.settings.chroma_quantizers[plane];
            chroma_quantizer(value.clamp(least, 51))
        };
        [luma as i8, chroma(0), chroma(1)]
    }
}

/// Which of the tables for whole pictures and both fields is meant.
pub(super) const fn mode(split: Option<Part>) -> usize {
    match split {
        None | Some(Part::Frame) => 0,
        Some(Part::Top) => 1,
        Some(Part::Bottom) => 2,
    }
}

/// The quantizer of chroma, which is lower than that of luma from 30 on.
fn chroma_quantizer(value: i32) -> i8 {
    const HIGH: [i8; 22] = [
        29, 30, 31, 32, 32, 33, 34, 34, 35, 35, 36, 36, 37, 37, 37, 38, 38, 38, 39, 39, 39, 39,
    ];
    match value.checked_sub(30) {
        Some(at @ 0..22) => HIGH[at as usize],
        _ => value as i8,
    }
}
