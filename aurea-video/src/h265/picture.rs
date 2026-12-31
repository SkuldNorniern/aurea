//! Decoded pictures and what later ones take from them.

use alloc::vec::Vec;

use crate::common::block::Vector;
use crate::common::sample::Picture;

/// Where a block of 4 by 4 samples comes from, for each list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Motion {
    /// 0 where a list is not used.
    pub(super) vectors: [Vector; 2],
    /// Numbers of the references, below 0 for none.
    pub(super) refs: [i8; 2],
    /// Which [`Moment`]s of the picture they are.
    pub(super) slots: [u8; 2],
}

impl Motion {
    pub(super) const NONE: Self = Self {
        vectors: [Vector { x: 0, y: 0 }; 2],
        refs: [-1; 2],
        slots: [0; 2],
    };

    #[inline(always)]
    pub(super) const fn has(&self, list: usize) -> bool {
        self.refs[list] >= 0
    }
}

/// When a reference is shown.
#[derive(Clone, Copy, Debug)]
pub(super) struct Moment {
    pub(super) order: i32,
    pub(super) is_long: bool,
}

/// A picture that others may be predicted from.
#[derive(Debug)]
pub(super) struct Kept {
    pub(super) order: i32,
    pub(super) picture: Picture,
    /// Of the first block in each 16 by 16 samples.
    pub(super) motion: Vec<Motion>,
    /// The references it had.
    pub(super) moments: Vec<Moment>,
}
