use std::ffi::CStr;
use std::os::raw::c_char;

/// # Safety
///
/// `msg` is null or a NUL-terminated string.
#[inline]
unsafe fn with_log_message(msg: *const c_char, f: impl FnOnce(&str)) {
    if msg.is_null() {
        return;
    }

    // SAFETY: the caller hands a NUL-terminated string.
    let c_str = unsafe { CStr::from_ptr(msg) };
    if let Ok(s) = c_str.to_str() {
        f(s);
    }
}

/// Logs `msg` at error level.
///
/// # Safety
///
/// `msg` is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ng_log_error(msg: *const c_char) {
    unsafe { with_log_message(msg, |s| log::error!("{}", s)) };
}

/// Logs `msg` at warn level.
///
/// # Safety
///
/// `msg` is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ng_log_warn(msg: *const c_char) {
    unsafe { with_log_message(msg, |s| log::warn!("{}", s)) };
}

/// Logs `msg` at info level.
///
/// # Safety
///
/// `msg` is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ng_log_info(msg: *const c_char) {
    unsafe { with_log_message(msg, |s| log::info!("{}", s)) };
}

/// Logs `msg` at debug level.
///
/// # Safety
///
/// `msg` is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ng_log_debug(msg: *const c_char) {
    unsafe { with_log_message(msg, |s| log::debug!("{}", s)) };
}

/// Logs `msg` at trace level.
///
/// # Safety
///
/// `msg` is null or a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ng_log_trace(msg: *const c_char) {
    unsafe { with_log_message(msg, |s| log::trace!("{}", s)) };
}
