use crate::dispatch;
use crate::registry::window::{process_all_window_events, process_all_window_updates};
use crate::window::proxy;
use aurea_ffi::ng_platform_frame_idle;
use aurea_runtime::FrameScheduler;
use std::io::{Write, stderr};
use std::panic::catch_unwind;

#[unsafe(no_mangle)]
/// Process scheduled window and canvas frames from the native platform pump.
///
/// # Safety
///
/// Call from a thread that may touch the platform event queue and UI objects.
pub unsafe extern "C" fn ng_process_frames() {
    let result = catch_unwind(|| {
        dispatch::drain();
        proxy::drain_running();
        process_all_window_events();
        proxy::release_closed();
        process_all_window_updates();
        if let Err(e) = FrameScheduler::process_frames() {
            log::warn!("Frame processing error: {:?}", e);
        }
    });
    if let Err(e) = result {
        let msg = e
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| e.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<non-string panic>".to_owned());
        eprintln!("[ng_process_frames] PANIC: {msg}");
        Write::flush(&mut stderr()).ok();
    }

    // a call queued during the pass asked for a frame the pass then took; ask again
    if dispatch::queued() || proxy::running_queued() {
        FrameScheduler::wake();
    }
    if !FrameScheduler::is_scheduled() {
        unsafe { ng_platform_frame_idle() };
    }
}
