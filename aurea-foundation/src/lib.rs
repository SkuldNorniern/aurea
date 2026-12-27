//! Core shared types, errors, platform detection, and events for Aurea. The `aurea` crate
//! re-exports what apps need.
//!
//! Without `std`: geometry, errors, capabilities, pen sampling, hashing, the platform (`Other` on
//! bare metal) and spin locks. Not there: `OsVersion`, and the file events `FilesHovered` and
//! `FilesDropped`.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;
#[cfg(all(test, not(feature = "std")))]
extern crate std;

mod axis;
pub mod capability;
mod debug;
/// Error type and result alias.
pub mod error;
pub mod events;
// `hash` and `sync` are for the other aurea crates, no stability promise
#[doc(hidden)]
pub mod hash;
#[cfg(feature = "std")]
pub mod os_version;
pub mod pen;
pub mod platform;
#[doc(hidden)]
pub mod sync;

pub use aurea_raster::geometry::insets::Insets;
pub use aurea_raster::geometry::point::Point;
pub use aurea_raster::geometry::rect::Rect;
pub use aurea_raster::geometry::size::Size;
pub use axis::Axis;
pub use capability::{Capability, CapabilityChecker, Support};
pub use error::{AureaError, AureaResult};
pub use events::{
    EventCallback, GesturePhase, KeyCode, KeyboardState, Modifiers, MouseButton, MouseButtons,
    Occlusion, PenPhase, PenSample, PenTapAction, PenTool, PointerKind, ScrollEvent, ScrollPhase,
    ScrollSource, WindowEvent,
};
#[doc(hidden)]
pub use hash::{FastBuild, FastHasher};
#[cfg(feature = "std")]
pub use os_version::OsVersion;
pub use pen::{PenSampler, PenSampling};
pub use platform::{DesktopPlatform, MobilePlatform, Platform};
