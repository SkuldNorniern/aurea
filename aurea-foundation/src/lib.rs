//! Core shared types, errors, platform detection, and events for Aurea. The `aurea` crate re-exports
//! what apps need.
//!
//! Without `std`: geometry, errors, capabilities, pen sampling, hashing and the platform enum. Not
//! there: `Platform::current`, `OsVersion`, `lock`, and the file events `FilesHovered` and
//! `FilesDropped`.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;
#[cfg(all(test, not(feature = "std")))]
extern crate std;

pub mod capability;
/// Error type and result alias.
pub mod error;
pub mod events;
pub mod hash;
#[cfg(feature = "std")]
pub mod os_version;
pub mod pen;
pub mod platform;
#[cfg(feature = "std")]
pub mod sync;

pub use aurea_raster::geometry::point::Point;
pub use aurea_raster::geometry::rect::Rect;
pub use capability::{Capability, CapabilityChecker, Support};
pub use error::{AureaError, AureaResult};
pub use events::{
    EventCallback, GesturePhase, KeyCode, Modifiers, MouseButton, MouseButtons, Occlusion,
    PenPhase, PenSample, PenTapAction, PenTool, PointerKind, ScrollEvent, ScrollPhase,
    ScrollSource, WindowEvent,
};
pub use hash::{FastBuild, FastHasher};
#[cfg(feature = "std")]
pub use os_version::OsVersion;
pub use pen::{PenSampler, PenSampling};
pub use platform::{DesktopPlatform, MobilePlatform, Platform};
#[cfg(feature = "std")]
pub use sync::lock;
