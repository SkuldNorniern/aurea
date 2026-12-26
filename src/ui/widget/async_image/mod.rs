//! An image decoded off the UI thread, with a placeholder until it is there. Animations play.

mod cache;
mod reel;

use std::cell::{Cell, OnceCell};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::clock;
use crate::render::{Image, Rect, Size};
use crate::task::WakeHandle;
use crate::ui::accessibility::Role;
use crate::ui::frame::{Response, Ui};
use crate::ui::paint::{Component, IconMark, Mark, MarkShape, Spinner};
use crate::ui::state::{Key, WidgetId};
use crate::{AureaError, AureaResult};
use cache::{Entry, Options, Source, State};
use reel::Reel;

/// How often a frame looks for the decoded image when no [`WakeHandle`] was given.
const POLL: Duration = Duration::from_millis(33);

/// Where an [`AsyncImage`] is.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ImageState {
    /// Being read and decoded.
    Loading,
    /// Decoded, and shrunk when [`AsyncImage::fit`] asked. The first frame of an animation.
    Ready(Image),
    /// The file would not read or the bytes would not decode.
    Failed(AureaError),
}

/// An image read and decoded on a worker thread, drawn as a placeholder meanwhile.
///
/// Handles of the same source, and of the same [`fit`](Self::fit), share one decode, kept while a
/// handle holds it and for a while after, up to a budget of pixel bytes. PNG, JPEG, GIF, WebP, AVIF
/// and BMP are read, told apart by their signatures. A photo is turned as its EXIF data says.
///
/// An animated GIF, PNG, WebP or AVIF plays, as often as the file asks, and asks for frames only while it
/// is drawn. Reduced motion does not stop it, as in browsers; [`animated`](Self::animated) does.
/// Every frame is held decoded, so give a large one a [`fit`](Self::fit); one over 512 MiB of
/// pixels shows its first frame only.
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
    options: Options,
    wake: Option<WakeHandle>,
    spinner: bool,
    entry: OnceCell<Arc<Entry>>,
    playback: Cell<Playback>,
}

/// Where a handle's animation is.
#[derive(Clone, Copy, Debug)]
enum Playback {
    /// In step with the other handles of the source.
    Shared,
    /// To play from the first frame once decoded.
    Next,
    /// Playing since then.
    Since(Instant),
    /// Stopped after playing for that long.
    Paused(Duration),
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
            options: Options {
                fit: None,
                animated: true,
            },
            wake: None,
            spinner: true,
            entry: OnceCell::new(),
            playback: Cell::new(Playback::Shared),
        }
    }

    /// Shrinks what is decoded to fit `size` pixels, keeping its shape, so a large photo shown
    /// small holds little memory. It never enlarges. On a handle whose decode started, another
    /// size starts another decode at the next look.
    pub fn fit(self, size: impl Into<Size<u32>>) -> Self {
        let size = size.into();
        let options = Options {
            fit: Some((size.width, size.height)),
            ..self.options
        };
        self.decoded_with(options)
    }

    /// Whether an animation plays, which it does by default. Without it only the first frame is
    /// decoded.
    pub fn animated(self, animated: bool) -> Self {
        let options = Options {
            animated,
            ..self.options
        };
        self.decoded_with(options)
    }

    fn decoded_with(mut self, options: Options) -> Self {
        if self.options != options {
            self.options = options;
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
            let entry = cache::acquire(&self.source, self.options);
            if let Some(wake) = self.wake {
                entry.notify(wake);
            }
            entry
        })
    }

    /// Where it is, starting the decode when this is the first look.
    pub fn state(&self) -> ImageState {
        match self.entry().state() {
            State::Loading(None) => ImageState::Loading,
            State::Loading(Some(first)) => ImageState::Ready(first),
            State::Ready(reel) => ImageState::Ready(reel.first().clone()),
            State::Failed(error) => ImageState::Failed(error),
        }
    }

    /// The decoded image, once there is one.
    pub fn image(&self) -> Option<Image> {
        match self.state() {
            ImageState::Ready(image) => Some(image),
            _ => None,
        }
    }

    /// Whether it is an animation, known once every frame is decoded.
    pub fn is_animated(&self) -> bool {
        matches!(self.entry().state(), State::Ready(reel) if reel.is_animated())
    }

    /// Whether [`pause`](Self::pause) stopped this handle's animation.
    pub fn is_paused(&self) -> bool {
        matches!(self.playback.get(), Playback::Paused(_))
    }

    /// Stops this handle's animation at the frame it shows. Call it on the handle that is kept: a
    /// clone made before plays on.
    pub fn pause(&self) {
        let played = self.played(clock::now());
        self.playback.set(Playback::Paused(played));
    }

    /// Plays this handle's animation on from where it stopped.
    pub fn play(&self) {
        let now = clock::now();
        let playback = match self.played(now) {
            Duration::ZERO => Playback::Next,
            played => Playback::Since(now.checked_sub(played).unwrap_or(now)),
        };
        self.playback.set(playback);
    }

    /// Plays this handle's animation from its first frame.
    pub fn restart(&self) {
        self.playback.set(Playback::Next);
    }

    /// How long this handle's animation has played.
    fn played(&self, now: Instant) -> Duration {
        match self.playback.get() {
            Playback::Shared => {
                let start = self.entry().started();
                now.saturating_duration_since(start.unwrap_or(now))
            }
            Playback::Next => Duration::ZERO,
            Playback::Since(start) => now.saturating_duration_since(start),
            Playback::Paused(played) => played,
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
        // no hit of its own, but its accessibility node is kept by id
        ui.state.claim(Key::new(id, 0), rect);
        ui.accessible_region(id, 0, rect);
        ui.with_accessible(id, 0, |node| node.set_role(Role::Image));
        let palette = ui.theme.palette;
        let state = self.entry().state();
        if matches!(state, State::Loading(_)) && self.wake.is_none() {
            ui.wake_at(clock::now() + POLL);
        }
        match state {
            State::Ready(reel) => self.show_frame(ui, &reel, rect)?,
            State::Loading(Some(first)) => {
                IconMark::new(&first, palette.text).paint(ui, rect)?;
            }
            State::Loading(None) => {
                ui.fill(rect, palette.surface)?;
                if self.spinner {
                    let side = rect.width.min(rect.height).min(32.0);
                    Spinner::new(ui.theme).paint(ui, rect.centered(side, side))?;
                }
            }
            State::Failed(_) => {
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

    /// Draws the frame that is due, and asks for the next one while the image is in view.
    fn show_frame<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        reel: &Reel,
        rect: Rect,
    ) -> AureaResult<()> {
        let color = ui.theme.palette.text;
        if !reel.is_animated() {
            return IconMark::new(reel.first(), color).paint(ui, rect);
        }
        let now = clock::now();
        match self.playback.get() {
            Playback::Shared => self.entry().start(now),
            Playback::Next => self.playback.set(Playback::Since(now)),
            Playback::Since(_) | Playback::Paused(_) => {}
        }
        let (image, next) = reel.at(self.played(now));
        let seen = ui.state.clipped(rect);
        if let Some(next) = next
            && !self.is_paused()
            && seen.width > 0.0
            && seen.height > 0.0
        {
            ui.wake_at(now + next);
        }
        IconMark::new(image, color).paint(ui, rect)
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

    /// Two 1x1 frames of 50 ms each, played once.
    const TWO_FRAMES: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\x00\x00\x00\xff\x00\
        !\xf9\x04\x00\x05\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00\
        !\xf9\x04\x00\x05\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02L\x01\x00;";

    /// Runs the loop's tasks until every frame is decoded.
    fn pump_animation(image: &AsyncImage) {
        let end = Instant::now() + Duration::from_secs(10);
        while !image.is_animated() {
            task::run_ready();
            assert!(Instant::now() < end, "never finished");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Draws `image` at `x` in a clip 100 wide, and whether it asked for another frame.
    fn asks(rig: &mut Rig, image: &AsyncImage, x: f32) -> bool {
        rig.frame(|ui| {
            let mut clip = ui
                .begin_clip(Rect::new(0.0, 0.0, 100.0, 100.0))
                .expect("clip");
            image
                .show(clip.ui(), 1, Rect::new(x, 0.0, 9.0, 9.0))
                .expect("drawn");
            clip.end().expect("clip end");
        });
        rig.state.next_frame_at().is_some()
    }

    #[test]
    fn an_animation_asks_for_frames_only_while_it_plays_in_view() {
        let image = AsyncImage::from_bytes(TWO_FRAMES);
        pump_animation(&image);
        let mut rig = Rig::new((200, 100));
        assert!(!asks(&mut rig, &image, 200.0), "out of view");
        assert!(asks(&mut rig, &image, 0.0));
        image.pause();
        assert!(!asks(&mut rig, &image, 0.0), "paused");
        image.play();
        assert!(asks(&mut rig, &image, 0.0));
        clock::advance(Duration::from_millis(100));
        assert!(!asks(&mut rig, &image, 0.0), "played once");
        image.restart();
        assert!(asks(&mut rig, &image, 0.0));
    }
}
