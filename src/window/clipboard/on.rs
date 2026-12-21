//! Clipboard text, RGBA8 images and application byte formats, through the native clipboard. Android
//! has text and images only.

#[cfg(target_os = "android")]
use crate::android;
use crate::ffi::RawClipboardEntry;
#[cfg(not(target_os = "android"))]
use crate::ffi::c_text;
#[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "ios"))]
use crate::ffi::{
    ng_platform_clipboard_formats, ng_platform_clipboard_free, ng_platform_clipboard_read,
    ng_platform_clipboard_write,
};
#[cfg(not(target_os = "android"))]
use crate::ffi::{
    ng_platform_free_clipboard_text, ng_platform_get_clipboard_text, ng_platform_set_clipboard_text,
};
use crate::platform::ui_thread;
#[cfg(feature = "test-harness")]
use crate::ui::clipboard::{held_text, set_held};
use crate::{AureaError, AureaResult};
use std::collections::HashSet;
use std::ffi::{CStr, CString};
#[cfg(not(target_os = "android"))]
use std::ptr;
#[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "ios"))]
use std::slice;
use std::str;

#[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "ios"))]
use super::CLIPBOARD_BUSY;
use super::ClipboardData;
use crate::image;
use crate::image::ClipboardImage;

#[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "ios"))]
struct NativeBytes(*mut u8);
#[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "ios"))]
impl Drop for NativeBytes {
    fn drop(&mut self) {
        #[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "ios"))]
        unsafe {
            ng_platform_clipboard_free(self.0);
        }
    }
}

fn native_bytes(format: Option<&CStr>, max_bytes: usize) -> AureaResult<Option<Vec<u8>>> {
    #[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "ios"))]
    {
        let mut buffer = NativeBytes(ptr::null_mut());
        let mut len = 0;
        let result = unsafe {
            match format {
                Some(format) => {
                    ng_platform_clipboard_read(format.as_ptr(), max_bytes, &mut buffer.0, &mut len)
                }
                None => ng_platform_clipboard_formats(max_bytes, &mut buffer.0, &mut len),
            }
        };
        status(result)?;
        if buffer.0.is_null() {
            return Ok(None);
        }
        if len > max_bytes || len > isize::MAX as usize {
            return Err(image::limit_error());
        }
        let mut data = Vec::new();
        data.try_reserve_exact(len)
            .map_err(|_| AureaError::ElementOperationFailed)?;
        data.extend_from_slice(unsafe { slice::from_raw_parts(buffer.0, len) });
        Ok(Some(data))
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos", target_os = "ios")))]
    {
        let _ = (format, max_bytes);
        status(-5)?;
        Ok(None)
    }
}

fn status(result: i32) -> AureaResult<()> {
    match result {
        0 => Ok(()),
        -5 => Err(AureaError::unsupported("clipboard byte formats")),
        code => Err(AureaError::PlatformError(code)),
    }
}
/// The format name of UTF-8 text with LF line ends, the same on every system.
const TEXT_PLAIN: &str = "text/plain";

fn format_name(format: &str) -> AureaResult<CString> {
    if format.is_empty() {
        return Err(AureaError::ElementOperationFailed);
    }
    CString::new(format).map_err(|_| AureaError::ElementOperationFailed)
}

/// Clears every representation on the clipboard. UI thread only.
pub fn clear_clipboard() -> AureaResult<()> {
    ui_thread::check("clear_clipboard");
    #[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "ios"))]
    {
        status(unsafe { ng_platform_clipboard_write(ptr::null(), 0) })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos", target_os = "ios")))]
    {
        status(-5)
    }
}

/// Lists the clipboard's format names. Fails when they need more than `max_bytes`, or a name is
/// not UTF-8.
pub fn clipboard_formats(max_bytes: usize) -> AureaResult<Vec<String>> {
    ui_thread::check("clipboard_formats");
    let bytes = native_bytes(None, max_bytes)?.unwrap_or_default();
    bytes
        .split(|&b| b == 0)
        .filter(|name| !name.is_empty())
        .map(|name| {
            str::from_utf8(name)
                .map(str::to_owned)
                .map_err(|_| AureaError::ElementOperationFailed)
        })
        .collect()
}

/// Reads the bytes of one format, or `None` when the clipboard does not have it. Fails when the
/// bytes are over `max_bytes`.
///
/// A format name is one of these:
/// - `text/plain`: UTF-8 text with LF line ends on every system. Windows holds it as
///   `CF_UNICODETEXT` with CRLF, macOS and iOS as `public.utf8-plain-text`, Linux as
///   `UTF8_STRING` or `text/plain;charset=utf-8`, Android as the plain text clip.
/// - any other name with a `/`, an application's own MIME-style name such as
///   `application/x-lunia-slides-shapes`. Windows registers it under that name with
///   `RegisterClipboardFormatW`, Linux uses it as the target, macOS and iOS turn it into the UTI
///   the system derives from the MIME type: a known type keeps its UTI (`image/png` is
///   `public.png`), any other gets the same `dyn.*` UTI on every run. Android has no such formats.
/// - a name without `/` is an operating system name, such as `CF_DIB` or `public.png`, and goes
///   through as it is.
pub fn clipboard_data(format: &str, max_bytes: usize) -> AureaResult<Option<Vec<u8>>> {
    ui_thread::check("clipboard_data");
    #[cfg(target_os = "android")]
    if format == TEXT_PLAIN {
        let text = android::clipboard_text();
        return match text {
            Some(text) if text.len() > max_bytes => Err(image::limit_error()),
            text => Ok(text.map(String::into_bytes)),
        };
    }
    native_bytes(Some(&format_name(format)?), max_bytes)
}

/// Replaces the clipboard with all `items` in one operation. Fails when `items` is empty, or a
/// format is empty, repeats, or holds a NUL. Zero items would clear it; use `clear_clipboard`.
///
/// Format names map as for [`clipboard_data`]: `text/plain` is UTF-8 text with LF line ends and
/// fails with `InvalidText` when the bytes are not UTF-8 or hold a NUL, other names with a `/` are
/// an application's MIME-style formats, and names without one are operating system names. Two
/// names that map to the same system format, such as `text/plain` and `CF_UNICODETEXT`, repeat.
/// Android takes `text/plain` alone.
pub fn set_clipboard_data(items: &[ClipboardData<'_>]) -> AureaResult<()> {
    ui_thread::check("set_clipboard_data");
    let names = validated_names(items)?;
    #[cfg(target_os = "android")]
    if let [item] = items
        && item.format == TEXT_PLAIN
    {
        let text = str::from_utf8(item.bytes).map_err(|_| AureaError::InvalidText)?;
        return written(android::set_clipboard_text(text));
    }
    let entries: Vec<_> = items
        .iter()
        .zip(&names)
        .map(|(item, name)| RawClipboardEntry {
            format: name.as_ptr(),
            data: item.bytes.as_ptr(),
            len: item.bytes.len(),
        })
        .collect();
    #[cfg(any(windows, target_os = "linux", target_os = "macos", target_os = "ios"))]
    {
        status(unsafe { ng_platform_clipboard_write(entries.as_ptr(), entries.len()) })
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos", target_os = "ios")))]
    {
        let _ = entries;
        status(-5)
    }
}

fn validated_names(items: &[ClipboardData<'_>]) -> AureaResult<Vec<CString>> {
    if items.is_empty() {
        return Err(AureaError::ElementOperationFailed);
    }
    let mut seen = HashSet::new();
    seen.try_reserve(items.len())
        .map_err(|_| AureaError::ElementOperationFailed)?;
    items
        .iter()
        .map(|item| {
            if !seen.insert(item.format) {
                return Err(AureaError::ElementOperationFailed);
            }
            if item.format == TEXT_PLAIN
                && (str::from_utf8(item.bytes).is_err() || item.bytes.contains(&0))
            {
                return Err(AureaError::InvalidText);
            }
            format_name(item.format)
        })
        .collect()
}

/// Reads PNG images, and on Windows common 24/32-bit DIB images. The input and the decoded pixels
/// are each limited to `max_bytes`.
#[cfg(target_os = "android")]
pub fn clipboard_image(max_bytes: usize) -> AureaResult<Option<ClipboardImage>> {
    android::clipboard_png(max_bytes)
        .map(|png| image::decode_png(&png, max_bytes))
        .transpose()
}

/// Reads PNG images, and on Windows common 24/32-bit DIB images. The input and the decoded pixels
/// are each limited to `max_bytes`.
#[cfg(not(target_os = "android"))]
pub fn clipboard_image(max_bytes: usize) -> AureaResult<Option<ClipboardImage>> {
    #[cfg(windows)]
    const FORMATS: &[&str] = &["image/png", "CF_DIBV5", "CF_DIB"];
    #[cfg(not(windows))]
    const FORMATS: &[&str] = &["image/png"];
    first_image(FORMATS, max_bytes, |format| {
        clipboard_data(format, max_bytes)
    })
}

/// The image in the first of `formats` that decodes. A format that will not decode falls through
/// to the next; its error comes back only when none does.
#[cfg(not(target_os = "android"))]
fn first_image(
    formats: &[&str],
    max_bytes: usize,
    mut read: impl FnMut(&str) -> AureaResult<Option<Vec<u8>>>,
) -> AureaResult<Option<ClipboardImage>> {
    let mut failure = None;
    for &format in formats {
        let Some(bytes) = read(format)? else {
            continue;
        };
        match decode_format(format, &bytes, max_bytes) {
            Ok(image) => return Ok(Some(image)),
            Err(error) => failure = failure.or(Some(error)),
        }
    }
    failure.map_or(Ok(None), Err)
}

#[cfg(not(target_os = "android"))]
fn decode_format(format: &str, bytes: &[u8], max_bytes: usize) -> AureaResult<ClipboardImage> {
    match format {
        #[cfg(windows)]
        "CF_DIBV5" | "CF_DIB" => image::decode_dib(bytes, max_bytes),
        _ => image::decode_png(bytes, max_bytes),
    }
}

/// Publishes a PNG; Android takes no application payloads, so `extra` is dropped.
#[cfg(target_os = "android")]
pub fn set_clipboard_image(
    image: &ClipboardImage,
    _extra: &[ClipboardData<'_>],
) -> AureaResult<()> {
    ui_thread::check("set_clipboard_image");
    let png = image::encode_png(image)?;
    written(android::set_clipboard_png(&png))
}

#[cfg(target_os = "android")]
fn written(done: bool) -> AureaResult<()> {
    if done {
        Ok(())
    } else {
        Err(AureaError::ElementOperationFailed)
    }
}

/// Publishes the image as PNG, with a DIB too on Windows, and the `extra` formats. Errors as
/// [`set_clipboard_data`] does.
#[cfg(not(target_os = "android"))]
pub fn set_clipboard_image(image: &ClipboardImage, extra: &[ClipboardData<'_>]) -> AureaResult<()> {
    ui_thread::check("set_clipboard_image");
    let png = image::encode_png(image)?;
    let mut items = Vec::with_capacity(extra.len().saturating_add(2));
    items.push(ClipboardData {
        format: "image/png",
        bytes: &png,
    });
    #[cfg(windows)]
    let dib = image::encode_dib(image)?;
    #[cfg(windows)]
    items.push(ClipboardData {
        format: "CF_DIBV5",
        bytes: &dib,
    });
    items.extend_from_slice(extra);
    set_clipboard_data(&items)
}

/// Reads the clipboard text. `Ok(None)` when there is none or it is empty.
#[cfg(target_os = "android")]
pub fn clipboard_text() -> AureaResult<Option<String>> {
    ui_thread::check("clipboard_text");
    Ok(android::clipboard_text().filter(|text| !text.is_empty()))
}

/// Reads the clipboard text. `Ok(None)` when there is none or it is empty. Fails with
/// `PlatformError(CLIPBOARD_BUSY)` while another process holds the clipboard.
#[cfg(not(target_os = "android"))]
pub fn clipboard_text() -> AureaResult<Option<String>> {
    #[cfg(feature = "test-harness")]
    if let Some(held) = held_text() {
        return Ok(held);
    }
    ui_thread::check("clipboard_text");
    let mut out = ptr::null_mut();
    status(unsafe { ng_platform_get_clipboard_text(&mut out) })?;
    if out.is_null() {
        return Ok(None);
    }
    let text = unsafe {
        let s = CStr::from_ptr(out).to_string_lossy().into_owned();
        ng_platform_free_clipboard_text(out);
        s
    };
    Ok(if text.is_empty() { None } else { Some(text) })
}

/// Replaces the clipboard text with `text`.
#[cfg(target_os = "android")]
pub fn set_clipboard_text(text: &str) -> AureaResult<()> {
    ui_thread::check("set_clipboard_text");
    written(android::set_clipboard_text(text))
}

/// Replaces the clipboard text with `text`. Fails with `InvalidText` when `text` has a NUL, and
/// with `PlatformError(CLIPBOARD_BUSY)` while another process holds the clipboard.
#[cfg(not(target_os = "android"))]
pub fn set_clipboard_text(text: &str) -> AureaResult<()> {
    #[cfg(feature = "test-harness")]
    if set_held(text) {
        return Ok(());
    }
    ui_thread::check("set_clipboard_text");
    let cstr = c_text(text)?;
    match unsafe { ng_platform_set_clipboard_text(cstr.as_ptr()) } {
        0 => Ok(()),
        CLIPBOARD_BUSY => Err(AureaError::PlatformError(CLIPBOARD_BUSY)),
        _ => Err(AureaError::ElementOperationFailed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use std::thread;
    #[cfg(any(windows, target_os = "linux"))]
    use std::thread::sleep;
    #[cfg(any(windows, target_os = "linux"))]
    use std::time::{Duration, Instant};

    #[cfg(any(windows, target_os = "linux"))]
    fn retry<T>(mut call: impl FnMut() -> AureaResult<T>) -> AureaResult<T> {
        let started = Instant::now();
        loop {
            match call() {
                Err(AureaError::PlatformError(CLIPBOARD_BUSY))
                    if started.elapsed() < Duration::from_secs(2) =>
                {
                    sleep(Duration::from_millis(1))
                }
                result => return result,
            }
        }
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn a_format_that_will_not_decode_falls_through_to_the_next() -> AureaResult<()> {
        let image = ClipboardImage {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 255],
        };
        let good = image.to_png()?;
        let found = first_image(&["image/png", "image/png"], 1 << 20, |_| {
            Ok(Some(b"not an image".to_vec()))
        });
        assert!(found.is_err(), "no format decodes: the error stays");

        let mut calls = 0;
        let found = first_image(&["image/png", "image/png"], 1 << 20, |_| {
            calls += 1;
            Ok(Some(if calls == 1 {
                b"not an image".to_vec()
            } else {
                good.clone()
            }))
        })?;
        let found = found.expect("the second format decodes");
        assert_eq!((found.width, found.height), (1, 1));
        Ok(())
    }

    #[test]
    fn invalid_formats_and_duplicate_payloads_do_not_reach_the_native_clipboard() {
        for format in ["", "invalid\0name"] {
            assert!(format_name(format).is_err());
        }
        assert!(validated_names(&[]).is_err());
        let item = ClipboardData {
            format: "application/x-aurea-test",
            bytes: &[1, 2, 3],
        };
        assert!(validated_names(&[item, item]).is_err());
    }

    #[cfg(any(windows, target_os = "linux"))]
    struct Restore(Vec<(String, Vec<u8>)>);
    #[cfg(any(windows, target_os = "linux"))]
    impl Drop for Restore {
        fn drop(&mut self) {
            let items: Vec<_> = self
                .0
                .iter()
                .map(|(format, bytes)| ClipboardData { format, bytes })
                .collect();
            if items.is_empty() {
                let _ = retry(clear_clipboard);
            } else {
                let _ = retry(|| set_clipboard_data(&items));
            }
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn read_text() -> String {
        retry(clipboard_text)
            .expect("read text after clipboard listeners finish")
            .expect("text on the clipboard")
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn exercise_text() {
        retry(|| set_clipboard_text("Aurea 한글 🙂")).expect("write text");
        assert_eq!(read_text(), "Aurea 한글 🙂");
        assert!(matches!(
            set_clipboard_text("a\0b"),
            Err(AureaError::InvalidText)
        ));
        assert_eq!(read_text(), "Aurea 한글 🙂");
        retry(|| set_clipboard_text("a\nb\nc")).expect("write lines");
        assert_eq!(read_text(), "a\nb\nc");
        #[cfg(windows)]
        {
            let raw = retry(|| clipboard_data("CF_UNICODETEXT", usize::MAX))
                .expect("read raw text")
                .expect("raw text");
            let wide: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| u16::from_le_bytes(*p))
                .collect();
            assert_eq!(
                String::from_utf16_lossy(&wide).trim_end_matches('\0'),
                "a\r\nb\r\nc"
            );
        }
    }

    /// What the clipboard holds now, put back when dropped.
    #[cfg(any(windows, target_os = "linux"))]
    fn saved() -> Restore {
        let mut saved = Vec::new();
        for format in retry(|| clipboard_formats(usize::MAX)).expect("formats") {
            if matches!(
                format.as_str(),
                "TARGETS" | "MULTIPLE" | "TIMESTAMP" | "SAVE_TARGETS" | "CF_BITMAP"
            ) {
                continue;
            }
            match retry(|| clipboard_data(&format, usize::MAX)) {
                Ok(Some(bytes)) => saved.push((format, bytes)),
                Ok(None) | Err(AureaError::Unsupported { .. }) => {}
                Err(error) => panic!("save clipboard {format}: {error:?}"),
            }
        }
        Restore(saved)
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    #[ignore = "uses a native desktop clipboard; run serially with --ignored"]
    fn native_clipboard_round_trips_images_formats_and_empty_payloads() {
        use crate::Window;
        let _window = Window::new("Clipboard test", 32, 32).expect("window");
        let _restore = saved();
        exercise_native_round_trip();
        exercise_text();
        #[cfg(windows)]
        {
            retry(|| {
                set_clipboard_data(&[ClipboardData {
                    format: "CF_UNICODETEXT",
                    bytes: &[b'x', 0],
                }])
            })
            .expect("unterminated fixture");
            assert_eq!(
                clipboard_text().expect("read text"),
                None,
                "bounded UTF-16 scan rejects missing terminators"
            );
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    #[ignore = "uses a native desktop clipboard; run serially with --ignored"]
    fn text_plain_and_app_formats_map_on_every_system() {
        use crate::Window;
        let _window = Window::new("Clipboard test", 32, 32).expect("window");
        let _restore = saved();
        retry(|| {
            set_clipboard_data(&[ClipboardData {
                format: "text/plain",
                bytes: "a\nb".as_bytes(),
            }])
        })
        .expect("write text/plain");
        let read = retry(|| clipboard_data("text/plain", 64)).expect("read text/plain");
        assert_eq!(read.as_deref(), Some("a\nb".as_bytes()));
        assert_eq!(read_text(), "a\nb");
        #[cfg(windows)]
        {
            let raw = retry(|| clipboard_data("CF_UNICODETEXT", usize::MAX))
                .expect("read raw text")
                .expect("raw text");
            let wide: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| u16::from_le_bytes(*p))
                .collect();
            assert_eq!(String::from_utf16_lossy(&wide), "a\r\nb\0");
        }
        assert!(matches!(
            clipboard_data("text/plain", 2),
            Err(AureaError::PlatformError(-6))
        ));
        assert!(matches!(
            set_clipboard_data(&[ClipboardData {
                format: "text/plain",
                bytes: &[0xff],
            }]),
            Err(AureaError::InvalidText)
        ));

        exercise_app_format();
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn exercise_app_format() {
        let app = "application/x-aurea-mapping-test-v1";
        retry(|| {
            set_clipboard_data(&[
                ClipboardData {
                    format: "text/plain",
                    bytes: b"x",
                },
                ClipboardData {
                    format: app,
                    bytes: &[1, 0, 2],
                },
            ])
        })
        .expect("write text and app format");
        assert_eq!(
            retry(|| clipboard_data(app, 64)).expect("read app format"),
            Some(vec![1, 0, 2])
        );
        assert!(
            retry(|| clipboard_formats(4096))
                .expect("formats")
                .iter()
                .any(|name| name == app)
        );
        #[cfg(windows)]
        assert!(
            set_clipboard_data(&[
                ClipboardData {
                    format: "text/plain",
                    bytes: b"x",
                },
                ClipboardData {
                    format: "CF_UNICODETEXT",
                    bytes: b"y\0",
                },
            ])
            .is_err(),
            "two names for one system format repeat"
        );
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn exercise_native_round_trip() {
        let image = ClipboardImage {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 0, 0, 255, 0, 128],
        };
        let format = "application/x-aurea-native-test-v1";
        let empty = "application/x-aurea-empty-test-v1";
        let items = [
            ClipboardData {
                format,
                bytes: &[0, 1, 255, 0, 12],
            },
            ClipboardData {
                format: empty,
                bytes: &[],
            },
        ];
        #[cfg(windows)]
        {
            let dib = image::encode_dib(&image).expect("DIB fixture");
            retry(|| {
                set_clipboard_data(&[ClipboardData {
                    format: "CF_DIBV5",
                    bytes: &dib,
                }])
            })
            .expect("native bitmap without PNG");
            assert_eq!(
                retry(|| clipboard_image(4096)).expect("DIB fallback"),
                Some(image.clone())
            );
        }
        retry(|| set_clipboard_image(&image, &items)).expect("write image and custom formats");
        assert_eq!(
            retry(|| clipboard_image(4096)).expect("read image"),
            Some(image)
        );
        assert_eq!(
            retry(|| clipboard_data(format, 4096)).expect("read payload"),
            Some(vec![0, 1, 255, 0, 12])
        );
        assert_eq!(
            retry(|| clipboard_data(empty, 4096)).expect("read empty"),
            Some(vec![])
        );
        let formats = retry(|| clipboard_formats(4096)).expect("formats");
        assert!(formats.iter().any(|name| name == "image/png"));
        assert!(formats.iter().any(|name| name == format));
        exercise_native_limits(format);
        retry(|| set_clipboard_data(&[items[0]])).expect("replace provider");
        assert_eq!(
            retry(|| clipboard_data(empty, 4096)).expect("old format removed"),
            None
        );
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn exercise_native_limits(format: &str) {
        assert!(matches!(
            retry(|| clipboard_data(format, 4)),
            Err(AureaError::PlatformError(-6))
        ));
        assert!(matches!(
            retry(|| clipboard_formats(1)),
            Err(AureaError::PlatformError(-6))
        ));
    }

    /// Holds the clipboard from another thread for `hold`; returns once it is held.
    #[cfg(windows)]
    fn hold_clipboard(hold: Duration) -> thread::JoinHandle<()> {
        use std::ffi::c_void;
        use std::sync::mpsc;

        #[link(name = "user32")]
        unsafe extern "system" {
            fn OpenClipboard(owner: *mut c_void) -> i32;
            fn GetDesktopWindow() -> *mut c_void;
            fn CloseClipboard() -> i32;
        }

        let (ready, held) = mpsc::channel();
        let holder = thread::spawn(move || {
            // A window owner: with NULL, a second open in this process gets through.
            let started = Instant::now();
            while unsafe { OpenClipboard(GetDesktopWindow()) } == 0 {
                if started.elapsed() > Duration::from_secs(2) {
                    ready.send(false).ok();
                    return;
                }
                sleep(Duration::from_millis(1));
            }
            ready.send(true).ok();
            sleep(hold);
            unsafe { CloseClipboard() };
        });
        assert!(
            held.recv().unwrap_or(false),
            "the helper holds the clipboard"
        );
        holder
    }

    /// The native text read, without the UI-thread check of `clipboard_text`.
    #[cfg(windows)]
    fn native_text() -> (i32, Option<String>) {
        let mut out = ptr::null_mut();
        let status = unsafe { ng_platform_get_clipboard_text(&mut out) };
        let text = (!out.is_null()).then(|| {
            unsafe { CStr::from_ptr(out) }
                .to_string_lossy()
                .into_owned()
        });
        if !out.is_null() {
            unsafe { ng_platform_free_clipboard_text(out) };
        }
        (status, text)
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "writes the system clipboard; run serially with --ignored"]
    fn a_read_waits_out_a_brief_hold_and_reports_a_longer_one_busy() {
        let _restore = saved();
        let text = CString::new("held").expect("no nul");
        retry(
            || match unsafe { ng_platform_set_clipboard_text(text.as_ptr()) } {
                0 => Ok(()),
                code => Err(AureaError::PlatformError(code)),
            },
        )
        .expect("set the text");

        let holder = hold_clipboard(Duration::from_millis(30));
        let (status, read) = native_text();
        holder.join().expect("helper thread");
        assert_eq!(
            (status, read.as_deref()),
            (0, Some("held")),
            "a brief hold is waited out"
        );

        let holder = hold_clipboard(Duration::from_millis(300));
        let (status, read) = native_text();
        holder.join().expect("helper thread");
        assert_eq!(
            (status, read),
            (CLIPBOARD_BUSY, None),
            "a longer hold reads as busy"
        );
    }
}
