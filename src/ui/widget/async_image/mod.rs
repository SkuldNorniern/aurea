//! An image decoded off the UI thread, with a placeholder until it is there.

mod cache;

use std::cell::OnceCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::clock;
use crate::render::{Image, Rect, Size};
use crate::task::WakeHandle;
use crate::ui::accessibility::Role;
use crate::ui::frame::{Response, Ui};
use crate::ui::paint::{Component, IconMark, Mark, MarkShape, Spinner};
use crate::ui::state::{Key, WidgetId};
use crate::{AureaError, AureaResult};
use cache::{Entry, Source};

/// How often a frame looks for the decoded image when no [`WakeHandle`] was given.
const POLL: Duration = Duration::from_millis(33);

/// Where an [`AsyncImage`] is.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ImageState {
    /// Being read and decoded.
    Loading,
    /// Decoded, and shrunk when [`AsyncImage::fit`] asked.
    Ready(Image),
    /// The file would not read or the bytes would not decode.
    Failed(AureaError),
}

/// An image read and decoded on a worker thread, drawn as a placeholder meanwhile.
///
/// Handles of the same source, and of the same [`fit`](Self::fit), share one decode, kept while a
/// handle holds it and for a while after, up to a budget of pixel bytes. PNG, JPEG, GIF and WebP
/// are read, told apart by their signatures.
///
/// Make and show it on the UI thread: the decode starts at the first [`show`](Self::show) or
/// [`state`](Self::state), and its result comes back through [`crate::task`].
///
/// ```rust,no_run
/// # use aurea::ui::{AsyncImage, Ui};
/// # fn f(ui: &mut Ui<'_, u8>, photo: &AsyncImage) -> aurea::AureaResult<()> {
/// // once, keeping it between frames:
/// let photo = AsyncImage::from_path("photo.jpg").fit((512, 512));
/// // each frame:
/// photo.show(ui, 1, aurea::Rect::new(10.0, 10.0, 256.0, 256.0))?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
#[must_use = "nothing is read or drawn until it is shown"]
pub struct AsyncImage {
    source: Source,
    fit: Option<(u32, u32)>,
    wake: Option<WakeHandle>,
    spinner: bool,
    entry: OnceCell<Arc<Entry>>,
}

impl AsyncImage {
    /// An image read from the file at `path`.
    pub fn from_path(path: impl Into<PathBuf>) -> Self {
        Self::new(Source::Path(path.into()))
    }

    /// An image decoded from `bytes`. Two with the same bytes share a decode; the bytes are
    /// hashed when it starts.
    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Self {
        Self::new(Source::Bytes(bytes.into()))
    }

    fn new(source: Source) -> Self {
        Self {
            source,
            fit: None,
            wake: None,
            spinner: true,
            entry: OnceCell::new(),
        }
    }

    /// Shrinks what is decoded to fit `size` pixels, keeping its shape, so a large photo shown
    /// small holds little memory. It never enlarges. On a handle whose decode started, another
    /// size starts another decode at the next look.
    pub fn fit(mut self, size: impl Into<Size<u32>>) -> Self {
        let size = size.into();
        let fit = Some((size.width, size.height));
        if self.fit != fit {
            self.fit = fit;
            self.entry = OnceCell::new();
        }
        self
    }

    /// Wakes `wake` when the decode ends, such as [`wake_canvas`](crate::task::wake_canvas), so the
    /// canvas redraws then. Without one, a frame looks for the result every 33 ms while loading.
    pub fn redraw(mut self, wake: WakeHandle) -> Self {
        if let Some(entry) = self.entry.get() {
            entry.notify(wake);
        }
        self.wake = Some(wake);
        self
    }

    /// Whether the placeholder has a spinner, which it does by default.
    pub fn spinner(mut self, spinner: bool) -> Self {
        self.spinner = spinner;
        self
    }

    /// Sets how many pixel bytes of images nobody holds the cache keeps, 64 MiB by default. Images
    /// a handle holds stay whatever it is.
    pub fn set_cache_budget(bytes: usize) {
        cache::lock().set_budget(bytes);
    }

    fn entry(&self) -> &Arc<Entry> {
        self.entry.get_or_init(|| {
            let entry = cache::acquire(&self.source, self.fit);
            if let Some(wake) = self.wake {
                entry.notify(wake);
            }
            entry
        })
    }

    /// Where it is, starting the decode when this is the first look.
    pub fn state(&self) -> ImageState {
        self.entry().state()
    }

    /// The decoded image, once there is one.
    pub fn image(&self) -> Option<Image> {
        match self.state() {
            ImageState::Ready(image) => Some(image),
            _ => None,
        }
    }

    /// Draws the image fitted and centred in `rect`, or the placeholder: the surface colour with a
    /// spinner while loading, and with a cross when it failed.
    pub fn show<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<Response> {
        let state = self.state();
        // no hit of its own, but its accessibility node is kept by id
        ui.state.claim(Key::new(id, 0), rect);
        ui.accessible_region(id, 0, rect);
        ui.with_accessible(id, 0, |node| node.set_role(Role::Image));
        let palette = ui.theme.palette;
        match state {
            ImageState::Ready(image) => {
                IconMark::new(&image, palette.text).paint(ui, rect)?;
            }
            ImageState::Loading => {
                ui.fill(rect, palette.surface)?;
                if self.spinner {
                    let side = rect.width.min(rect.height).min(32.0);
                    Spinner::new(ui.theme).paint(ui, rect.centered(side, side))?;
                }
                if self.wake.is_none() {
                    ui.wake_at(clock::now() + POLL);
                }
            }
            ImageState::Failed(_) => {
                ui.fill(rect, palette.surface)?;
                let side = (rect.width.min(rect.height) / 2.0).min(24.0);
                Mark::new(MarkShape::Cross, palette.danger).paint(ui, rect.centered(side, side))?;
            }
        }
        Ok(Response {
            rect,
            ..Response::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::ClipboardImage;
    use crate::task;
    use crate::ui::rig::Rig;
    use std::thread;
    use std::time::Instant;

    fn red(side: u32) -> Vec<u8> {
        ClipboardImage {
            width: side,
            height: side,
            rgba: [255, 0, 0, 255].repeat((side * side) as usize),
        }
        .to_png()
        .expect("png")
    }

    /// Runs the loop's tasks until the image is not loading.
    fn pump(image: &AsyncImage) {
        let end = Instant::now() + Duration::from_secs(10);
        while matches!(image.state(), ImageState::Loading) {
            task::run_ready();
            assert!(Instant::now() < end, "never finished");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn loading_turns_ready_once_the_worker_is_done_and_the_loop_runs() {
        let image = AsyncImage::from_bytes(red(3));
        assert!(matches!(image.state(), ImageState::Loading));
        assert!(image.image().is_none());
        pump(&image);
        let ready = image.image().expect("ready");
        assert_eq!((ready.width, ready.height), (3, 3));
    }

    #[test]
    fn a_bad_file_and_bad_bytes_fail() {
        let missing = AsyncImage::from_path("no/such/file.png");
        let junk = AsyncImage::from_bytes(b"not an image".to_vec());
        pump(&missing);
        pump(&junk);
        assert!(matches!(missing.state(), ImageState::Failed(_)));
        assert!(matches!(junk.state(), ImageState::Failed(_)));
    }

    #[test]
    fn two_handles_of_one_source_decode_once() {
        let bytes: Arc<[u8]> = red(5).into();
        let (a, b) = (
            AsyncImage::from_bytes(Arc::clone(&bytes)),
            AsyncImage::from_bytes(bytes.to_vec()),
        );
        pump(&a);
        pump(&b);
        assert!(Arc::ptr_eq(a.entry(), b.entry()), "one entry, one decode");
        let fitted = AsyncImage::from_bytes(bytes).fit((2, 2));
        assert!(!Arc::ptr_eq(a.entry(), fitted.entry()), "another size");
    }

    #[test]
    fn fit_after_the_decode_started_still_shrinks() {
        let image = AsyncImage::from_bytes(red(40));
        pump(&image);
        let image = image.fit((10, 10));
        pump(&image);
        assert_eq!(image.image().expect("ready").width, 10);
    }

    #[test]
    fn a_large_image_is_shrunk_on_decode_when_asked() {
        let image = AsyncImage::from_bytes(red(40)).fit((10, 10));
        pump(&image);
        let ready = image.image().expect("ready");
        assert_eq!((ready.width, ready.height), (10, 10));
    }

    #[test]
    fn it_draws_the_placeholder_then_the_image() {
        let mut rig: Rig = Rig::new(40, 40).still();
        let image = AsyncImage::from_bytes(red(9)).spinner(false);
        let at = Rect::new(0.0, 0.0, 20.0, 20.0);
        rig.frame(|ui| {
            image.show(ui, 1, at).expect("draw");
        });
        let surface = rig.theme.palette.surface;
        assert_eq!(
            rig.pixel(10, 10),
            [surface.b, surface.g, surface.r, 255],
            "the surface colour while loading"
        );
        pump(&image);
        rig.frame(|ui| {
            image.show(ui, 1, at).expect("draw");
        });
        assert_eq!(
            rig.pixel(10, 10),
            [0, 0, 255, 255],
            "red, in the harness's BGRA"
        );
    }
}
