//! Handlers stored by id. A widget keeps its handler here under an id it allocates, and the native
//! side calls the handler back by that id. Apps set handlers through the widget APIs, not here.

mod callback;
pub mod custom;
pub mod elements;
pub mod menu;
pub mod window;

use std::os::raw::c_void;

#[inline]
pub(crate) fn handle_key(handle: *mut c_void) -> usize {
    handle as usize
}
