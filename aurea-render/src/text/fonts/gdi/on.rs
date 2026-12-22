//! Registered fonts for GDI. Native widgets pick their font by face name through GDI, which
//! cannot see fonts held only in memory, so each registered font is handed to it as well.

use core::ffi::c_void;
use core::ptr::null_mut;

#[link(name = "gdi32")]
#[allow(non_snake_case)]
unsafe extern "system" {
    /// `AddFontMemResourceEx`: a process-private font from memory, copied by the call.
    fn AddFontMemResourceEx(
        file: *const c_void,
        size: u32,
        reserved: *mut c_void,
        fonts: *mut u32,
    ) -> *mut c_void;
}

/// Lets GDI find the families of `font` by name, for as long as the process runs, as
/// registered fonts do. `font` is TrueType, OpenType or a collection of them.
pub(crate) fn expose(font: &[u8]) {
    let Ok(size) = u32::try_from(font.len()) else {
        return;
    };
    let mut count = 0;
    // SAFETY: `font` is readable for `size` bytes, GDI copies it, and `count` is a live u32.
    // The resource handle is kept by the system until exit, as registered fonts are.
    let handle =
        unsafe { AddFontMemResourceEx(font.as_ptr().cast(), size, null_mut(), &mut count) };
    if handle.is_null() {
        log::debug!("GDI took none of the registered font's faces");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::fonts::register;

    #[link(name = "gdi32")]
    #[allow(non_snake_case)]
    unsafe extern "system" {
        fn CreateCompatibleDC(dc: *mut c_void) -> *mut c_void;
        fn DeleteDC(dc: *mut c_void) -> i32;
        fn DeleteObject(object: *mut c_void) -> i32;
        fn SelectObject(dc: *mut c_void, object: *mut c_void) -> *mut c_void;
        fn GetTextFaceW(dc: *mut c_void, count: i32, name: *mut u16) -> i32;
        fn CreateFontW(
            height: i32,
            width: i32,
            escapement: i32,
            orientation: i32,
            weight: i32,
            italic: u32,
            underline: u32,
            strike: u32,
            charset: u32,
            precision: u32,
            clip: u32,
            quality: u32,
            pitch: u32,
            face: *const u16,
        ) -> *mut c_void;
    }

    /// The face GDI gives a font asked for by `family`: the family itself, or a substitute.
    fn gdi_face(family: &str) -> String {
        let name: Vec<u16> = family.encode_utf16().chain([0]).collect();
        // SAFETY: plain GDI calls on objects made and freed here; `name` ends in a nul.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let font = CreateFontW(-16, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, name.as_ptr());
            let old = SelectObject(dc, font);
            let mut got = [0u16; 64];
            let len = GetTextFaceW(dc, 64, got.as_mut_ptr());
            SelectObject(dc, old);
            DeleteObject(font);
            DeleteDC(dc);
            String::from_utf16_lossy(&got[..usize::try_from(len).unwrap_or(1).saturating_sub(1)])
        }
    }

    #[test]
    #[ignore = "needs a Windows desktop session with GDI"]
    fn gdi_finds_a_family_registered_from_bytes() {
        let bytes = include_bytes!("../../../../fonts/Tuffy.ttf");
        let families = register(bytes.as_slice()).expect("register");
        assert_eq!(families, ["Tuffy"]);
        assert_eq!(gdi_face("Tuffy"), "Tuffy");
    }
}
