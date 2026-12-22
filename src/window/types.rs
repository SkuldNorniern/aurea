use std::collections::HashMap;
use std::os::raw::c_void;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

/// What kind of window [`Window::with_type`](crate::Window::with_type) makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WindowType {
    /// An application window with a title bar and minimize and maximize buttons.
    Normal,
    /// Borderless and on top (Windows).
    Popup,
    /// Floating, with a small title bar and no taskbar entry (Windows).
    Tool,
    /// The same as `Tool` on Windows.
    Utility,
    /// A dialog-style window that [`Window::sheet`](crate::Window::sheet) attaches to a parent
    /// (Windows, macOS and Linux). Made with `with_type` it has no parent.
    Sheet,
    /// A dialog frame with no minimize or maximize buttons (Windows). It is not modal;
    /// [`Window::sheet`](crate::Window::sheet) is.
    Dialog,
}

/// A window's id. Each id is handed out once per process and never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(u64);

static NEXT_WINDOW_ID: AtomicU64 = AtomicU64::new(1);

static IDS_BY_HANDLE: LazyLock<Mutex<HashMap<usize, WindowId>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

impl WindowId {
    pub(crate) fn claim(handle: *mut c_void) -> Self {
        let id = Self(NEXT_WINDOW_ID.fetch_add(1, Ordering::Relaxed));
        IDS_BY_HANDLE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(handle as usize, id);
        id
    }

    pub(crate) fn forget(handle: *mut c_void) {
        IDS_BY_HANDLE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(handle as usize));
    }

    pub(crate) fn of_handle(handle: *mut c_void) -> Option<Self> {
        IDS_BY_HANDLE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(handle as usize))
            .copied()
    }

    pub(crate) fn of_key(key: usize) -> Option<Self> {
        IDS_BY_HANDLE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .copied()
    }

    /// The raw value, for logging or as a key of the caller's own.
    pub fn get(self) -> u64 {
        self.0
    }
}

/// The cursor shown over a window's content.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum CursorIcon {
    /// The platform's default cursor.
    #[default]
    Default = 0,
    /// A hand, for something clickable.
    Pointer = 1,
    /// An I-beam, for text that can be edited or selected.
    Text = 2,
    /// A crosshair.
    Crosshair = 3,
    /// Four-way arrows, for moving.
    Move = 4,
    /// Left-right arrows, like a slider or a column edge.
    ResizeHorizontal = 5,
    /// Up-down arrows, like a row edge.
    ResizeVertical = 6,
    /// A circle with a slash, for a blocked action.
    NotAllowed = 7,
    /// The busy cursor.
    Wait = 8,
    /// Diagonal arrows from top-left to bottom-right, like a corner handle.
    ResizeNwSe = 9,
    /// Diagonal arrows from top-right to bottom-left, like a corner handle.
    ResizeNeSw = 10,
}

/// How hard [`Window::request_attention`](crate::Window::request_attention) asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Attention {
    /// One nudge: a flash or a bounce.
    Info,
    /// Keeps flashing or bouncing until the window comes to the front.
    Critical,
}

/// `true` is [`Attention::Critical`], `false` is [`Attention::Info`].
impl From<bool> for Attention {
    fn from(critical: bool) -> Self {
        if critical { Self::Critical } else { Self::Info }
    }
}

/// How [`Window::set_cursor_grab`](crate::Window::set_cursor_grab) holds the cursor.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CursorGrabMode {
    /// The cursor is free.
    None = 0,
    /// The cursor stays inside the window.
    Confined = 1,
    /// The cursor is held in place and motion arrives as raw deltas.
    Locked = 2,
}
