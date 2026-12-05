//! __TITLE__ on Android: `AureaActivity` loads this library and calls `aurea_main`.
//! `aurea run --android` builds and starts it.

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn aurea_main() -> std::ffi::c_int {
    use __LIB__::{App, theme};
    let mut app = App::default();
    aurea::android::run(theme(), move |ui, width, height| app.frame(ui, width, height));
    0
}
