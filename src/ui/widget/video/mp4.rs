//! MP4 files as a [`VideoSource`], decoded on the GPU.

use std::sync::Arc;
use std::time::Duration;

use aurea_media::h264::Config;
use aurea_media::mp4::Reader;
use aurea_media::{Codec, Track};
use aurea_render::ZenGpuVideoDecoder;

use super::file::{Input, video_error};
use super::{VideoFrame, VideoSource};
use crate::render::{DefaultGpu, YuvImage, ZenGpuContext};
use crate::{AureaError, AureaResult};

/// Pictures held back for one that shows before them. H.264 needs no more.
const HELD: usize = 16;

/// The device to decode on.
pub(super) struct Gpu(Option<DefaultGpu>);

impl Gpu {
    /// The one the canvases of this thread draw with.
    pub(super) fn of_this_thread() -> Self {
        Self(DefaultGpu::of_this_thread())
    }

    pub(super) fn given(context: Arc<ZenGpuContext>) -> Self {
        Self(Some(DefaultGpu::Open(context)))
    }
}

pub(super) fn open(input: Input, gpu: Gpu) -> AureaResult<Box<dyn VideoSource>> {
    // the file first, for its own error and no device opened for nothing
    let reader = Reader::new(input, Track::Video).map_err(video_error)?;
    let context = gpu.0.and_then(DefaultGpu::wait);
    let context = context.ok_or(AureaError::unsupported("video_codec"))?;
    Ok(Box::new(Mp4::new(reader, &context)?))
}

type Picture = (Duration, YuvImage);

/// The H.264 track of an MP4 file.
struct Mp4 {
    reader: Reader<Input>,
    config: Config,
    decoder: ZenGpuVideoDecoder,
    packet: Vec<u8>,
    /// Decoded, for later.
    held: Vec<Picture>,
    /// The picture a seek went to.
    found: Option<Picture>,
    /// The time of the last picture given.
    last: Duration,
    /// Why the last packet did not decode, until one does.
    error: Option<AureaError>,
}

fn decoder_for(config: &Config, context: &Arc<ZenGpuContext>) -> AureaResult<ZenGpuVideoDecoder> {
    let sets: Vec<&[u8]> = config.sets().iter().map(Vec::as_slice).collect();
    if context.is_lost() {
        return ZenGpuVideoDecoder::new(&context.replacement()?, &sets);
    }
    ZenGpuVideoDecoder::new(context, &sets)
}

impl Mp4 {
    fn new(reader: Reader<Input>, context: &Arc<ZenGpuContext>) -> AureaResult<Self> {
        let Codec::H264(config) = reader.codec().clone() else {
            return Err(AureaError::unsupported("video_codec"));
        };
        Ok(Self {
            decoder: decoder_for(&config, context)?,
            reader,
            config,
            packet: Vec::new(),
            held: Vec::new(),
            found: None,
            last: Duration::ZERO,
            error: None,
        })
    }

    /// Decodes the next packet. `false` after the last one.
    ///
    /// A damaged one is skipped, and decoding recovers at the next key frame.
    fn decode(&mut self) -> AureaResult<bool> {
        let read = self.reader.next_packet(&mut self.packet);
        let Some(time) = read.map_err(video_error)? else {
            return Ok(false);
        };
        let units: Vec<&[u8]> = self.config.units(&self.packet).collect();
        match self.decoder.decode(&units) {
            Ok(image) => {
                self.held.push((time, image));
                self.error = None;
            }
            Err(error) if error.is_unsupported() || self.decoder.context().is_lost() => {
                return Err(error);
            }
            Err(error) => self.error = Some(error),
        }
        Ok(true)
    }

    /// Takes the held picture that shows first, once none before it is left to decode.
    fn take_held(&mut self) -> Option<Picture> {
        let times = self.held.iter().enumerate();
        let (first, &(time, _)) = times.min_by_key(|(_, (time, _))| *time)?;
        let due = self.reader.earliest().is_none_or(|next| time < next);
        (due || self.held.len() > HELD).then(|| self.held.swap_remove(first))
    }

    /// The next picture in the order they show.
    fn next(&mut self) -> AureaResult<Option<Picture>> {
        loop {
            if let Some(picture) = self.take_held() {
                return Ok(Some(picture));
            }
            if !self.decode()? {
                return self.error.take().map_or(Ok(None), Err);
            }
        }
    }

    /// The picture a seek went to, or the next one.
    fn next_shown(&mut self) -> AureaResult<Option<Picture>> {
        match self.found.take() {
            Some(found) => Ok(Some(found)),
            None => self.next(),
        }
    }

    /// Goes to the picture shown at `time`.
    fn go(&mut self, time: Duration) -> AureaResult<()> {
        self.reader.seek(time);
        self.held.clear();
        self.found = None;
        self.error = None;
        self.decoder.reset()?;
        while let Some(picture) = self.next()? {
            if picture.0 > time && self.found.is_some() {
                self.held.push(picture);
                break;
            }
            self.found = Some(picture);
        }
        Ok(())
    }

    /// Whether the device was lost. The decoder is then a new one, on the device the canvases go on
    /// with.
    fn renew(&mut self) -> AureaResult<bool> {
        let lost = self.decoder.context().is_lost();
        if lost {
            self.decoder = decoder_for(&self.config, self.decoder.context())?;
        }
        Ok(lost)
    }
}

impl VideoSource for Mp4 {
    fn next_frame(&mut self) -> AureaResult<Option<VideoFrame>> {
        let mut next = self.next_shown();
        if self.renew()? {
            self.go(self.last)?;
            next = self.next_shown();
        }
        Ok(next?.map(|(time, image)| {
            self.last = time;
            VideoFrame::new(time, image)
        }))
    }

    fn seek(&mut self, time: Duration) -> AureaResult<()> {
        self.last = time;
        let gone = self.go(time);
        if self.renew()? {
            return self.go(time);
        }
        gone
    }

    fn duration(&self) -> Option<Duration> {
        self.reader.duration()
    }

    fn quarter_turns(&self) -> u8 {
        self.reader.quarter_turns()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Image;
    use crate::ui::widget::video::VideoPicture;

    const CLIP: &[u8] = include_bytes!("../../../../aurea-video/tests/clip.mp4");

    /// The clip, or `None` when no GPU here decodes it.
    fn clip() -> Option<(Arc<ZenGpuContext>, Mp4)> {
        let context = Arc::new(ZenGpuContext::new().ok()?);
        let reader = Reader::new(Input::Bytes(CLIP.into()), Track::Video).expect("a clip");
        let clip = Mp4::new(reader, &context).ok()?;
        Some((context, clip))
    }

    fn rgba(frame: &VideoFrame) -> AureaResult<Image> {
        match &frame.picture {
            VideoPicture::Rgba(image) => Ok(image.clone()),
            VideoPicture::Yuv(image) => image.image(),
        }
    }

    fn frames(clip: &mut Mp4) -> AureaResult<Vec<(Duration, Image)>> {
        let mut frames = Vec::new();
        while let Some(frame) = clip.next_frame()? {
            frames.push((frame.time, rgba(&frame)?));
        }
        Ok(frames)
    }

    #[test]
    fn a_seek_gives_the_frame_that_playing_there_shows() -> AureaResult<()> {
        let Some((_, mut clip)) = clip() else {
            return Ok(());
        };
        let played = frames(&mut clip)?;
        assert!(played.is_sorted_by(|(a, _), (b, _)| a < b));
        for ms in [900, 0, 433, 9000] {
            let time = Duration::from_millis(ms);
            clip.seek(time)?;
            let at = played.partition_point(|(at, _)| *at <= time) - 1;
            for ((time, image), (want_time, want)) in frames(&mut clip)?.iter().zip(&played[at..]) {
                assert_eq!(time, want_time);
                assert!(image.data[..] == want.data[..], "at {ms} ms");
            }
        }
        Ok(())
    }

    #[cfg(not(target_vendor = "apple"))]
    #[test]
    fn it_goes_on_where_it_was_after_the_device_is_lost() -> AureaResult<()> {
        let Some((context, mut clip)) = clip() else {
            return Ok(());
        };
        let mut last = Duration::ZERO;
        for _ in 0..5 {
            last = clip.next_frame()?.expect("a frame").time;
        }
        context.device().simulate_loss();
        assert_eq!(clip.next_frame()?.expect("a frame").time, last);
        assert!(clip.next_frame()?.expect("a frame").time > last);
        let replacement = context.replacement()?;
        assert!(Arc::ptr_eq(clip.decoder.context(), &replacement));
        Ok(())
    }
}
