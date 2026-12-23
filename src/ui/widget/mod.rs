//! The top layer: widgets, each a few components and one call to [`Ui::interact`].

pub mod adorn;
pub mod async_image;
pub(crate) mod beside;
pub mod button;
pub mod chip;
#[cfg(feature = "ui-color")]
pub mod color;
#[cfg(feature = "ui-color")]
pub use color::{swatch, wheel};
pub mod dial;
pub mod dialog;
pub mod disclosure;
#[cfg(feature = "ui-dock")]
pub mod dock;
pub mod dropdown;
pub mod empty;
#[cfg(feature = "ui-graph")]
pub mod graph;
pub mod link;
pub mod look;
pub mod pager;
pub(crate) mod popup;
pub mod progress;
pub mod radio;
pub(crate) mod repeat;
pub mod ruler;
pub mod scroll;
pub mod segmented;
pub mod sheet;
pub mod slider;
pub mod splitter;
pub mod stepper;
pub mod tabs;
#[cfg(feature = "ui-text-edit")]
pub mod text_area;

/// The multiline editor's state, which a `TextEdit` holds when `ui-text-edit` is on.
#[cfg(feature = "ui-text-edit")]
pub(crate) use text_area::EditorView as Multiline;
#[cfg(not(feature = "ui-text-edit"))]
pub(crate) type Multiline = ();
pub mod text_field;
pub mod toast;
pub mod toggle;
pub(crate) mod tooltip;
pub mod tree;
#[cfg(feature = "ui-video")]
pub mod video;
pub mod window_bar;

use super::frame::{Response, Ui};
use super::state::WidgetId;
use crate::AureaResult;
use crate::render::Rect;

/// Something drawn at a rect that answers input.
///
/// A widget does nothing until shown, so building one and dropping it warns:
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// aurea::ui::Button::new("Save").primary();
/// ```
pub trait Widget<Id: WidgetId> {
    /// Draws the widget at `rect` and reports what happened.
    fn show(self, ui: &mut Ui<'_, Id>, id: Id, rect: Rect) -> AureaResult<Response>;
}

impl<Id: WidgetId> Ui<'_, Id> {
    /// Shows `widget` as `id` at `rect`.
    pub fn add(&mut self, id: Id, rect: Rect, widget: impl Widget<Id>) -> AureaResult<Response> {
        widget.show(self, id, rect)
    }
}
