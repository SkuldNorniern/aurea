//! What the blocks of a slice have in common.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::picture::{Kept, Moment};
use super::sets::{Active, Order, Scales, Sequence, Settings};
use super::slice::Header;

/// A slice that is read.
pub(super) struct Slice {
    pub(super) header: Header,
    pub(super) sequence: Arc<Sequence>,
    pub(super) settings: Arc<Settings>,
    pub(super) order: Arc<Order>,
    pub(super) scales: Option<Arc<Scales>>,
    /// The references of each list, as places in `moments`.
    pub(super) lists: [Vec<u8>; 2],
    /// When the picture is shown, and its references.
    pub(super) moment: i32,
    pub(super) moments: Vec<Moment>,
    /// The picture whose motion is looked at.
    pub(super) collocated: Option<Arc<Kept>>,
    /// Whether no reference is shown after the picture.
    pub(super) is_forward: bool,
}

impl Slice {
    pub(super) fn new(
        header: Header,
        active: &Active,
        lists: [Vec<u8>; 2],
        (moment, moments): (i32, Vec<Moment>),
    ) -> Self {
        let mut used = lists.iter().flatten();
        let is_forward = used.all(|&slot| moments[usize::from(slot)].order <= moment);
        Self {
            header,
            sequence: Arc::clone(&active.sequence),
            settings: Arc::clone(&active.settings),
            order: Arc::clone(&active.order),
            scales: active.scales.clone(),
            lists,
            moment,
            moments,
            collocated: None,
            is_forward,
        }
    }
}
