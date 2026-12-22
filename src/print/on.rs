//! The native print calls, with `print` on. The status codes become [`AureaError`]s here.

use super::fit::Rect;
use super::{PageOrientation, Settings};
use crate::ffi::{
    NG_ERROR_UNSUPPORTED, NGPrintArea, NGPrintInfo, c_text, ng_print_dialog, ng_print_free,
    ng_print_job_area, ng_print_job_end, ng_print_job_page, ng_print_job_start, ng_print_pdf,
    ng_print_printer,
};
use crate::render::{Image, Size};
use crate::{AureaError, AureaResult};
use std::ffi::{CStr, c_int, c_void};
use std::mem::replace;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::slice::from_raw_parts;

/// `NG_PRINT_NO_PRINTER` in `native/common/print.h`.
const NO_PRINTER: c_int = -100;
const NAME_LEN: usize = 256;

fn failure(status: c_int, stage: &'static str, os: c_int, printer: &str) -> AureaError {
    match status {
        NG_ERROR_UNSUPPORTED => AureaError::unsupported("print::job"),
        NO_PRINTER => AureaError::PrinterNotFound(printer.to_string()),
        _ => AureaError::PrintFailed { stage, code: os },
    }
}

fn blank() -> NGPrintInfo {
    NGPrintInfo {
        printer: [0; NAME_LEN],
        copies: 1,
        from_page: 0,
        to_page: 0,
        landscape: 0,
        dpi: 0,
        width_mm: 0.0,
        height_mm: 0.0,
    }
}

fn name_of(info: &NGPrintInfo) -> String {
    CStr::from_bytes_until_nul(&info.printer)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn info_of(settings: &Settings) -> NGPrintInfo {
    let mut info = blank();
    let name = settings.printer.as_bytes();
    // Cut on a character edge so the name stays UTF-8 and ends in a NUL.
    let mut end = name.len().min(NAME_LEN - 1);
    while end > 0 && !settings.printer.is_char_boundary(end) {
        end -= 1;
    }
    info.printer[..end].copy_from_slice(&name[..end]);
    info.copies = c_int::try_from(settings.copies.max(1)).unwrap_or(c_int::MAX);
    if let Some(range) = &settings.page_range {
        info.from_page = c_int::try_from(*range.start()).unwrap_or(c_int::MAX);
        info.to_page = c_int::try_from(*range.end()).unwrap_or(c_int::MAX);
    }
    info.landscape = c_int::from(settings.orientation == PageOrientation::Landscape);
    info.dpi = c_int::try_from(settings.dpi).unwrap_or(c_int::MAX);
    info.width_mm = settings.paper_mm.width;
    info.height_mm = settings.paper_mm.height;
    info
}

/// Takes the system's settings blob, freeing the native copy.
fn take_blob(blob: *mut u8, len: usize) -> Vec<u8> {
    if blob.is_null() {
        return Vec::new();
    }
    let bytes = unsafe { from_raw_parts(blob, len) }.to_vec();
    unsafe { ng_print_free(blob) };
    bytes
}

fn settings_of(info: &NGPrintInfo, native: Vec<u8>) -> Settings {
    let page_range = (info.from_page > 0 && info.to_page > 0).then(|| {
        u32::try_from(info.from_page).unwrap_or(1)..=u32::try_from(info.to_page).unwrap_or(1)
    });
    Settings {
        printer: name_of(info),
        copies: u32::try_from(info.copies).unwrap_or(1).max(1),
        page_range,
        orientation: if info.landscape != 0 {
            PageOrientation::Landscape
        } else {
            PageOrientation::Portrait
        },
        paper_mm: Size::new(info.width_mm, info.height_mm),
        dpi: u32::try_from(info.dpi).unwrap_or(0),
        output: None,
        native,
    }
}

pub(super) fn dialog(window: *mut c_void, pages: u32) -> AureaResult<Option<Settings>> {
    let mut info = blank();
    let (mut blob, mut len, mut os) = (null_mut(), 0usize, 0);
    let pages = c_int::try_from(pages).unwrap_or(c_int::MAX);
    let status = unsafe { ng_print_dialog(window, pages, &mut info, &mut blob, &mut len, &mut os) };
    let native = take_blob(blob, len);
    match status {
        1 => Ok(Some(settings_of(&info, native))),
        0 => Ok(None),
        status => Err(failure(status, "dialog", os, "")),
    }
}

pub(super) fn for_printer(name: &str) -> AureaResult<Settings> {
    let mut info = info_of(&Settings::named(name));
    let (mut blob, mut len, mut os) = (null_mut(), 0usize, 0);
    let status = unsafe { ng_print_printer(&mut info, &mut blob, &mut len, &mut os) };
    let native = take_blob(blob, len);
    if status == 1 {
        Ok(settings_of(&info, native))
    } else {
        Err(failure(status, "printer", os, name))
    }
}

pub(super) fn submit_pdf(path: &Path) -> AureaResult<()> {
    let text = c_text(path.to_str().ok_or(AureaError::InvalidText)?)?;
    let mut os = 0;
    let status = unsafe { ng_print_pdf(text.as_ptr(), &mut os) };
    if status == 0 {
        Ok(())
    } else {
        Err(failure(status, "pdf", os, ""))
    }
}

/// A started document. Every call has to come from the thread that started it.
pub(super) struct Native {
    raw: *mut c_void,
    printer: String,
}

// The job is only ever touched by the one worker thread that owns it.
unsafe impl Send for Native {}

impl Native {
    /// Starts the document and says where on the paper a page may go.
    pub(super) fn start(settings: &Settings, title: &str) -> AureaResult<(Self, Rect)> {
        let info = info_of(settings);
        let title = c_text(title)?;
        let output = match &settings.output {
            Some(path) => Some(c_text(path.to_str().ok_or(AureaError::InvalidText)?)?),
            None => None,
        };
        let blob = if settings.native.is_empty() {
            null()
        } else {
            settings.native.as_ptr()
        };
        let (mut status, mut os) = (0, 0);
        let raw = unsafe {
            ng_print_job_start(
                &info,
                blob,
                settings.native.len(),
                title.as_ptr(),
                output.as_ref().map_or(null(), |path| path.as_ptr()),
                &mut status,
                &mut os,
            )
        };
        if raw.is_null() {
            return Err(failure(status, "start_doc", os, &settings.printer));
        }
        let job = Self {
            raw,
            printer: settings.printer.clone(),
        };
        let mut area = NGPrintArea::default();
        if unsafe { ng_print_job_area(raw, &mut area) } != 0 {
            return Err(AureaError::PrintFailed {
                stage: "area",
                code: 0,
            });
        }
        let area = Rect {
            x: area.x,
            y: area.y,
            w: area.width,
            h: area.height,
        };
        Ok((job, area))
    }

    /// Draws `image` into `to`, as one page.
    pub(super) fn page(&mut self, image: &Image, to: Rect) -> AureaResult<()> {
        let bad = AureaError::PrintFailed {
            stage: "image",
            code: 0,
        };
        let (Ok(width), Ok(height)) = (c_int::try_from(image.width), c_int::try_from(image.height))
        else {
            return Err(bad);
        };
        let pixels: &[u8] = &image.data;
        let need = (image.width as usize)
            .checked_mul(image.height as usize)
            .and_then(|n| n.checked_mul(4));
        if need.is_none_or(|n| pixels.len() < n) {
            return Err(bad);
        }
        let mut os = 0;
        let status = unsafe {
            ng_print_job_page(
                self.raw,
                pixels.as_ptr(),
                width,
                height,
                to.x,
                to.y,
                to.w,
                to.h,
                &mut os,
            )
        };
        if status == 0 {
            Ok(())
        } else {
            Err(failure(status, "page", os, &self.printer))
        }
    }

    /// Sends the document on, or throws it away when `cancel` is set.
    pub(super) fn end(mut self, cancel: bool) -> AureaResult<()> {
        self.close(cancel)
    }

    fn close(&mut self, cancel: bool) -> AureaResult<()> {
        let raw = replace(&mut self.raw, null_mut());
        if raw.is_null() {
            return Ok(());
        }
        let mut os = 0;
        let status = unsafe { ng_print_job_end(raw, c_int::from(cancel), &mut os) };
        if status == 0 {
            Ok(())
        } else {
            Err(failure(status, "end_doc", os, &self.printer))
        }
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        let _ = self.close(true);
    }
}
