//! The system print dialog, print jobs and handing a PDF to the printer. Needs the `print`
//! feature, which is on by default. On iOS and Android everything here reports unsupported.
//!
//! [`Dialog`] asks the person which printer, how many copies, which pages and which paper, and
//! gives back [`Settings`]. [`Job`] takes the pages the app has drawn as images and prints them
//! from its own thread. [`Dialog::run`] does both and draws each page for you. [`pdf`] is the
//! short way for a file that is already a PDF.
//!
//! The pieces by system:
//!
//! - Windows: `PrintDlgEx` over the window; a job is a `StartDoc` on the printer's device context,
//!   made, fed and ended on the job's worker thread.
//! - macOS: `NSPrintPanel`, which has to run on the main thread. A job draws the pages into a PDF
//!   on its worker thread and hands the file to CUPS with `lp`.
//! - Linux: `GtkPrintUnixDialog`, also main thread only. A job draws a PDF with cairo on its
//!   worker thread and hands it to CUPS with `lp`. No GTK call runs on the worker.
//!
//! ```rust,no_run
//! use aurea::print::Dialog;
//! use aurea::render::Paint;
//! use aurea::{Color, Rect};
//!
//! # fn main() -> aurea::AureaResult<()> {
//! let window = aurea::Window::new("Report", (640, 480))?;
//! // Asks the person, then draws and prints pages 1 to 3 (or the range they chose).
//! let printed = Dialog::new(&window).pages(3).run("Report", |page, ctx| {
//!     let ink = Paint::new().color(Color::rgb(0, 0, 0));
//!     # let _ = page;
//!     ctx.draw_rect(Rect::new(100.0, 100.0, 400.0, 40.0), &ink)
//! })?;
//! # let _ = printed;
//! # Ok(())
//! # }
//! ```
//!
//! The same, one step at a time, with a page of your own pixels:
//!
//! ```rust,no_run
//! use aurea::print::{Dialog, Job};
//! use aurea::render::Image;
//!
//! # fn main() -> aurea::AureaResult<()> {
//! # let window = aurea::Window::new("Report", (640, 480))?;
//! if let Some(settings) = Dialog::new(&window).pages(3).show()? {
//!     let size = settings.page_pixels();
//!     let mut job = Job::start(&settings, "Report")?;
//!     for page in settings.pages(3) {
//!         # let _ = page;
//!         let blank = vec![255; size.width as usize * size.height as usize * 4];
//!         job.page(&Image::new(size.width, size.height, blank))?;
//!     }
//!     job.finish()?;
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Printing is the one place the geometry is real units: [`Settings::paper_mm`] is a `Size<f64>`
//! in millimetres and [`Settings::page_pixels`] a `Size<u32>` in device pixels.
#![cfg_attr(
    any(not(feature = "print"), target_os = "ios", target_os = "android"),
    allow(dead_code)
)]

use crate::render::{DrawingContext, Size};
use crate::window::WindowId;
use crate::{AureaError, AureaResult, Window};
use std::ffi::c_void;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

mod fit;
mod job;
#[cfg(any(not(feature = "print"), target_os = "ios", target_os = "android"))]
mod off;
#[cfg(all(feature = "print", not(any(target_os = "ios", target_os = "android"))))]
mod on;
#[cfg(any(not(feature = "print"), target_os = "ios", target_os = "android"))]
use off::*;
#[cfg(all(feature = "print", not(any(target_os = "ios", target_os = "android"))))]
use on::*;

pub use job::Job;

/// Which way up the paper is printed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageOrientation {
    /// Taller than wide.
    #[default]
    Portrait,
    /// Wider than tall.
    Landscape,
}

/// What the person chose, or what a named printer starts with.
///
/// The fields are plain values the app can read and change before it starts a [`Job`]; the
/// system's own settings stay inside and ride along with a clone.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Settings {
    /// The printer's name.
    pub printer: String,
    /// How many copies, at least 1. The printer makes them.
    pub copies: u32,
    /// The first and last page to print, counting from 1; `None` for every page. See
    /// [`Settings::pages`].
    pub page_range: Option<RangeInclusive<u32>>,
    /// The way up the paper is printed.
    pub orientation: PageOrientation,
    /// The paper as it comes out, in millimetres. A landscape page is wider.
    pub paper_mm: Size<f64>,
    /// The resolution to draw pages at, in dots per inch.
    pub dpi: u32,
    output: Option<PathBuf>,
    native: Vec<u8>,
}

impl Settings {
    /// Settings with nothing but a printer name, for [`on::for_printer`] to fill in.
    fn named(name: &str) -> Self {
        Self {
            printer: name.to_string(),
            copies: 1,
            page_range: None,
            orientation: PageOrientation::default(),
            paper_mm: Size::new(0.0, 0.0),
            dpi: 0,
            output: None,
            native: Vec::new(),
        }
    }

    /// The named printer's own defaults: one copy, every page, its default paper and resolution.
    /// [`AureaError::PrinterNotFound`] when there is no such printer.
    pub fn for_printer(name: &str) -> AureaResult<Self> {
        for_printer(name)
    }

    /// Makes the job write its output to `path` instead of printing it. Where the printer driver
    /// supports it, as "Microsoft Print to PDF" does, that is a file in the driver's format; on
    /// macOS and Linux it is a PDF.
    pub fn output(mut self, path: impl Into<PathBuf>) -> Self {
        self.output = Some(path.into());
        self
    }

    /// The range as first and last page, turned round when it runs backwards.
    fn bounds(&self) -> Option<(u32, u32)> {
        self.page_range.as_ref().map(|r| (*r.start(), *r.end()))
    }

    /// Whether the person asked for `page`, counting from 1. For a renderer that draws pages as
    /// it goes; [`Settings::pages`] is the range to loop over.
    pub fn wants(&self, page: u32) -> bool {
        match self.bounds() {
            None => true,
            Some((a, b)) => (a.min(b)..=a.max(b)).contains(&page),
        }
    }

    /// The pages to draw for a document of `total` pages: the chosen range, kept inside the
    /// document. Empty when the range misses it.
    pub fn pages(&self, total: u32) -> RangeInclusive<u32> {
        match fit::clamp_range(self.bounds(), total) {
            Some((first, last)) => RangeInclusive::new(first, last),
            None => RangeInclusive::new(1, 0),
        }
    }

    /// A page's size in pixels at [`Settings::dpi`]: the size to draw it at. Zero until the
    /// printer has filled in `dpi` and `paper_mm`, which [`Dialog`] and [`Settings::for_printer`]
    /// do.
    pub fn page_pixels(&self) -> Size<u32> {
        Size::new(
            fit::pixels(self.paper_mm.width, self.dpi),
            fit::pixels(self.paper_mm.height, self.dpi),
        )
    }
}

/// The system print dialog, set up and then shown with [`show`](Self::show) or run with
/// [`run`](Self::run). Not the canvas message [`ui::Dialog`](crate::ui::Dialog), nor the
/// [`dialog`](crate::dialog) module's boxes.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Dialog {
    window: *mut c_void,
    id: WindowId,
    pages: u32,
}

impl Dialog {
    /// A dialog that belongs to `window`, so it stays in front of it.
    pub fn new(window: &Window) -> Self {
        Self {
            window: window.handle(),
            id: window.id(),
            pages: 0,
        }
    }

    /// How many pages the document has, so the page range knows its limits. Without it the range
    /// is left unlimited, or off where the system needs a limit.
    pub fn pages(mut self, pages: u32) -> Self {
        self.pages = pages;
        self
    }

    /// Shows the dialog and waits. `None` when the person cancels. Call it from the thread that
    /// runs the window: macOS and Linux only allow that one.
    ///
    /// # Errors
    ///
    /// [`AureaError::ElementDestroyed`] when the window is gone.
    pub fn show(self) -> AureaResult<Option<Settings>> {
        // the window may have been dropped since `new`
        if WindowId::of_handle(self.window) != Some(self.id) {
            return Err(AureaError::ElementDestroyed);
        }
        dialog(self.window, self.pages)
    }

    /// Shows the dialog, then draws and prints each page the person chose, as one job called
    /// `title`. `draw` gets the page number, counting from 1, and a context in device pixels of
    /// [`Settings::page_pixels`] size; a white page is under it. `Ok(false)` when the person
    /// cancels. The library owns the surface, so this is the one place a closure draws a page.
    pub fn run(
        self,
        title: &str,
        mut draw: impl FnMut(u32, &mut dyn DrawingContext) -> AureaResult<()>,
    ) -> AureaResult<bool> {
        let total = self.pages;
        let Some(settings) = self.show()? else {
            return Ok(false);
        };
        let mut job = Job::start(&settings, title)?;
        let size = settings.page_pixels();
        for page in settings.pages(total) {
            job.page_with(size, |ctx| draw(page, ctx))?;
        }
        job.finish()?;
        Ok(true)
    }
}

/// Hands a PDF file to the system's own print path, which prints it with the person's default
/// printer: the file's "print" verb on Windows, `lp` on macOS and Linux. It returns once the
/// system has taken the file, not when the paper is out.
pub fn pdf(path: impl AsRef<Path>) -> AureaResult<()> {
    let path = path.as_ref();
    if !path.is_file() {
        return Err(AureaError::file_not_found(path));
    }
    submit_pdf(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(range: Option<RangeInclusive<u32>>) -> Settings {
        Settings {
            page_range: range,
            paper_mm: Size::new(210.0, 297.0),
            dpi: 300,
            ..Settings::named("test")
        }
    }

    #[test]
    fn a_range_picks_its_pages_and_stays_inside_the_document() {
        let all = settings(None);
        assert_eq!(all.pages(4), 1..=4);
        assert!(all.wants(4));
        let some = settings(Some(2..=9));
        assert_eq!(some.pages(4), 2..=4);
        assert!(some.wants(3) && !some.wants(1) && !some.wants(10));
        assert!(settings(Some(7..=8)).pages(4).is_empty());
        assert!(settings(None).pages(0).is_empty());
    }

    #[test]
    fn a_page_is_drawn_at_the_papers_size() {
        assert_eq!(settings(None).page_pixels(), (2480, 3508));
    }

    #[cfg(all(windows, feature = "print"))]
    #[test]
    #[ignore = "needs the Microsoft Print to PDF printer"]
    fn two_pages_print_to_a_pdf_file() {
        use crate::render::Image;
        use std::env::{temp_dir, var_os};
        use std::fs::{metadata, remove_file};
        use std::thread::sleep;
        use std::time::Duration;

        let out = var_os("AUREA_PRINT_TEST_OUT")
            .map(PathBuf::from)
            .unwrap_or_else(|| temp_dir().join("aurea-print-test.pdf"));
        let _ = remove_file(&out);
        let settings = Settings::for_printer("Microsoft Print to PDF")
            .expect("Microsoft Print to PDF is installed")
            .output(&out);
        let (w, h): (u32, u32) = settings.page_pixels().into();
        let mut job = Job::start(&settings, "Aurea print test").expect("job starts");
        for shade in [255u8, 128] {
            let page = Image::new(w, h, vec![shade; w as usize * h as usize * 4]);
            job.page(&page).expect("page queued");
        }
        job.finish().expect("job finishes");
        // The spooler writes the file after the document ends.
        for _ in 0..100 {
            if metadata(&out).is_ok_and(|m| m.len() > 0) {
                break;
            }
            sleep(Duration::from_millis(100));
        }
        assert!(metadata(&out).expect("pdf exists").len() > 0);
    }
}
