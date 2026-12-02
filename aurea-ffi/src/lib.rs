//! Rust <-> native ABI declarations for Aurea, and the build of its native layer: Win32 on Windows,
//! AppKit on macOS, GTK3 on Linux. Apps use `aurea`, not this crate.
//!
//! Handles are opaque pointers from the platform layer. Most `ng_platform_create_*` calls return
//! one the caller owns, and the doc of each call says how it is freed. `ng_platform_create_submenu`
//! is the exception: the parent menu owns its result.
//!
//! # Safety
//!
//! Every function here is `unsafe` to call. Pass only handles the platform layer gave you and that
//! are still alive, and pointers valid for the length the doc names. Memory returned by the
//! platform is freed with the matching `free` call, not by Rust's allocator.

#[cfg(all(any(target_os = "ios", target_os = "android"), not(feature = "mobile")))]
compile_error!(
    "Aurea's iOS and Android hosts are experimental: enable the `mobile` feature to build them"
);

mod codes;
mod declarations;

pub use codes::*;
pub use declarations::*;
