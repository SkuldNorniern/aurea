//! __TITLE__ on Android: `AureaActivity` loads this library and calls `aurea_main`.
//! `aurea run --android` builds and starts it.

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn aurea_main() -> std::ffi::c_int {
    aurea::app::run(__LIB__::Counter::default()).is_err().into()
}
