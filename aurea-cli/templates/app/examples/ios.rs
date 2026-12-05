//! __TITLE__ on iOS: the Xcode project in ios/ links this library, and its `main` calls
//! `aurea_main`, which runs UIKit from then on.

#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn aurea_main() -> std::ffi::c_int {
    use __LIB__::{App, theme};
    let mut app = App::default();
    aurea::ios::run(theme(), move |ui, width, height| app.frame(ui, width, height))
}
