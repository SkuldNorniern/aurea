//! Finds widgets that share an id in one frame. Debug builds only.

use super::Key;
use crate::render::Rect;
#[cfg(debug_assertions)]
use aurea_foundation::FastBuild;
#[cfg(debug_assertions)]
use std::collections::HashMap;
#[cfg(debug_assertions)]
use std::collections::hash_map::Entry;
use std::fmt::Debug;
use std::hash::Hash;

/// An id two widgets took in one frame, so they share its focus, press and animation. Read them
/// with `Harness::duplicate_ids`. Debug builds find them, release builds never do.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct DuplicateId<Id> {
    /// The id both took.
    pub id: Id,
    /// The part of it they met on.
    pub part: u16,
    /// Where it was taken first.
    pub first: Rect,
    /// Where it was taken again.
    pub second: Rect,
}

#[derive(Debug)]
pub(super) struct Duplicates<Id> {
    /// Where each key was taken this frame. Keeps its capacity between frames.
    #[cfg(debug_assertions)]
    taken: HashMap<Key<Id>, Rect, FastBuild>,
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub(super) found: Vec<DuplicateId<Id>>,
}

impl<Id> Default for Duplicates<Id> {
    fn default() -> Self {
        Self {
            #[cfg(debug_assertions)]
            taken: Default::default(),
            found: Vec::new(),
        }
    }
}

#[cfg(debug_assertions)]
impl<Id: Copy + Eq + Hash + Debug> Duplicates<Id> {
    pub(super) fn begin(&mut self) {
        self.taken.clear();
    }

    /// Notes that `key` is at `rect`. The same key at the same rect is one widget asking again.
    /// Each id is reported once.
    pub(super) fn claim(&mut self, key: Key<Id>, rect: Rect) {
        match self.taken.entry(key) {
            Entry::Vacant(free) => {
                free.insert(rect);
            }
            Entry::Occupied(taken) => {
                let first = *taken.get();
                if bits(first) == bits(rect) || self.found.iter().any(|d| d.id == key.id) {
                    return;
                }
                log::warn!(
                    "two widgets share the id {:?} (part {}), at {first:?} and {rect:?}: they \
                     share focus, press and animation. Give each its own id.",
                    key.id,
                    key.part,
                );
                self.found.push(DuplicateId {
                    id: key.id,
                    part: key.part,
                    first,
                    second: rect,
                });
            }
        }
    }
}

#[cfg(not(debug_assertions))]
impl<Id: Copy + Eq + Hash + Debug> Duplicates<Id> {
    pub(super) fn begin(&mut self) {}

    pub(super) fn claim(&mut self, _key: Key<Id>, _rect: Rect) {}
}

#[cfg(debug_assertions)]
fn bits(r: Rect) -> [u32; 4] {
    [r.x, r.y, r.width, r.height].map(f32::to_bits)
}
