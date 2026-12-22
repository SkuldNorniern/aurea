//! Game controllers: buttons by place, sticks and triggers, and connect and disconnect.
//!
//! The app polls [`Pads::poll`] on the thread that owns its event loop. Windows
//! (Windows.Gaming.Input, XInput when that does not activate), Linux (evdev), macOS and iOS
//! (GameController) and Android (`InputDevice`) have a backend; other systems build an empty
//! [`Pads`].
//!
//! Pads report only while one of the app's windows has focus, on every system, or on iOS and
//! Android while the app is in front. Focus reaches this module through the windows' events, so
//! the app's event loop must run for them (`Window::poll_events`, `Window::process_frames` or the
//! app's run loop). On focus loss held buttons are released and moved axes zeroed; on regain the
//! pads' state is sent from released, so a button still held shows as pressed. Connections and
//! disconnections come in any state. A canvas embedded in a host's window (the `embed` feature)
//! has no aurea window, so its pads never report.

#[cfg(not(all(
    feature = "gamepad",
    any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )
)))]
mod off;
#[cfg(all(
    feature = "gamepad",
    any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )
))]
mod on;

#[cfg(not(all(
    feature = "gamepad",
    any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )
)))]
pub use off::Pads;
#[cfg(all(
    feature = "gamepad",
    any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )
))]
pub use on::Pads;

#[cfg(all(
    any(target_os = "ios", target_os = "android"),
    not(feature = "gamepad")
))]
pub(crate) use off::set_app_focus;
#[cfg(not(all(
    feature = "gamepad",
    any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )
)))]
pub(crate) use off::{forget_window, watch_window};
#[cfg(all(any(target_os = "ios", target_os = "android"), feature = "gamepad"))]
pub(crate) use on::set_app_focus;
#[cfg(all(
    feature = "gamepad",
    any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )
))]
pub(crate) use on::{forget_window, watch_window};

#[cfg(all(feature = "gamepad", target_os = "android"))]
mod android;
#[cfg(all(feature = "gamepad", target_os = "android"))]
pub(crate) use android::send;
#[cfg(all(target_os = "android", not(feature = "gamepad")))]
pub(crate) use off::send;
#[cfg(all(feature = "gamepad", target_vendor = "apple"))]
mod apple;
#[cfg(all(feature = "gamepad", target_os = "linux"))]
mod evdev;
#[cfg(all(
    feature = "gamepad",
    any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    )
))]
mod state;
#[cfg(all(feature = "gamepad", windows))]
mod win;

/// A pad, for the session: its id is never given to another pad.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PadId(u32);

/// A connected pad, as [`Pads::list`] gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PadInfo {
    /// The pad's id, the same in its events.
    pub id: PadId,
    /// The name the system gives, or a generic one when it gives none.
    pub name: String,
}

/// A change on a pad, from [`Pads::poll`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PadEvent {
    /// A pad was plugged in or found at start.
    Connected(PadId),
    /// A pad was unplugged or stopped answering.
    Disconnected(PadId),
    /// A button went down or up.
    Button {
        /// The pad.
        pad: PadId,
        /// The button, by its place on the pad.
        button: PadButton,
        /// True on press, false on release.
        down: bool,
    },
    /// An axis moved. Raw, no dead zone.
    Axis {
        /// The pad.
        pad: PadId,
        /// The axis.
        axis: PadAxis,
        /// Sticks from -1 to 1 with up positive; triggers from 0 to 1.
        value: f32,
    },
}

/// A button, by its place: the face buttons are south (bottom), east (right), west (left) and
/// north (top), whatever they are labelled.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PadButton {
    /// Bottom face button (A on Xbox).
    South,
    /// Right face button (B on Xbox).
    East,
    /// Left face button (X on Xbox).
    West,
    /// Top face button (Y on Xbox).
    North,
    /// Left shoulder button.
    LeftBumper,
    /// Right shoulder button.
    RightBumper,
    /// Left stick pressed in.
    LeftStick,
    /// Right stick pressed in.
    RightStick,
    /// Back, view or select.
    Select,
    /// Start or menu.
    Start,
    /// The home or guide button.
    Guide,
    /// Directional pad, up.
    DpadUp,
    /// Directional pad, down.
    DpadDown,
    /// Directional pad, left.
    DpadLeft,
    /// Directional pad, right.
    DpadRight,
}

/// An analog axis.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PadAxis {
    /// Left stick, right is positive.
    LeftX,
    /// Left stick, up is positive.
    LeftY,
    /// Right stick, right is positive.
    RightX,
    /// Right stick, up is positive.
    RightY,
    /// Left trigger, 0 at rest and 1 pulled.
    LeftTrigger,
    /// Right trigger, 0 at rest and 1 pulled.
    RightTrigger,
}

/// Whether pads are built in and polled on this platform.
pub(crate) const fn built() -> bool {
    cfg!(all(
        feature = "gamepad",
        any(
            windows,
            target_os = "linux",
            target_os = "android",
            target_vendor = "apple"
        )
    ))
}
