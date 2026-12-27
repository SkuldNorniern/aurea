//! A native window: its title, size, content and menu bar, and the events it gets. Make one with
//! [`Window::new`], set its content, then either [`Window::run`] for the platform loop or poll it
//! yourself with [`Window::poll_events`] or [`Window::wait_events`].
//!
//! ```rust,no_run
//! use aurea::Window;
//! use aurea::elements::Label;
//!
//! # fn main() -> aurea::AureaResult<()> {
//! let mut window = Window::new("Notes", (640, 480))?;
//! window.set_content(Label::new("Hello")?)?;
//! window.show();
//! window.run()
//! # }
//! ```

mod appearance;
mod chrome;
#[doc(hidden)]
pub mod clipboard;
mod close;
mod content;
mod create;
mod cursor;
mod events;
mod frames;
#[cfg(feature = "zengpu")]
mod gpu;
mod ime;
mod input;
mod lifecycle;
mod manager;
mod monitor;
pub(crate) mod native;
pub(crate) mod placement;
pub(crate) mod proxy;
mod run_state;
mod shared;
mod sheet;
mod shortcuts;
mod size;
#[cfg(feature = "wgpu")]
mod surface;
mod types;
mod visibility;

pub(crate) use crate::registry::window::push_window_event;
use aurea_foundation::opaque_debug;
pub use aurea_foundation::{
    EventCallback, GesturePhase, KeyCode, KeyboardState, Modifiers, MouseButton, MouseButtons,
    Occlusion, PenPhase, PenSample, PenSampler, PenSampling, PenTapAction, PenTool, PointerKind,
    ScrollEvent, ScrollPhase, ScrollSource, WindowEvent,
};
pub use chrome::TitleBar;
#[allow(deprecated)]
pub use clipboard::{clipboard_text, set_clipboard_text};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(crate) use close::close_all;
pub(crate) use close::mark_closed;
#[cfg(feature = "clipboard")]
pub(crate) use create::require_ui_for_clipboard;
pub(crate) use create::{acquire_platform, forget_handle, release_platform, require_ui};
pub use manager::WindowManager;
pub use monitor::{Monitor, ScreenRect};
pub use proxy::{WindowClosed, WindowProxy};
pub use types::{Attention, CursorGrabMode, CursorIcon, WindowId, WindowType};

use crate::elements::{Element, NativeElement};
#[cfg(feature = "wgpu")]
use crate::integration::NativeWindowHandle;
use crate::menu::MenuBar;
use crate::render::{Point, Size};
use aurea_foundation::{CapabilityChecker, Platform};
use aurea_runtime::{DamageRegion, EventQueue};
use close::CloseFlags;
use events::pump_platform_events;
use shared::Shared;
use std::os::raw::c_void;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// Where a window sits, to put it back there on the next start: the frame's rect while not
/// maximized, kept while it is, in the platform's screen units (pixels on Windows, points on
/// macOS, GTK's logical pixels on Linux), not [`Window::size`]'s content size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct WindowPlacement {
    /// The frame's left edge.
    pub x: i32,
    /// The frame's top edge.
    pub y: i32,
    /// The frame's width.
    pub width: i32,
    /// The frame's height.
    pub height: i32,
    /// Whether it fills the screen's work area. On macOS: zoomed.
    pub maximized: bool,
    /// Whether it is minimized; [`Window::set_placement`] does not minimize.
    pub minimized: bool,
}

impl WindowPlacement {
    /// A frame at `position` of `size`, in the platform's screen units, neither maximized nor
    /// minimized: for putting back a placement the app saved.
    ///
    /// ```
    /// use aurea::window::WindowPlacement;
    ///
    /// let placement = WindowPlacement::new((-1200, 40), (800, 600)).maximized(true);
    /// assert_eq!((placement.x, placement.width, placement.maximized), (-1200, 800, true));
    /// ```
    pub fn new(position: impl Into<Point<i32>>, size: impl Into<Size<i32>>) -> Self {
        let (position, size) = (position.into(), size.into());
        Self {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
            maximized: false,
            minimized: false,
        }
    }

    /// Sets whether it fills the screen's work area.
    #[must_use]
    pub const fn maximized(mut self, maximized: bool) -> Self {
        self.maximized = maximized;
        self
    }

    /// Sets whether it is minimized.
    #[must_use]
    pub const fn minimized(mut self, minimized: bool) -> Self {
        self.minimized = minimized;
        self
    }
}

/// What a window shows: the control attached, and the element that brought it.
type Content = (NativeElement, Box<dyn Element>);

/// A native platform window with menu, content, and event handling.
pub struct Window {
    handle: *mut c_void,
    menu_bar: Option<MenuBar>,
    content: Option<Content>,
    platform: Platform,
    capabilities: CapabilityChecker,
    damage: Mutex<DamageRegion>,
    shared: Rc<Shared>,
    event_queue: Arc<EventQueue>,
    id: WindowId,
    /// The handle a wgpu surface takes, where the platform gives one: none under X11 when aurea was
    /// built without the X11-XCB development files.
    #[cfg(feature = "wgpu")]
    surface_handle: Arc<Option<NativeWindowHandle>>,
    window_type: WindowType,
    close_flags: Arc<CloseFlags>,
}

/// What [`Window::on_close_request`] does when the person closes the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CloseAnswer {
    /// Close it now.
    Close,
    /// Keep it open.
    Keep,
    /// Keep it open and ask nothing more until [`Window::answer_close`].
    Wait,
}

impl From<bool> for CloseAnswer {
    fn from(close: bool) -> Self {
        if close { Self::Close } else { Self::Keep }
    }
}

opaque_debug! {
    [] Window, "Window" { id, window_type }
}
