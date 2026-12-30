//! Window events, with the gesture phases and occlusion they carry.

use super::key::{KeyCode, KeyboardState, Modifiers};
use super::pen::{PenSample, PenTapAction};
use super::pointer::{MouseButton, MouseButtons, PointerKind};
use super::scroll::ScrollEvent;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::time::Duration;
#[cfg(feature = "std")]
use std::path::PathBuf;

/// A window event delivered to the app. More kinds come in later versions, so a match keeps a
/// `_` arm.
///
/// ```
/// use aurea_foundation::{KeyCode, WindowEvent};
///
/// fn describe(event: &WindowEvent) -> &'static str {
///     match event {
///         WindowEvent::CloseRequested => "close",
///         WindowEvent::KeyInput { key: KeyCode::Escape, pressed: true, .. } => "escape",
///         WindowEvent::Resized { .. } => "resized",
///         _ => "other",
///     }
/// }
///
/// assert_eq!(describe(&WindowEvent::Focused), "other");
/// assert_eq!(describe(&WindowEvent::CloseRequested), "close");
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum WindowEvent {
    /// The user asked to close the window.
    CloseRequested,
    /// The window is closing because the app called `Window::close`. A sheet over a window closed
    /// so closes with it, and gets `Closed` too. The last event of a window.
    Closed,
    /// The window's content size changed.
    Resized {
        /// Width in logical pixels.
        width: u32,
        /// Height in logical pixels.
        height: u32,
        /// Physical pixels a logical pixel takes on the window's screen now.
        scale: f32,
        /// Width the canvas draws at, in physical pixels: what a GPU surface should be.
        canvas_width: u32,
        /// Height the canvas draws at, in physical pixels.
        canvas_height: u32,
    },
    /// The window moved on screen.
    Moved {
        /// Left edge on screen.
        x: i32,
        /// Top edge on screen.
        y: i32,
    },
    /// The window gained keyboard focus.
    Focused,
    /// The window lost keyboard focus.
    Unfocused,
    /// The window was minimized.
    Minimized,
    /// The window was restored from minimized.
    Restored,
    /// Where the pen will likely be next, ahead of its real samples, on systems that predict it
    /// (iOS). Draw it as a provisional tail of the stroke and drop it at the next [`Self::Pen`]:
    /// the stroke then seems to keep up with the pen.
    PenPredicted(PenSample),
    /// A pen's own gesture: a double tap on an Apple Pencil, or a squeeze of a Pencil Pro.
    PenTap {
        /// A squeeze rather than a tap.
        squeeze: bool,
        /// What the user set this gesture to do in the system's settings, for the app to follow.
        action: PenTapAction,
    },
    /// The system is short of memory: drop caches that can be rebuilt. On iOS an app that does not
    /// may be stopped.
    MemoryWarning,
    /// The display scale factor changed.
    ScaleFactorChanged {
        /// New scale factor.
        scale_factor: f32,
    },
    /// The rendering surface was lost.
    SurfaceLost,
    /// The rendering surface was recreated.
    SurfaceRecreated,
    /// The pointer came into the window.
    MouseEntered,
    /// The pointer left the window.
    MouseExited,
    /// Pointer position in logical pixels, relative to the window's content (below any title bar or
    /// menu bar).
    MouseMove {
        /// Horizontal pointer position.
        x: f64,
        /// Vertical pointer position.
        y: f64,
        /// Buttons held down.
        buttons: MouseButtons,
        /// Modifier keys held down.
        modifiers: Modifiers,
        /// What moved the pointer.
        pointer: PointerKind,
        /// When the event happened.
        time: Duration,
    },
    /// Unaccelerated mouse movement.
    RawMouseMotion {
        /// Horizontal movement.
        delta_x: f64,
        /// Vertical movement.
        delta_y: f64,
        /// When the event happened. Moves that queued up add into one, with the time of the last.
        time: Duration,
    },
    /// A button went down or up, at the same kind of position as [`WindowEvent::MouseMove`].
    MouseButton {
        /// The button that changed.
        button: MouseButton,
        /// True when the button went down.
        pressed: bool,
        /// Modifier keys held down.
        modifiers: Modifiers,
        /// Horizontal pointer position.
        x: f64,
        /// Vertical pointer position.
        y: f64,
        /// Clicks in quick succession, including this one.
        click_count: u8,
        /// What pressed the button: a pen's contact is sent as [`WindowEvent::Pen`] too, so a
        /// drawing can drop this copy of it.
        pointer: PointerKind,
        /// When the event happened.
        time: Duration,
    },
    /// Content scrolled, by a wheel, a trackpad or fingers. See [`ScrollEvent`].
    Scroll(ScrollEvent),
    /// A key was pressed or released.
    KeyInput {
        /// The key that changed.
        key: KeyCode,
        /// True when the key went down.
        pressed: bool,
        /// Modifier keys held down.
        modifiers: Modifiers,
    },
    /// Files dragged over the window, at a position in its content.
    #[cfg(feature = "std")]
    FilesHovered {
        /// Paths of the dragged files.
        paths: Vec<PathBuf>,
        /// Horizontal pointer position.
        x: f64,
        /// Vertical pointer position.
        y: f64,
    },
    /// The drag of `FilesHovered` files left or was called off.
    FilesHoverEnded,
    /// Files dropped on the window, at a position in its content.
    #[cfg(feature = "std")]
    FilesDropped {
        /// Paths of the dropped files.
        paths: Vec<PathBuf>,
        /// Horizontal pointer position.
        x: f64,
        /// Vertical pointer position.
        y: f64,
    },
    /// Text typed into the window, to insert.
    TextInput {
        /// Text to insert.
        text: String,
    },
    /// Text an input method is still composing, such as a Hangul syllable being built or a kana run
    /// before conversion.
    ImePreedit {
        /// Text still being composed.
        text: String,
        /// Cursor position within `text`, if shown.
        cursor: Option<usize>,
    },
    /// The input method asks the focused editor to select text, to convert or correct it. The next
    /// [`TextInput`](Self::TextInput) or [`ImePreedit`](Self::ImePreedit) takes its place; an
    /// empty `TextInput` deletes it. Both ends count characters from the end of the selection,
    /// negative before it.
    ImeSelect {
        /// Where the text to select starts.
        from: i32,
        /// Where it ends.
        to: i32,
    },
    /// A pen on or over a tablet or a pen display. Every host also sends the pen's contact as
    /// mouse events, and those are what widgets react to; this carries what a drawing needs on top
    /// (pressure, tilt, every sample between frames), so a `UiState` fed only `Pen` events never
    /// hovers or presses anything.
    Pen(PenSample),
    /// Consecutive actual pen readings, oldest first, when desktop pen batching is
    /// enabled. Samples keep their individual phase, pressure, modifiers and time.
    /// Other input events form batch boundaries; predicted readings stay separate.
    PenBatch(Vec<PenSample>),
    /// A finger held still for a while: what a right click is on a mouse. The press under it is
    /// dropped, so lifting clicks nothing.
    LongPress {
        /// Pointer x.
        x: f64,
        /// Pointer y.
        y: f64,
    },
    /// The press under the pointer is dropped; nothing clicks. Sent in place of a release when the
    /// system takes a touch, and before [`WindowEvent::LongPress`] so a drawing can drop a stroke
    /// begun on press.
    PressCancelled,
    /// A pinch: the content should grow by `factor` about (`x`, `y`), in logical pixels. Two
    /// fingers moving together come as [`WindowEvent::Scroll`] instead.
    Magnify {
        /// How much bigger since the last one: above 1 grows, below 1 shrinks.
        factor: f64,
        /// Where the fingers meet, horizontally.
        x: f64,
        /// Where the fingers meet, vertically.
        y: f64,
    },
    /// A twist: the content should turn by `radians` about (`x`, `y`), in logical pixels. Positive
    /// turns clockwise on screen, as `PanZoom` rotation does.
    Rotate {
        /// How far it turned since the last one, in radians.
        radians: f64,
        /// Where the fingers meet, horizontally.
        x: f64,
        /// Where the fingers meet, vertically.
        y: f64,
    },
    /// Two fingers on a touch screen, as totals since they landed, so a view solved from its
    /// pose at [`GesturePhase::Began`] does not drift or lose a clamped zoom. Sent along with
    /// the wheel, [`Self::Magnify`] and [`Self::Rotate`]; follow one or the other. Touchpads send
    /// only those.
    Gesture {
        /// Where the gesture is now.
        phase: GesturePhase,
        /// Where the fingers meet now, horizontally.
        x: f64,
        /// Where the fingers meet now, vertically.
        y: f64,
        /// How far they moved since they landed, horizontally.
        dx: f64,
        /// How far they moved since they landed, vertically.
        dy: f64,
        /// How much further apart they are than when they landed: above 1 is apart.
        scale: f64,
        /// How far they turned since they landed, in radians, past a half turn too. Positive is
        /// clockwise on screen. Stays 0 until the turn is more than a pinch's jitter.
        turn: f64,
    },
    /// Two or more fingers landed and lifted together without moving, on a touch screen.
    FingerTap {
        /// How many fingers.
        fingers: u8,
        /// Where the first two met, horizontally.
        x: f64,
        /// Where the first two met, vertically.
        y: f64,
    },
    /// The app is going to the background and may be stopped: flush what must not be lost.
    /// `time_left` is what iOS gives; call `aurea::app::suspend_done` when through. Android gives
    /// no number, so `None`: keep it short, some seconds at most.
    Suspending {
        /// How long the system gives, if it says.
        time_left: Option<Duration>,
    },
    /// Heat or battery saving moved, on iOS and Android: read `aurea::platform::device` again.
    DeviceChanged,
    /// The system's languages changed, noticed on iOS and Android as the app comes back: read
    /// `aurea::locale::locales` again.
    LocaleChanged,
    /// A hardware keyboard came or went, on iOS and Android.
    KeyboardConnected {
        /// True when one is connected now.
        connected: bool,
    },
    /// The app was asked to open files, or another launch came here: see `aurea::app::take_opened`,
    /// and show the window. Sent to every window, and to no one before the first.
    OpenRequested,
    /// Other windows now cover more or less of this one, or it was minimized or restored; see
    /// [`Occlusion`]. An app can pause work no one sees, or warn when its window is hidden.
    OcclusionChanged(Occlusion),
    /// The window entered or left fullscreen, by `Window::set_fullscreen` or by the user or the
    /// window manager. The new size comes as [`Self::Resized`], before this event or after it.
    FullscreenChanged(bool),
    /// A monitor was plugged in or out, or the screens were arranged or resized anew; see
    /// `aurea::window::Monitor::all`. Sent to every window.
    MonitorsChanged,
    /// The system switched between light and dark appearance. Sent to every window; see
    /// `aurea::platform::prefers_dark` for the current setting.
    ThemeChanged {
        /// True when the system now prefers dark.
        dark: bool,
    },
    /// Caps Lock turned on or off, or the keys now type other letters, as after a switch of the
    /// input source. Sent to every window; see `Window::keyboard_state` for the current state.
    /// Desktop only.
    KeyboardChanged(KeyboardState),
    /// A drag from another of the app's windows came over this one, moved, left or was let go, or
    /// one of this window's was answered there. `UiState::handle_event` reads the rest: draw a
    /// frame.
    DragPassing,
}

/// Where a [`WindowEvent::Gesture`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GesturePhase {
    /// The second finger landed; the totals start here.
    Began,
    /// A finger moved.
    Moved,
    /// A finger lifted. The one left pans as [`WindowEvent::Scroll`].
    Ended,
    /// The system took the touches: put the view back.
    Cancelled,
}

/// How much of a window shows on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Occlusion {
    /// All of it shows.
    #[default]
    Visible,
    /// Other windows cover part of it. Windows only. Elsewhere it reads as visible or covered.
    PartlyCovered,
    /// None of it shows: covered, minimized, off screen, or on another virtual desktop.
    Covered,
}

impl Occlusion {
    /// The level the platform layer hands over: 0 visible, 1 partly covered, 2 covered.
    ///
    /// ```
    /// use aurea_foundation::Occlusion;
    ///
    /// assert_eq!(Occlusion::from_raw(0), Occlusion::Visible);
    /// assert_eq!(Occlusion::from_raw(1), Occlusion::PartlyCovered);
    /// assert_eq!(Occlusion::from_raw(2), Occlusion::Covered);
    /// ```
    pub fn from_raw(level: i32) -> Self {
        match level {
            1 => Self::PartlyCovered,
            2 => Self::Covered,
            _ => Self::Visible,
        }
    }
}

/// An application's window-event handler.
pub type EventCallback = Rc<dyn Fn(&WindowEvent)>;
