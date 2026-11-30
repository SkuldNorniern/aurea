//! Runtime state: event queue, frame queue, damage region. `FrameScheduler` runs per-frame work, and
//! `aurea` re-exports it with `FrameInfo`.
//!
//! Without `std`: `DamageRegion` and `FrameClock`. The event queue and frame scheduler need a
//! mutex and thread-local state, so they are `std` only.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;
#[cfg(all(test, not(feature = "std")))]
extern crate std;

pub mod damage;
#[cfg(feature = "std")]
pub mod event_queue;
pub mod frame_clock;
#[cfg(feature = "std")]
pub mod frame_queue;

pub use damage::DamageRegion;
#[cfg(feature = "std")]
pub use event_queue::EventQueue;
pub use frame_clock::FrameClock;
#[cfg(feature = "std")]
pub use frame_queue::{FrameCallbackId, FrameInfo, FrameScheduler, TickerId};
