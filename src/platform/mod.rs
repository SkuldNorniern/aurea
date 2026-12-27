//! The device and system the app runs on: what it can do, its look and screen, and its settings.
//!
//! ```
//! use aurea::platform::{is_touch_active, prefers_dark, screen};
//!
//! let row = if is_touch_active() { 44.0 } else { 24.0 };
//! let _ = (row, prefers_dark(), screen().safe_area);
//! ```

#[doc(hidden)]
pub mod handles;
pub(crate) mod presentation;
#[cfg(feature = "wgpu")]
mod rwh;
mod system;
#[doc(hidden)]
pub mod ui_thread;
#[cfg(feature = "zengpu")]
pub(crate) mod zengpu;

pub use crate::appearance::{double_click, is_motion_reduced, prefers_dark};
pub use crate::device::{Device, Thermal, device};
pub use crate::screen::{Screen, screen, simulate_screen};
pub use aurea_foundation::{
    Capability, CapabilityChecker, DesktopPlatform, MobilePlatform, OsVersion, Platform, Support,
};
pub(crate) use system::wheel_line_pixels;
pub use system::{
    WheelScroll, beep, gpu_support, is_touch, is_touch_active, set_high_frame_rate, trim_memory,
    wheel_scroll,
};
pub use ui_thread::is_ui_thread;
