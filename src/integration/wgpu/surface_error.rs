//! Handling a wgpu surface that fails to give a texture, for a window or canvas made with the
//! `wgpu` feature. Classify the failure, then tell Aurea when the surface was made again.

use crate::render::Canvas;
use crate::window::{Window, WindowEvent, push_window_event};
use aurea_runtime::FrameScheduler;
use std::os::raw::c_void;
use wgpu::CurrentSurfaceTexture;

/// What to do after a surface acquire fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SurfaceErrorAction {
    /// Surface should be reconfigured/recreated.
    Recreate,
    /// Transient error; skip this frame.
    Skip,
    /// Fatal error; surface cannot be recovered.
    Fatal,
}

/// Classify a `CurrentSurfaceTexture` result for the given handle. `Lost` and `Outdated` queue
/// `WindowEvent::SurfaceLost` and schedule a frame, when the handle is not null.
pub fn handle_surface_result_for_handle(
    handle: *mut c_void,
    result: &CurrentSurfaceTexture,
) -> SurfaceErrorAction {
    match result {
        CurrentSurfaceTexture::Lost | CurrentSurfaceTexture::Outdated => {
            if !handle.is_null() {
                push_window_event(handle, WindowEvent::SurfaceLost);
                FrameScheduler::schedule();
            }
            SurfaceErrorAction::Recreate
        }
        CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Occluded => {
            SurfaceErrorAction::Skip
        }
        CurrentSurfaceTexture::Validation => SurfaceErrorAction::Fatal,
        CurrentSurfaceTexture::Success(_) | CurrentSurfaceTexture::Suboptimal(_) => {
            SurfaceErrorAction::Skip
        }
    }
}

/// Call this when `Surface::get_current_texture()` returns a non-success result for a window.
///
/// ```rust,no_run
/// use aurea::integration::wgpu::{SurfaceErrorAction, handle_surface_result_for_window};
///
/// # fn draw(window: &aurea::Window, surface: &wgpu::Surface<'_>) {
/// match surface.get_current_texture() {
///     wgpu::CurrentSurfaceTexture::Success(_) => { /* draw this frame */ }
///     other => match handle_surface_result_for_window(window, &other) {
///         // Configure the surface again, then call `notify_surface_recreated_for_window`.
///         SurfaceErrorAction::Recreate => { /* surface.configure(...) */ }
///         SurfaceErrorAction::Skip | SurfaceErrorAction::Fatal => {}
///     },
/// }
/// # }
/// ```
pub fn handle_surface_result_for_window(
    window: &Window,
    result: &CurrentSurfaceTexture,
) -> SurfaceErrorAction {
    handle_surface_result_for_handle(window.handle(), result)
}

/// Call this when `Surface::get_current_texture()` returns a non-success result for a canvas.
pub fn handle_surface_result_for_canvas(
    canvas: &Canvas,
    result: &CurrentSurfaceTexture,
) -> SurfaceErrorAction {
    handle_surface_result_for_handle(canvas.window_handle(), result)
}

/// Call after recreating a window-backed wgpu surface so `SurfaceRecreated` is emitted and redraw
/// scheduled.
pub fn notify_surface_recreated_for_window(window: &Window) {
    push_window_event(window.handle(), WindowEvent::SurfaceRecreated);
    FrameScheduler::schedule();
}

/// Emits `SurfaceRecreated` for a raw handle and schedules a redraw.
pub fn notify_surface_recreated_for_handle(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    push_window_event(handle, WindowEvent::SurfaceRecreated);
    FrameScheduler::schedule();
}

/// Call after recreating a canvas-backed wgpu surface so `SurfaceRecreated` is emitted and redraw
/// scheduled.
pub fn notify_surface_recreated_for_canvas(canvas: &Canvas) {
    let handle = canvas.window_handle();
    if handle.is_null() {
        return;
    }
    push_window_event(handle, WindowEvent::SurfaceRecreated);
    FrameScheduler::schedule();
}
