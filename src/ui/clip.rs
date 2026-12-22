//! [`Clip`]: drawing and the pointer held inside a rect until it ends.

use std::fmt;

use super::frame::Ui;
use super::state::WidgetId;
use crate::AureaResult;
use crate::render::Rect;

/// A clip in force, from [`Ui::begin_clip`]. Draw through [`Self::ui`]; [`Self::end`] or
/// dropping it lifts the clip.
#[must_use = "the clip lifts as soon as this is dropped"]
pub struct Clip<'u, 'a, Id: WidgetId = u32> {
    ui: &'u mut Ui<'a, Id>,
    /// The clip from before; `None` once lifted.
    outer: Option<Option<Rect>>,
}

impl<'u, 'a, Id: WidgetId> Clip<'u, 'a, Id> {
    pub(super) fn begin(ui: &'u mut Ui<'a, Id>, rect: Rect) -> AureaResult<Self> {
        let outer = Some(ui.push_clip(rect)?);
        Ok(Self { ui, outer })
    }

    /// The [`Ui`], clipped.
    pub fn ui(&mut self) -> &mut Ui<'a, Id> {
        self.ui
    }

    /// Lifts the clip.
    pub fn end(mut self) -> AureaResult<()> {
        match self.outer.take() {
            Some(outer) => self.ui.pop_clip(outer),
            None => Ok(()),
        }
    }
}

impl<Id: WidgetId> Drop for Clip<'_, '_, Id> {
    fn drop(&mut self) {
        if let Some(outer) = self.outer.take()
            && let Err(e) = self.ui.pop_clip(outer)
        {
            log::warn!("clip: {e}");
        }
    }
}

impl<Id: WidgetId> fmt::Debug for Clip<'_, '_, Id> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Clip").finish_non_exhaustive()
    }
}
