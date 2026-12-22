//! Frame scheduling, damage tracking and queued window events for the UI loop. `aurea` re-exports
//! `FrameScheduler`, `FrameInfo`, `TickerId` and `FrameCallbackId`.
//!
//! Without `std`: `DamageRegion` and `FrameClock`. The event queue and frame scheduler need a
//! mutex and thread-local state, so they are `std` only.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;
#[cfg(all(test, not(feature = "std")))]
extern crate std;

pub mod damage;
// for `aurea`, no stability promise
#[doc(hidden)]
#[cfg(feature = "std")]
pub mod event_queue;
#[doc(hidden)]
pub mod frame_clock;
#[cfg(feature = "std")]
pub mod frame_queue;

pub use damage::DamageRegion;
#[doc(hidden)]
#[cfg(feature = "std")]
pub use event_queue::EventQueue;
#[doc(hidden)]
pub use frame_clock::FrameClock;
#[cfg(feature = "std")]
pub use frame_queue::{FrameCallbackId, FrameInfo, FrameScheduler, TickerId};
