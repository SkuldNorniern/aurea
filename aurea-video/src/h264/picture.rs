//! Decoded pictures and what later ones take from them.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::slice::Part;
use crate::Error;
use crate::common::block::Vector;
use crate::common::picture::filled;
use crate::common::sample::Picture;

/// Where the blocks of a macroblock come from.
#[derive(Clone, Copy, Debug)]
pub(super) struct Motion {
    /// For each list and 4 by 4 samples, row by row.
    pub(super) vectors: [[Vector; 16]; 2],
    /// Numbers of the references of each 8 by 8, below 0 for none.
    pub(super) refs: [[i8; 4]; 2],
    /// [`Reference::id`] of them, 0 for none.
    pub(super) ids: [[u32; 4]; 2],
    /// Whether it is of one field of a frame.
    pub(super) is_field: bool,
}

impl Motion {
    pub(super) const NONE: Self = Self {
        vectors: [[Vector { x: 0, y: 0 }; 16]; 2],
        refs: [[-1; 4]; 2],
        ids: [[0; 4]; 2],
        is_field: false,
    };
}

/// A picture that others may be predicted from.
#[derive(Debug)]
pub(super) struct Kept {
    pub(super) id: u32,
    pub(super) picture: Picture,
    pub(super) motion: Arc<Vec<Motion>>,
    /// Whether it was stored as fields.
    pub(super) is_fields: bool,
    /// When the fields are shown.
    pub(super) orders: [i32; 2],
}

/// A picture in a list of references.
#[derive(Clone, Debug)]
pub(super) struct Reference {
    pub(super) kept: Arc<Kept>,
    pub(super) part: Part,
    pub(super) is_long: bool,
}

impl Reference {
    /// Tells it from others.
    pub(super) fn id(&self) -> u32 {
        self.kept.id << 2 | u32::from(self.part.fields())
    }
}

pub(super) fn order([top, bottom]: [i32; 2], part: Part) -> i32 {
    match part {
        Part::Frame => top.min(bottom),
        Part::Top => top,
        Part::Bottom => bottom,
    }
}

/// Motion for a picture of so many macroblocks.
pub(super) fn motion(count: usize) -> Result<Vec<Motion>, Error> {
    filled(count, Motion::NONE)
}
