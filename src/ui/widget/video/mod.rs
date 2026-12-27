//! A video, decoded on a worker thread a few frames ahead.

mod file;
mod frames;
#[cfg(feature = "zengpu")]
mod gpu;
#[cfg(not(feature = "zengpu"))]
#[path = "no_gpu.rs"]
mod gpu;
mod packets;
mod player;
#[cfg(feature = "sound")]
mod sound;
#[cfg(not(feature = "sound"))]
#[path = "no_sound.rs"]
mod sound;
mod subtitles;

use std::f32::consts::FRAC_PI_2;
use std::fmt::{Debug, Formatter, Result as FmtResult};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Waker;
use std::thread;
use std::time::Duration;

use crate::clock;
use crate::media::{MediaSource, Subtitles, Tracks};
#[cfg(feature = "zengpu")]
use crate::render::ZenGpuContext;
use crate::render::{Image, Rect, Size, YuvImage};
#[cfg(feature = "sound")]
use crate::sound::Sound;
use crate::task::WakeHandle;
use crate::ui::accessibility::Role;
use crate::ui::frame::{Response, Ui};
use crate::ui::paint::{Component, IconMark, Mark, MarkShape, Spinner, fitted};
use crate::ui::state::{Key, WidgetId};
use crate::{AureaError, AureaResult};
use file::Place;
use frames::{Decoded, Frames};
use gpu::Gpu;
use packets::InStream;
use player::Shared;
use sound::{Given, Track};

/// How often a draw looks for a frame when no [`WakeHandle`] was given.
const POLL: Duration = Duration::from_millis(16);

/// A picture of a video, and when it shows.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct VideoFrame {
    /// From the start of the video.
    pub time: Duration,
    /// The picture.
    pub picture: VideoPicture,
}

impl VideoFrame {
    /// `picture`, an [`Image`] or a [`YuvImage`], shown from `time` on.
    pub fn new(time: Duration, picture: impl Into<VideoPicture>) -> Self {
        Self {
            time,
            picture: picture.into(),
        }
    }
}

/// The picture of a [`VideoFrame`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum VideoPicture {
    /// RGBA. [`Image::opaque`] skips a scan of its alpha.
    Rgba(Image),
    /// YUV 4:2:0, which most decoders give. ZenGPU draws it with less work and memory.
    Yuv(YuvImage),
}

impl From<Image> for VideoPicture {
    fn from(image: Image) -> Self {
        Self::Rgba(image)
    }
}

impl From<YuvImage> for VideoPicture {
    fn from(image: YuvImage) -> Self {
        Self::Yuv(image)
    }
}

impl VideoPicture {
    /// Width and height in pixels.
    pub fn size(&self) -> Size<u32> {
        match self {
            Self::Rgba(image) => Size::new(image.width, image.height),
            Self::Yuv(image) => image.size(),
        }
    }

    /// Draws it turned by `turns` quarters, fitted and centred in `rect`.
    fn paint<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, turns: u8, rect: Rect) -> AureaResult<()> {
        if turns == 0 {
            return self.paint_upright(ui, rect);
        }
        let (width, height) = if turns.is_multiple_of(2) {
            (rect.width, rect.height)
        } else {
            (rect.height, rect.width)
        };
        let middle = Rect::new(-width / 2.0, -height / 2.0, width, height);
        ui.ctx.save()?;
        ui.ctx
            .translate(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)?;
        ui.ctx.rotate(f32::from(turns) * FRAC_PI_2)?;
        let painted = self.paint_upright(ui, middle);
        ui.ctx.restore()?;
        painted
    }

    fn paint_upright<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        match self {
            Self::Rgba(image) => IconMark::new(image, ui.theme.palette.text).paint(ui, rect),
            Self::Yuv(image) => ui.ctx.draw_yuv(image, fitted(image.size(), rect)),
        }
    }
}

/// Where a [`Video`] takes its frames from: a decoder of the app's own. Called on a worker thread.
pub trait VideoSource: Send + 'static {
    /// The next frame, in the order they show, or `None` after the last. It may block:
    /// a few frames are decoded ahead.
    fn next_frame(&mut self) -> AureaResult<Option<VideoFrame>>;

    /// Goes to `time`. The next frame is the one shown then, or an earlier one: those before it
    /// are passed over.
    fn seek(&mut self, time: Duration) -> AureaResult<()>;

    /// How long the video is, when known. Asked once, at the start.
    fn duration(&self) -> Option<Duration> {
        None
    }

    /// How often to turn the frames by 90 degrees clockwise to show them. Asked once, at the start.
    fn quarter_turns(&self) -> u8 {
        0
    }
}

/// Where a [`Video`] is.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum VideoState {
    /// Before its first frame.
    Loading,
    /// It has a frame to show.
    Ready,
    /// The file would not read or its video would not decode.
    Failed(AureaError),
}

enum Origin {
    File(Place),
    Media(MediaSource),
    Source(Box<dyn VideoSource>),
}

impl Origin {
    fn open(self, gpu: Gpu) -> AureaResult<Box<dyn Frames>> {
        let packets = match self {
            Self::File(file) => packets::open(file.open()?)?,
            Self::Media(source) => Box::new(InStream::new(&source)),
            Self::Source(source) => return Ok(Box::new(frames::Given::new(source))),
        };
        Ok(Box::new(Decoded::new(packets, gpu)))
    }

    /// The stream it is, when that can still get a sound.
    fn media(&self) -> Option<MediaSource> {
        match self {
            Self::Media(source) => Some(source.clone()),
            _ => None,
        }
    }

    fn file(&self) -> Option<Place> {
        match self {
            Self::File(file) => Some(file.clone()),
            _ => None,
        }
    }
}

/// Stops the worker when the last [`Video`] of it is dropped.
struct Handle {
    shared: Arc<Shared>,
    /// The stream it plays, for its subtitles.
    media: Option<MediaSource>,
    /// Taken when the worker starts.
    origin: Mutex<Option<Origin>>,
    /// The device to decode on, when the app gave one.
    gpu: Mutex<Option<Gpu>>,
    /// The sound the app gave.
    sound: Mutex<Option<Given>>,
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.shared.close();
    }
}

/// A video. It reads:
///
/// - WebM files with VP8, VP9 or AV1 video.
/// - MP4 files with H.264, VP9 or AV1 video.
/// - Those as a stream, from a [`MediaSource`].
/// - Frames of the app's own decoder, through [`VideoSource`].
///
/// With the `zengpu` feature the GPU decodes all but VP8, progressive, in 8 bits and for VP9 and AV1
/// in 10. Where it does not, AV1 is decoded in software, in any depth. HDR is tone mapped. H.264 and VP9 need it: without the feature they fail
/// as [`AureaError::MissingFeature`], and on a GPU that cannot decode them as
/// [`AureaError::CodecUnsupported`].
///
/// Files play their sound, AAC in MP4 and Opus or Vorbis in WebM, with the `sound` feature. The picture
/// follows it.
///
/// Subtitles come from the file, by [`set_subtitle_track`](Self::set_subtitle_track), from the app,
/// by [`set_subtitles`](Self::set_subtitles), or with a [`MediaSource`].
///
/// It plays from the first [`show`](Self::show) on, and only while it is drawn. When frames are not
/// decoded in time, one with sound skips some and one without plays slower. Clones are the same
/// video.
///
/// ```rust,no_run
/// # use aurea::ui::{Ui, Video};
/// # fn f(ui: &mut Ui<'_, u8>, clip: &Video) -> aurea::AureaResult<()> {
/// // once, keeping it between frames:
/// let clip = Video::from_path("clip.mp4").looping(true);
/// // each frame:
/// clip.show(ui, 1, aurea::Rect::new(10.0, 10.0, 640.0, 360.0))?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
#[must_use = "nothing is read or drawn until it is shown"]
pub struct Video {
    handle: Arc<Handle>,
}

impl Debug for Video {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Video")
            .field("state", &self.look_state())
            .field("position", &self.position())
            .finish_non_exhaustive()
    }
}

impl Video {
    /// A video read from the file at `path`, a part at a time.
    pub fn from_path(path: impl Into<PathBuf>) -> Self {
        Self::new(Origin::File(Place::Path(path.into())))
    }

    /// A video in `bytes`, a whole file.
    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Self {
        Self::new(Origin::File(Place::Bytes(bytes.into())))
    }

    /// A video that plays while the app adds to `source`. Where a part is missing it waits for it.
    pub fn from_media(source: &MediaSource) -> Self {
        Self::new(Origin::Media(source.clone()))
    }

    /// A video with the frames of `source`.
    pub fn from_source(source: impl VideoSource) -> Self {
        Self::new(Origin::Source(Box::new(source)))
    }

    fn new(origin: Origin) -> Self {
        Self {
            handle: Arc::new(Handle {
                shared: Arc::new(Shared::new()),
                media: origin.media(),
                origin: Mutex::new(Some(origin)),
                gpu: Mutex::new(None),
                sound: Mutex::new(None),
            }),
        }
    }

    /// Whether it starts over at its end. Off by default.
    pub fn looping(self, looping: bool) -> Self {
        self.shared().lock().looping = looping;
        self
    }

    /// Wakes `wake` when a frame that is waited for is there, such as
    /// [`wake_canvas`](crate::task::wake_canvas), so the canvas redraws then. Without one, a draw
    /// looks for it every 16 ms.
    pub fn redraw(self, wake: WakeHandle) -> Self {
        self.shared().lock().wake = Some(wake);
        self
    }

    /// Decodes on `context`, for a canvas [made with it](crate::render::Canvas::with_gpu_context).
    /// Without this it is the device canvases share by default. Does nothing once it was shown.
    #[cfg(feature = "zengpu")]
    pub fn with_gpu_context(self, context: Arc<ZenGpuContext>) -> Self {
        *self.gpu() = Some(Gpu::given(context));
        self
    }

    /// Plays `sound` with it, in place of what is in the file: a track of its own, or the sound for
    /// a [`VideoSource`]. The picture follows it. Does nothing once it was shown.
    ///
    /// Its volume is the video's from then on, and it starts over when the video does.
    #[cfg(feature = "sound")]
    pub fn with_sound(self, sound: Sound) -> Self {
        *self.sound() = Some(sound);
        self
    }

    fn sound(&self) -> MutexGuard<'_, Option<Given>> {
        let sound = self.handle.sound.lock();
        sound.unwrap_or_else(PoisonError::into_inner)
    }

    fn gpu(&self) -> MutexGuard<'_, Option<Gpu>> {
        let gpu = self.handle.gpu.lock();
        gpu.unwrap_or_else(PoisonError::into_inner)
    }

    fn shared(&self) -> &Shared {
        &self.handle.shared
    }

    /// Starts the worker, once.
    fn start(&self) {
        let origin = self.handle.origin.lock();
        let Some(origin) = origin.unwrap_or_else(PoisonError::into_inner).take() else {
            return;
        };
        let gpu = self.gpu().take().unwrap_or_else(Gpu::of_this_thread);
        let sound = self.sound().take();
        let shared = Arc::clone(&self.handle.shared);
        let worker = thread::Builder::new().name("aurea-video".into());
        let started = worker.spawn(move || {
            let media = origin.media().filter(|_| sound.is_none());
            let track = Track::open(sound, &origin);
            let file = origin.file();
            if let Some(Ok(input)) = file.as_ref().map(Place::open) {
                shared.lock().tracks = Tracks::read(input).unwrap_or_default();
            }
            match origin.open(gpu) {
                Ok(frames) => shared.run(frames, track, media, file),
                Err(error) => shared.fail(error),
            }
        });
        if started.is_err() {
            self.shared().fail(AureaError::ElementOperationFailed);
        }
    }

    /// Where it is, starting to read when this is the first look.
    pub fn state(&self) -> VideoState {
        self.start();
        self.look_state()
    }

    fn look_state(&self) -> VideoState {
        let state = self.shared().lock();
        match (&state.error, state.picture()) {
            (Some(error), _) => VideoState::Failed(error.clone()),
            (None, Some(_)) => VideoState::Ready,
            (None, None) => VideoState::Loading,
        }
    }

    /// The frame it shows, once there is one, as decoded: not [turned](VideoSource::quarter_turns).
    pub fn picture(&self) -> Option<VideoPicture> {
        self.shared().lock().picture().cloned()
    }

    /// Width and height of the frame it shows, once there is one.
    pub fn size(&self) -> Option<Size<u32>> {
        let state = self.shared().lock();
        let size = state.picture()?.size();
        Some(if state.quarter_turns.is_multiple_of(2) {
            size
        } else {
            Size::new(size.height, size.width)
        })
    }

    /// How long it is, once read and when the source gives a duration.
    pub fn duration(&self) -> Option<Duration> {
        self.shared().lock().duration
    }

    /// The time in the video of what it shows.
    pub fn position(&self) -> Duration {
        self.shared().lock().position()
    }

    /// Goes to `time`, or to the end when that is earlier. The frame it shows stays until the one
    /// there is decoded. One that is [over](Self::is_ended) is paused there. [Pause](Self::pause) while a slider that seeks is held: a playing video
    /// moves on from under it.
    pub fn seek(&self, time: Duration) {
        self.shared().lock().seek(time);
        self.shared().notify();
    }

    /// Whether [`pause`](Self::pause) stopped it, or a [`seek`](Self::seek) once it was over.
    pub fn is_paused(&self) -> bool {
        self.shared().lock().paused
    }

    /// Whether it is over. A looping one never is.
    pub fn is_ended(&self) -> bool {
        self.shared().lock().is_ended()
    }

    /// Whether it stands still because its [`MediaSource`] lacks the next part.
    pub fn is_waiting(&self) -> bool {
        self.shared().lock().is_waiting()
    }

    /// Stops it at the frame it shows. Before the first [`show`](Self::show), it stops at the first
    /// frame.
    pub fn pause(&self) {
        self.shared().lock().pause(clock::now());
    }

    /// Plays it on from where it stopped, or from the start when it is over.
    pub fn play(&self) {
        self.shared().lock().play();
        self.shared().notify();
    }

    /// Plays it from the start.
    pub fn restart(&self) {
        self.seek(Duration::ZERO);
        self.play();
    }

    /// How loud its sound is, from 0 to 1. 1 at the start.
    pub fn volume(&self) -> f32 {
        self.shared().lock().volume()
    }

    /// Makes its sound louder or quieter. 0 is silent.
    pub fn set_volume(&self, volume: f32) {
        self.shared().lock().set_volume(volume);
    }

    /// The tracks of sound and subtitles in its file, to choose from. Empty until it was read. A
    /// [`Stream`](crate::media::Stream) has its own.
    pub fn tracks(&self) -> Tracks {
        self.shared().lock().tracks.clone()
    }

    /// Which of the [tracks](Self::tracks) of sound plays. The first at the start.
    pub fn sound_track(&self) -> usize {
        self.shared().lock().choice.sound
    }

    /// Plays another track of sound of its file, as in another language, on from where it is.
    pub fn set_sound_track(&self, index: usize) {
        self.shared().lock().pick_sound(index);
        self.shared().notify();
    }

    /// Which of the [tracks](Self::tracks) of subtitles shows. None at the start.
    pub fn subtitle_track(&self) -> Option<usize> {
        self.shared().lock().choice.subtitles
    }

    /// Shows a track of subtitles of its file over the picture, or none.
    pub fn set_subtitle_track(&self, index: Option<usize>) {
        self.shared().lock().pick_subtitles(index);
        self.shared().notify();
    }

    /// Shows `subtitles` over the picture, such as those of a file of their own, in place of the
    /// ones before. [`Subtitles::default`] has none.
    pub fn set_subtitles(&self, subtitles: Subtitles) {
        self.shared().lock().set_subtitles(subtitles);
    }

    /// Draws the frame that is due, fitted and centred in `rect`. Before the first one: the surface
    /// colour with a spinner, or with a cross when it failed.
    pub fn show<Id: WidgetId>(
        &self,
        ui: &mut Ui<'_, Id>,
        id: Id,
        rect: Rect,
    ) -> AureaResult<Response> {
        self.start();
        // no hit of its own, but its accessibility node is kept by id
        ui.state.claim(Key::new(id, 0), rect);
        ui.accessible_region(id, 0, rect);
        ui.with_accessible(id, 0, |node| node.set_role(Role::Image));
        let seen = ui.state.clipped(rect);
        if seen.width > 0.0 && seen.height > 0.0 {
            self.show_frame(ui, rect)?;
        }
        Ok(Response {
            rect,
            ..Response::default()
        })
    }

    fn show_frame<Id: WidgetId>(&self, ui: &mut Ui<'_, Id>, rect: Rect) -> AureaResult<()> {
        let now = clock::now();
        let media = self.handle.media.as_ref();
        if let Some(media) = media.filter(|_| self.is_paused()) {
            media.wake_later(&Waker::from(Arc::clone(&self.handle.shared)));
        }
        let told = media.map(MediaSource::subtitles);
        let (look, turns, failed, has_wake) = {
            let mut state = self.shared().lock();
            (
                state.look(now, told),
                state.quarter_turns,
                state.error.is_some(),
                state.wake.is_some(),
            )
        };
        // frames that are over made room
        self.shared().notify();
        if let Some(next) = look.next {
            ui.wake_at(now + next);
        } else if look.waiting && !failed && !has_wake {
            ui.wake_at(now + POLL);
        }
        let palette = ui.theme.palette;
        if let Some(picture) = &look.picture {
            picture.paint(ui, turns, rect)?;
            let size = picture.size();
            let size = if turns.is_multiple_of(2) {
                size
            } else {
                Size::new(size.height, size.width)
            };
            let cues = look.subtitles.at(look.position);
            return subtitles::paint(ui, cues, fitted(size, rect));
        }
        ui.fill(rect, palette.surface)?;
        let side = rect.width.min(rect.height);
        if failed {
            let side = (side / 2.0).min(24.0);
            Mark::new(MarkShape::Cross, palette.danger).paint(ui, rect.centered(side, side))
        } else {
            let side = side.min(32.0);
            Spinner::new(ui.theme).paint(ui, rect.centered(side, side))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::Cue;
    use crate::ui::rig::Rig;
    use std::mem;
    use std::time::Instant;

    const STAY: Duration = Duration::from_millis(100);

    /// Frames 100 ms apart, as wide as their number, counted from 1.
    struct Steps {
        next: u32,
        count: u32,
    }

    impl VideoSource for Steps {
        fn next_frame(&mut self) -> AureaResult<Option<VideoFrame>> {
            if self.next == self.count {
                return Ok(None);
            }
            let time = STAY * self.next;
            self.next += 1;
            let image = Image::new((self.next, 1), vec![255; self.next as usize * 4]);
            Ok(Some(VideoFrame::new(time, image)))
        }

        fn seek(&mut self, time: Duration) -> AureaResult<()> {
            // one early, which is allowed
            let index = u32::try_from(time.as_millis() / STAY.as_millis()).unwrap_or(u32::MAX);
            self.next = index.min(self.count - 1).saturating_sub(1);
            Ok(())
        }
    }

    fn steps(count: u32) -> Video {
        Video::from_source(Steps { next: 0, count })
    }

    fn draw(rig: &mut Rig, video: &Video) {
        rig.frame(|ui| {
            let rect = Rect::new(0.0, 0.0, 50.0, 50.0);
            video.show(ui, 1, rect).expect("drawn");
        });
    }

    /// Draws until frame `number` shows, waiting for the worker.
    fn shows(rig: &mut Rig, video: &Video, number: u32) {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            draw(rig, video);
            let shown = video.size().map(|size| size.width);
            if shown == Some(number) && !video.shared().lock().is_seeking() {
                // it may have come after the draw, which starts the clock
                draw(rig, video);
                return;
            }
            assert!(Instant::now() < end, "{shown:?} shows, not {number}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Lets the worker decode all it may, so the clock is not held back.
    fn settle(video: &Video) {
        let end = Instant::now() + Duration::from_secs(10);
        while !video.shared().lock().is_full() {
            assert!(Instant::now() < end, "never decoded");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn frames_follow_the_clock_and_pause_holds_it() {
        let mut rig = Rig::new((100, 100));
        let video = steps(20);
        shows(&mut rig, &video, 1);
        settle(&video);
        clock::advance(STAY * 2);
        draw(&mut rig, &video);
        assert_eq!(video.size().map(|size| size.width), Some(3));
        assert_eq!(video.position(), STAY * 2);
        assert!(rig.state.next_frame_at().is_some());
        video.pause();
        clock::advance(STAY * 2);
        draw(&mut rig, &video);
        assert_eq!(video.position(), STAY * 2);
        assert!(rig.state.next_frame_at().is_none(), "paused");
        video.play();
        draw(&mut rig, &video);
        assert!(rig.state.next_frame_at().is_some());
    }

    #[test]
    fn a_seek_shows_the_frame_there_while_paused() {
        let mut rig = Rig::new((100, 100));
        let video = steps(20);
        video.pause();
        shows(&mut rig, &video, 1);
        for index in [12, 3, 19] {
            let time = STAY * index + STAY / 2;
            video.seek(time);
            shows(&mut rig, &video, index + 1);
            assert_eq!(video.position(), time);
        }
    }

    #[test]
    fn it_ends_after_the_last_frame_and_plays_again_from_the_first() {
        let mut rig = Rig::new((100, 100));
        let video = steps(3);
        shows(&mut rig, &video, 1);
        settle(&video);
        clock::advance(STAY * 2);
        draw(&mut rig, &video);
        assert!(!video.is_ended(), "the last frame stays its time");
        clock::advance(STAY);
        draw(&mut rig, &video);
        assert!(video.is_ended());
        assert!(rig.state.next_frame_at().is_none());
        video.play();
        shows(&mut rig, &video, 1);
        assert!(!video.is_ended());
    }

    #[test]
    fn a_seek_leaves_one_that_is_over_paused() {
        let mut rig = Rig::new((100, 100));
        let video = steps(8);
        video.seek(STAY * 9);
        shows(&mut rig, &video, 8);
        settle(&video);
        clock::advance(STAY);
        draw(&mut rig, &video);
        assert!(video.is_ended());
        video.seek(STAY * 2);
        shows(&mut rig, &video, 3);
        settle(&video);
        clock::advance(STAY * 2);
        draw(&mut rig, &video);
        assert_eq!(video.position(), STAY * 2);
        video.play();
        draw(&mut rig, &video);
        clock::advance(STAY);
        draw(&mut rig, &video);
        assert_eq!(video.position(), STAY * 3);
    }

    #[test]
    fn a_paused_looping_one_stays_on_its_last_frame() {
        let mut rig = Rig::new((100, 100));
        let video = steps(8).looping(true);
        video.pause();
        shows(&mut rig, &video, 1);
        // out of the queue and in it
        for time in [STAY * 9, STAY * 7, STAY * 9] {
            video.seek(time);
            shows(&mut rig, &video, 8);
            settle(&video);
            draw(&mut rig, &video);
            assert_eq!(video.size().map(|size| size.width), Some(8));
            assert!(video.position() >= STAY * 7);
        }
        video.play();
        draw(&mut rig, &video);
        clock::advance(STAY / 2);
        draw(&mut rig, &video);
        assert_eq!(video.size().map(|size| size.width), Some(1));
    }

    #[test]
    fn a_looping_one_starts_over() {
        let mut rig = Rig::new((100, 100));
        let video = steps(3).looping(true);
        shows(&mut rig, &video, 1);
        settle(&video);
        clock::advance(STAY * 3);
        draw(&mut rig, &video);
        assert_eq!(video.size().map(|size| size.width), Some(1));
        assert_eq!(video.position(), Duration::ZERO);
    }

    /// One frame, red on the left and blue on the right, to turn once.
    struct Lying(bool);

    impl VideoSource for Lying {
        fn next_frame(&mut self) -> AureaResult<Option<VideoFrame>> {
            let pixels = vec![255, 0, 0, 255, 0, 0, 255, 255];
            let frame = VideoFrame::new(Duration::ZERO, Image::new((2, 1), pixels));
            Ok(mem::take(&mut self.0).then_some(frame))
        }

        fn seek(&mut self, _: Duration) -> AureaResult<()> {
            self.0 = true;
            Ok(())
        }

        fn quarter_turns(&self) -> u8 {
            1
        }
    }

    #[test]
    fn a_turned_one_is_shown_upright() {
        let mut rig = Rig::new((50, 50));
        let video = Video::from_source(Lying(true));
        shows(&mut rig, &video, 1);
        assert_eq!(video.size(), Some(Size::new(1, 2)));
        let (pixels, width, _) = rig.pixels().expect("pixels");
        let at = |x: usize, y: usize| pixels[y * width as usize + x] & 0xFF_FFFF;
        assert_eq!((at(25, 5), at(25, 45)), (0xFF_0000, 0x00_00FF));
        assert_eq!(at(16, 5), 0xFF_0000, "it fills its half of the width");
        assert_ne!(at(8, 5), 0xFF_0000, "and no more");
    }

    #[test]
    fn subtitles_show_in_their_time() {
        let mut rig = Rig::new((200, 200));
        let video = steps(5);
        video.pause();
        shows(&mut rig, &video, 1);
        let picture = rig.pixels().map(|(pixels, ..)| pixels.to_vec());
        video.set_subtitles(Subtitles::new([
            Cue::new(STAY / 2..STAY, "Hello"),
            Cue::new(STAY * 3..STAY * 4, "later"),
        ]));
        draw(&mut rig, &video);
        assert_eq!(rig.pixels().map(|(pixels, ..)| pixels.to_vec()), picture);
        video.seek(STAY / 2);
        shows(&mut rig, &video, 1);
        assert_ne!(rig.pixels().map(|(pixels, ..)| pixels.to_vec()), picture);
        video.set_subtitles(Subtitles::default());
        draw(&mut rig, &video);
        assert_eq!(rig.pixels().map(|(pixels, ..)| pixels.to_vec()), picture);
    }

    #[test]
    fn a_stream_brings_its_subtitles() {
        let source = MediaSource::new();
        let video = Video::from_media(&source);
        source.set_subtitles(Subtitles::new([Cue::new(STAY..STAY * 2, "Hello")]));
        let count = || {
            let told = video.handle.media.as_ref().map(MediaSource::subtitles);
            let look = video.shared().lock().look(clock::now(), told);
            look.subtitles.cues().len()
        };
        assert_eq!(count(), 1);
        let own = ["one", "two"].map(|text| Cue::new(STAY..STAY * 2, text));
        video.set_subtitles(Subtitles::new(own));
        assert_eq!(count(), 2, "those of the app come first");
    }

    #[test]
    fn the_tracks_of_a_file_are_picked() {
        const CLIP: &[u8] = include_bytes!("../../../../aurea-video/tests/tracks.webm");
        let mut rig = Rig::new((100, 100));
        let video = Video::from_bytes(CLIP);
        video.set_volume(0.0);
        video.pause();
        video.set_sound_track(1);
        video.set_subtitle_track(Some(0));
        let is_told = || {
            video
                .shared()
                .lock()
                .look(clock::now(), None)
                .subtitles
                .cues()
                .len()
                == 1
        };
        let end = Instant::now() + Duration::from_secs(10);
        while !is_told() {
            assert!(Instant::now() < end, "never read");
            draw(&mut rig, &video);
            thread::sleep(Duration::from_millis(1));
        }
        let tracks = video.tracks();
        let languages: Vec<_> = tracks
            .sounds
            .iter()
            .map(|it| it.language.as_deref())
            .collect();
        assert_eq!(languages, [Some("eng"), Some("kor")]);
        assert_eq!(tracks.subtitles.len(), 1);
        assert_eq!((video.sound_track(), video.subtitle_track()), (1, Some(0)));
        video.set_subtitle_track(None);
        assert!(!is_told() && video.subtitle_track().is_none());
    }

    #[test]
    fn a_missing_file_fails() {
        let video = Video::from_path("no/such/file.webm");
        let end = Instant::now() + Duration::from_secs(10);
        while matches!(video.state(), VideoState::Loading) {
            assert!(Instant::now() < end, "never finished");
            thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(video.state(), VideoState::Failed(_)));
    }

    #[cfg(feature = "sound")]
    #[test]
    fn a_source_plays_the_sound_given() -> AureaResult<()> {
        let sound = Sound::from_samples(vec![0.0; 48_000], 48_000, 1)?;
        let mut rig = Rig::new((100, 100));
        let video = steps(10).with_sound(sound);
        let end = Instant::now() + Duration::from_secs(10);
        while video.position() < STAY * 2 {
            assert!(Instant::now() < end, "it stands still");
            draw(&mut rig, &video);
            thread::sleep(Duration::from_millis(1));
        }
        let state = video.shared().lock();
        assert!(state.track.as_ref().and_then(Track::position) >= Some(state.position()));
        Ok(())
    }

    #[cfg(feature = "sound")]
    #[test]
    fn the_sound_starts_over_with_the_picture() -> AureaResult<()> {
        let sound = Sound::from_samples(vec![0.0; 48_000], 48_000, 1)?;
        let mut rig = Rig::new((100, 100));
        let video = steps(10).looping(true).with_sound(sound);
        video.pause();
        shows(&mut rig, &video, 1);
        video.seek(STAY * 20);
        shows(&mut rig, &video, 10);
        settle(&video);
        video.play();
        let end = Instant::now() + Duration::from_secs(10);
        let is_heard = || {
            let state = video.shared().lock();
            state.track.as_ref().and_then(Track::position) > Some(STAY)
        };
        while !(is_heard() && video.position() < STAY * 9) {
            assert!(Instant::now() < end, "silent");
            draw(&mut rig, &video);
            clock::advance(Duration::from_millis(1));
            thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    #[cfg(feature = "sound")]
    #[test]
    fn the_picture_follows_the_sound() {
        const CLIP: &[u8] = include_bytes!("../../../../aurea-video/tests/sound.webm");
        let mut rig = Rig::new((100, 100));
        let video = Video::from_bytes(CLIP).looping(true);
        video.set_volume(0.0);
        let heard = || {
            let state = video.shared().lock();
            state.track.as_ref().and_then(Track::position)
        };
        let end = Instant::now() + Duration::from_secs(10);
        let mut follows = 0;
        while follows < 20 {
            assert!(Instant::now() < end, "the picture went its own way");
            let before = heard();
            draw(&mut rig, &video);
            let at = video.position();
            // a slow machine may have no frame ready
            if !at.is_zero() && before <= Some(at) && Some(at) <= heard() {
                follows += 1;
            }
            thread::sleep(Duration::from_millis(1));
        }
        video.pause();
        let at = video.position();
        thread::sleep(Duration::from_millis(100));
        draw(&mut rig, &video);
        assert_eq!(video.position(), at);
        // what the device has already plays on for a moment
        let end = Instant::now() + Duration::from_secs(5);
        let mut last = None;
        while last.is_none() || last != heard() {
            assert!(Instant::now() < end, "the sound goes on");
            last = heard();
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_stream_waits_for_its_next_part() -> AureaResult<()> {
        const CLIP: &[u8] = include_bytes!("../../../../aurea-video/tests/sound.webm");
        let mut rig = Rig::new((100, 100));
        let source = MediaSource::new();
        let buffer = source.add_buffer();
        let video = Video::from_media(&source);
        video.set_volume(0.0);
        let until = |rig: &mut Rig, is_so: &dyn Fn() -> bool| {
            let end = Instant::now() + Duration::from_secs(10);
            while !is_so() {
                assert!(Instant::now() < end, "never: {video:?}");
                draw(rig, &video);
                // the picture goes by the clock once the sound is over
                clock::advance(Duration::from_millis(1));
                thread::sleep(Duration::from_millis(1));
            }
        };
        let (first, rest) = CLIP.split_at(CLIP.len() / 2);
        buffer.append(first)?;
        until(&mut rig, &|| {
            video.is_waiting() && !video.position().is_zero()
        });
        let stopped = video.position();
        assert!(!video.is_ended() && stopped < Duration::from_millis(900));
        buffer.append(rest)?;
        source.finish();
        until(&mut rig, &|| video.is_ended());
        assert!(video.position() > stopped && !video.is_waiting());
        assert_eq!(video.duration(), source.duration());
        Ok(())
    }
}
