//! What [`platform`](super) answers that is one call each.

use aurea_render::internal::trim_caches;

use super::{Capability, CapabilityChecker, Support, ui_thread};
use crate::ffi::{ng_platform_beep, ng_platform_wheel_lines};
use crate::input::touch_mode;
use crate::render::trim_renderers;

/// Asks for frames at the screen's top rate while `high`, such as while a pen stroke runs, and the
/// system's own pacing after, which saves power. Desktop windows already follow their screen, so
/// there this does nothing. Answers whether the host honours the ask: true on iOS 15 and later and
/// on Android 11 and later, false on the desktop and where the system has no such control.
///
/// ```
/// let _ = aurea::platform::set_high_frame_rate(true);
/// let _ = aurea::platform::set_high_frame_rate(false);
/// ```
pub fn set_high_frame_rate(high: bool) -> bool {
    #[cfg(target_os = "ios")]
    return crate::ios::set_high_frame_rate(high);
    #[cfg(target_os = "android")]
    return crate::android::set_high_frame_rate(high);
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let _ = high;
        false
    }
}

/// Whether this is a touch host, iOS or Android, where fingers are the pointer.
///
/// ```
/// let touch = aurea::platform::is_touch();
/// assert_eq!(touch, cfg!(any(target_os = "ios", target_os = "android")));
/// ```
pub const fn is_touch() -> bool {
    cfg!(any(target_os = "ios", target_os = "android"))
}

/// Whether fingers are the pointer now: on a touch host, or while a window is in
/// [touch mode](crate::Window::set_touch_mode). Pick [`Theme::touch`](crate::ui::Theme::touch) and touch sizes by this.
///
/// ```
/// assert_eq!(aurea::platform::is_touch_active(), aurea::platform::is_touch());
/// ```
pub fn is_touch_active() -> bool {
    is_touch() || touch_mode::any()
}

/// Plays the system's alert sound, as a terminal's bell does.
///
/// ```no_run
/// aurea::platform::beep();
/// ```
pub fn beep() {
    if ui_thread::allowed("beep") {
        unsafe { ng_platform_beep() }
    }
}

/// Frees the caches that can be rebuilt, for when the system reports memory running low. Call it
/// on the UI thread, where canvases draw; the renderers of canvases on other threads are not
/// reached.
///
/// ```
/// aurea::platform::trim_memory();
/// ```
pub fn trim_memory() {
    trim_caches();
    trim_renderers();
}

/// How far one wheel notch should scroll, from Windows' mouse settings; three lines elsewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WheelScroll {
    /// This many lines; 0 turns wheel scrolling off.
    Lines(u32),
    /// One screen at a time.
    Page,
}

/// Logical pixels a wheel click scrolls under the user's line setting: 16 a line, 48 when it is
/// a page.
pub(crate) fn wheel_line_pixels() -> f32 {
    match wheel_scroll() {
        WheelScroll::Lines(lines) => 16.0 * f32::from(u16::try_from(lines).unwrap_or(u16::MAX)),
        WheelScroll::Page => 48.0,
    }
}

/// The user's wheel setting, read each call so a change takes effect at once.
pub fn wheel_scroll() -> WheelScroll {
    match u32::try_from(unsafe { ng_platform_wheel_lines() }) {
        Ok(lines) => WheelScroll::Lines(lines),
        Err(_) => WheelScroll::Page,
    }
}

/// How well Aurea supports `capability` in this build, on this platform.
///
/// ```rust
/// use aurea::platform::{Capability, CapabilityChecker, Support};
///
/// let checker = CapabilityChecker::new();
/// // Without the `zengpu` or `wgpu` feature this reports Unimplemented, even
/// // on a machine with a perfectly good GPU.
/// let _ = aurea::platform::gpu_support(&checker, Capability::Vulkan);
/// # let _ = Support::Unimplemented;
/// ```
pub fn gpu_support(checker: &CapabilityChecker, capability: Capability) -> Support {
    let platform_support = checker.support(capability);
    if !CapabilityChecker::is_gpu(capability) {
        return platform_support;
    }
    if platform_support == Support::Unavailable {
        return platform_support;
    }

    let compiled_in = cfg!(feature = "zengpu") || cfg!(feature = "wgpu");
    if compiled_in {
        platform_support
    } else {
        Support::Unimplemented
    }
}
