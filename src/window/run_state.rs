//! The first window's place across restarts by `aurea run`, which names a file for it in
//! `AUREA_RUN_STATE`: the window opens where the last run left it, and writes its place there
//! as it moves, since the runner ends a run without warning.

use crate::ffi::{ng_platform_window_get_placement, ng_platform_window_set_placement};
use std::env;
use std::fs;
use std::os::raw::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The window that keeps its place, 0 before it opens.
static FIRST: AtomicUsize = AtomicUsize::new(0);

fn file() -> Option<PathBuf> {
    env::var_os("AUREA_RUN_STATE").map(PathBuf::from)
}

/// A plain window opened: the first one goes where the last run left it.
pub(super) fn opened(handle: *mut c_void) {
    let Some(path) = file() else {
        return;
    };
    if FIRST
        .compare_exchange(0, handle as usize, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let values: Vec<i32> = text
        .split_whitespace()
        .filter_map(|v| v.parse().ok())
        .collect();
    let [x, y, width, height, maximized] = values[..] else {
        return;
    };
    let rect = [x, y, width, height];
    // SAFETY: a live window this module was handed at its creation, and four ints.
    unsafe { ng_platform_window_set_placement(handle, rect.as_ptr(), maximized) };
}

/// A window moved or changed size: the first one writes down where it is.
pub(super) fn moved(handle: *mut c_void) {
    const MAXIMIZED: i32 = 1;
    const MINIMIZED: i32 = 2;
    if handle.is_null() || FIRST.load(Ordering::Relaxed) != handle as usize {
        return;
    }
    let Some(path) = file() else {
        return;
    };
    let mut rect = [0; 4];
    // SAFETY: the window is live while it sends lifecycle notices; room for four ints.
    let state = unsafe { ng_platform_window_get_placement(handle, rect.as_mut_ptr()) };
    // a minimized window has no place worth opening at
    if state < 0 || state & MINIMIZED != 0 {
        return;
    }
    let [x, y, width, height] = rect;
    let maximized = i32::from(state & MAXIMIZED != 0);
    let _ = fs::write(path, format!("{x} {y} {width} {height} {maximized}"));
}
