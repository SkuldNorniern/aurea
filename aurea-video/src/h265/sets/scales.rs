//! How much coefficients are scaled by their place (7.3.4 and 7.4.5 of the specification).

use alloc::boxed::Box;
use core::array;

use crate::Error;
use crate::common::nal::Bits;
use crate::h265::tables::{INTER_SCALES, INTRA_SCALES, scans};

/// Scales in the order of a scan, and the first one of larger blocks.
#[derive(Clone, Copy, Debug)]
struct List {
    scales: [u8; 64],
    first: u8,
}

/// Lists for each size, and for luma and both chroma planes of intra blocks, then of others.
#[derive(Clone, Debug)]
pub(in crate::h265) struct Lists([[List; 6]; 4]);

impl List {
    const fn usual(size: usize, kind: usize) -> Self {
        let scales = match (size, kind) {
            (0, _) => [16; 64],
            (_, 0..=2) => INTRA_SCALES,
            _ => INTER_SCALES,
        };
        Self { scales, first: 16 }
    }

    fn read(bits: &mut Bits<'_>, size: usize) -> Result<Self, Error> {
        let mut list = Self {
            scales: [16; 64],
            first: 16,
        };
        let mut next = 8;
        if size > 1 {
            next = 8 + bits.within(247)?;
            list.first = next as u8;
        }
        let count = if size == 0 { 16 } else { 64 };
        for scale in &mut list.scales[..count] {
            next = (next + bits.within(128)?) & 0xFF;
            *scale = next as u8;
        }
        Ok(list)
    }
}

impl Lists {
    pub(super) fn usual() -> Box<Self> {
        let lists = |size| array::from_fn(|kind| List::usual(size, kind));
        Box::new(Self(array::from_fn(lists)))
    }

    pub(super) fn read(bits: &mut Bits<'_>) -> Result<Box<Self>, Error> {
        let mut lists = Self::usual();
        for (size, lists) in lists.0.iter_mut().enumerate() {
            let step = if size == 3 { 3 } else { 1 };
            for kind in (0..6).step_by(step) {
                lists[kind] = if bits.flag() {
                    List::read(bits, size)?
                } else {
                    match step * bits.up_to((kind / step) as u32)? as usize {
                        0 => List::usual(size, kind),
                        back => lists[kind - back],
                    }
                };
            }
        }
        // the largest ones of chroma are only there where it is whole
        for kind in [1, 2, 4, 5] {
            lists.0[3][kind] = lists.0[2][kind];
        }
        bits.check()?;
        Ok(lists)
    }

    /// The scales by place, a row after the other.
    pub(in crate::h265) fn scales(&self) -> Box<Scales> {
        let mut out = Box::new(Scales([[[16; 1024]; 6]; 4]));
        for (size, (out, lists)) in out.0.iter_mut().zip(&self.0).enumerate() {
            for (out, list) in out.iter_mut().zip(lists) {
                let side = 4 << size;
                for (at, scale) in out[..side * side].iter_mut().enumerate() {
                    let (x, y) = (at % side, at / side);
                    let from = if size == 0 {
                        scans::PLACE_4[4 * y + x]
                    } else {
                        let less = size - 1;
                        scans::PLACE_8[8 * (y >> less) + (x >> less)]
                    };
                    *scale = list.scales[usize::from(from)];
                }
                if size > 1 {
                    out[0] = list.first;
                }
            }
        }
        out
    }
}

/// Scales of all sizes and kinds.
#[derive(Clone, Debug)]
pub(in crate::h265) struct Scales(pub(in crate::h265) [[[u8; 1024]; 6]; 4]);
