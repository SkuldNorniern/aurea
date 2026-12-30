//! Raw mouse deltas.

use std::os::raw::c_void;

use crate::WindowEvent;
use crate::ffi::callbacks::event_time;
use crate::window::push_window_event;

/// Queues a raw mouse delta for `window`, moved `age` seconds ago.
pub(crate) fn deliver(window: *mut c_void, delta_x: f64, delta_y: f64, age: f64) {
    let event = WindowEvent::RawMouseMotion {
        delta_x,
        delta_y,
        time: event_time(age),
    };
    push_window_event(window, event);
}
