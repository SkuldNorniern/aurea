//! Pads without a backend: no `gamepad` feature, or a system without one. `Pads` finds none.

use std::os::raw::c_void;

use super::{PadEvent, PadInfo};

/// Nothing to follow: there are no pads.
pub(crate) fn watch_window(_handle: *mut c_void) {}

/// Nothing to forget: there are no pads.
pub(crate) fn forget_window(_handle: *mut c_void) {}

/// Nothing to set: there are no pads.
#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) fn set_app_focus(_active: bool) {}

/// Nothing to keep: pads are not built in.
#[cfg(target_os = "android")]
pub(crate) fn send(_id: i32, _name: Option<String>, _buttons: u32, _axes: [f32; 6]) {}

/// Game controllers. This build or system has no backend, so no pad is ever listed.
#[derive(Debug, Default)]
pub struct Pads;

impl Pads {
    /// An empty set of pads.
    pub fn new() -> Pads {
        Pads
    }

    /// Adds nothing: there are no pads.
    pub fn poll(&mut self, _events: &mut Vec<PadEvent>) {}

    /// Always empty.
    pub fn list(&self) -> &[PadInfo] {
        &[]
    }
}
