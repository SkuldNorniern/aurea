//! Core shared types, errors, platform detection, and events for Aurea. The `aurea` crate re-exports
//! what apps need.

pub mod capability;
/// Error type and result alias.
pub mod error;
pub mod events;
pub mod hash;
pub mod os_version;
pub mod pen;
pub mod platform;
pub mod sync;

pub use capability::{Capability, CapabilityChecker, Support};
pub use error::{AureaError, AureaResult};
pub use events::{
    EventCallback, GesturePhase, KeyCode, Modifiers, MouseButton, MouseButtons, Occlusion,
    PenPhase, PenSample, PenTapAction, PenTool, PointerKind, ScrollEvent, ScrollPhase,
    ScrollSource, WindowEvent,
};
pub use hash::{FastBuild, FastHasher};
pub use os_version::OsVersion;
pub use pen::{PenSampler, PenSampling};
pub use platform::{DesktopPlatform, MobilePlatform, Platform};
pub use aurea_raster::geometry::point::Point;
pub use aurea_raster::geometry::rect::Rect;
pub use sync::lock;
