//! Glob-importable set of the types most Aurea apps need.
//!
//! Named imports read better as an app grows; these are for getting started. [`canvas`] and
//! [`native`] each bring one kind of widget, since both have a `Button`, a `Slider` and more.
//! The native widgets at the top of this module are old names and go after one release.

pub use crate::window::{
    CursorGrabMode, CursorIcon, EventCallback, KeyCode, Modifiers, MouseButton, MouseButtons,
    PenPhase, PenSample, PenSampler, PenSampling, PenTool, Window, WindowEvent, WindowId,
    WindowType,
};

#[allow(deprecated)]
#[cfg(feature = "widgets")]
pub use crate::elements::aliases::root::{
    Button, Checkbox, ComboBox, ImageView, Label, ProgressBar, SidebarList, Slider, Spacer,
    SplitOrientation, SplitView, TabBar, TextEditor, TextField, TextView,
};
#[allow(deprecated)]
pub use crate::elements::aliases::root::{Divider, DividerOrientation, Orientation, Stack};
pub use crate::elements::{Axis, Container, Element};
#[doc(hidden)]
#[allow(deprecated)]
pub use crate::paths::DamageRegion;

pub use crate::input::keymap::{Chord, Keymap, Scope};
pub use crate::menu::{MenuBar, MenuShortcut, ShortcutKey, SubMenu};

pub use crate::render::{
    Canvas, Color, DrawingContext, Insets, Paint, PaintStyle, Point, Rect, RendererBackend, Size,
};

/// Plots and scope views.
#[cfg(feature = "ui-graph")]
pub use crate::ui::graph;

pub use crate::{AureaError, AureaResult};

pub use aurea_runtime::{FrameInfo, FrameScheduler, TickerId};

/// What every app needs, whichever widgets it draws with.
mod core {
    pub use crate::input::keymap::{Chord, Keymap, Scope};
    pub use crate::menu::{MenuBar, MenuShortcut, ShortcutKey, SubMenu};
    pub use crate::render::{
        Canvas, Color, DrawingContext, Insets, Paint, PaintStyle, Point, Rect, RendererBackend,
        Size,
    };
    pub use crate::window::{
        CursorGrabMode, CursorIcon, EventCallback, KeyCode, Modifiers, MouseButton, MouseButtons,
        PenPhase, PenSample, PenSampler, PenSampling, PenTool, Window, WindowEvent, WindowId,
        WindowType,
    };
    pub use crate::{AureaError, AureaResult};
    pub use aurea_runtime::{FrameInfo, FrameScheduler, TickerId};
}

/// Windows and drawing, with the canvas UI: [`crate::ui`]'s widgets, [`Ui`](crate::ui::Ui),
/// [`UiState`](crate::ui::UiState) and [`Theme`](crate::ui::Theme).
///
/// ```rust,no_run
/// use aurea::prelude::canvas::*;
/// # fn f(ui: &mut Ui<'_, u8>) -> AureaResult<()> {
/// if Button::new("Save").primary().show(ui, 1, Rect::new(0.0, 0.0, 90.0, 30.0))?.clicked {
///     // save
/// }
/// # Ok(())
/// # }
/// ```
#[cfg(feature = "ui-core")]
pub mod canvas {
    pub use super::core::*;
    pub use crate::ui::*;
}

/// Windows and drawing, with the platform's own widgets from [`crate::elements`].
///
/// ```rust,no_run
/// use aurea::prelude::native::*;
/// # fn f() -> AureaResult<()> {
/// let mut window = Window::new("Notes", (640, 480))?;
/// let stack = Stack::new(Axis::Column)?.child(TextField::new()?)?;
/// window.set_content(stack)?;
/// # Ok(())
/// # }
/// ```
pub mod native {
    pub use super::core::*;
    pub use crate::elements::*;
}
