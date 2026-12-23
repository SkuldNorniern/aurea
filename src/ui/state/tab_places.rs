//! The app's own Tab order.

use std::collections::HashMap;

use aurea_foundation::FastBuild;

use super::{Key, WidgetId};

/// Where each widget comes in the Tab order; those at 0 are not kept.
#[derive(Debug)]
pub(crate) struct TabPlaces<Id> {
    /// The place of the widgets drawn next.
    pub(crate) now: i32,
    set: HashMap<Key<Id>, i32, FastBuild>,
}

impl<Id> Default for TabPlaces<Id> {
    fn default() -> Self {
        Self {
            now: 0,
            set: HashMap::default(),
        }
    }
}

impl<Id: WidgetId> TabPlaces<Id> {
    pub(crate) fn begin(&mut self) {
        self.now = 0;
        self.set.clear();
    }

    pub(crate) fn add(&mut self, key: Key<Id>) {
        if self.now != 0 {
            self.set.insert(key, self.now);
        }
    }

    /// Sorts `order`, the drawing order, by place.
    pub(crate) fn arrange(&self, order: &mut [Key<Id>]) {
        if !self.set.is_empty() {
            order.sort_by_key(|key| self.set.get(key).copied().unwrap_or(0));
        }
    }
}
