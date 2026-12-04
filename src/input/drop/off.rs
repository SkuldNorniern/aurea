//! File drops without the `drop-files` feature: none are delivered.

use std::os::raw::{c_char, c_void};
#[cfg(target_os = "android")]
use std::path::PathBuf;

#[cfg(target_os = "android")]
use crate::WindowEvent;

pub(crate) fn deliver(_: *mut c_void, _: u32, _: f64, _: f64, _: *const c_char) {}

#[cfg(target_os = "android")]
pub(crate) fn files_dropped(_: Vec<PathBuf>, _: f64, _: f64) -> Option<WindowEvent> {
    None
}

#[cfg(target_os = "ios")]
pub(crate) unsafe fn dropped(_: *const c_char, _: f64, _: f64) -> Option<crate::WindowEvent> {
    None
}
