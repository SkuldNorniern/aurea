//! The accessibility calls without the `accessibility` feature. Same names and signatures, no work.

#![allow(missing_docs)]

use std::fmt;
use std::marker::PhantomData;

use super::{AccessibilityTree, AccessibleAction, Node, Role};
#[cfg(any(test, feature = "test-harness"))]
use super::{Action, ActionData};
use crate::render::Rect;
use crate::ui::frame::Ui;
use crate::ui::state::{Key, Sense, UiState, WidgetId};

/// Never built without the feature. `UiState` keeps the field so its layout is the same either way.
#[allow(dead_code)]
pub(crate) struct Bridge<Id>(PhantomData<fn(Id)>);

impl<Id> fmt::Debug for Bridge<Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessibilityBridge")
    }
}

#[derive(Debug, Default)]
pub(crate) struct Generation;

impl Generation {
    #[inline]
    pub(crate) fn advance(&mut self) {}
}

impl<Id: WidgetId> Ui<'_, Id> {
    #[inline]
    pub fn accessible_label(&mut self, _: Id, _: u16, _: &str) {}

    #[inline]
    pub fn accessible(&mut self, _: Id, _: u16, _: Node) {}

    #[inline]
    pub fn accessible_text(&mut self, _: Id, _: u16, _: Rect, _: &str) {}

    #[inline]
    pub fn accessibility_actions(&mut self, _: Id, _: u16) -> Vec<AccessibleAction> {
        Vec::new()
    }

    #[inline]
    pub(crate) fn with_accessible(&mut self, _: Id, _: u16, _: impl FnOnce(&mut Node)) {}

    #[inline]
    pub(crate) fn accessible_adjust(&mut self, _: Id, _: u16, _: &mut f32, _: (f32, f32), _: f32) {}

    #[inline]
    pub(crate) fn accessible_range(
        &mut self,
        _: Id,
        _: u16,
        _: Role,
        _: f32,
        _: (f32, f32),
        _: f32,
    ) {
    }

    #[inline]
    pub(crate) fn accessible_description(
        &mut self,
        _: Id,
        _: u16,
        _: Role,
        _: &str,
        _: Option<&str>,
    ) {
    }

    #[inline]
    pub(crate) fn accessible_region(&mut self, _: Id, _: u16, _: Rect) {}

    #[inline]
    pub(crate) fn accessible_menu_row(&mut self, _: Rect, _: usize, _: usize) {}

    #[inline]
    pub(crate) fn accessible_modal(&mut self) {}

    #[inline]
    pub(crate) fn accessible_card_begin(&mut self) {}

    #[inline]
    pub(crate) fn accessible_card_end(&mut self) {}

    #[inline]
    pub(crate) fn accessible_dialog(&mut self, _: Id, _: u16, _: Role, _: &str, _: &str) {}
}

impl<Id: WidgetId> UiState<Id> {
    /// Keeps the tree for [`Self::accessibility_snapshot`] when no screen reader is active. Does
    /// nothing without the `accessibility` feature.
    #[inline]
    pub fn set_accessibility_snapshots(&mut self, _: bool) {}

    /// The tree of the last frame. Always empty without the `accessibility` feature.
    #[inline]
    pub fn accessibility_snapshot(&self) -> AccessibilityTree {
        AccessibilityTree::default()
    }

    /// Nothing is kept without the feature, so nothing can be asked.
    #[cfg(any(test, feature = "test-harness"))]
    pub(crate) fn accessibility_request(
        &mut self,
        _: u64,
        _: Action,
        _: Option<ActionData>,
    ) -> bool {
        false
    }

    #[inline]
    pub(crate) fn accessibility_begin(&mut self) {}

    #[inline]
    pub(crate) fn accessibility_focused(&mut self, _: bool) {}

    #[inline]
    pub(crate) fn accessibility_register(
        &mut self,
        _: Key<Id>,
        _: Rect,
        _: Sense,
        _: bool,
        _: bool,
    ) {
    }

    #[inline]
    pub(crate) fn accessibility_finish(&mut self) {}
}
