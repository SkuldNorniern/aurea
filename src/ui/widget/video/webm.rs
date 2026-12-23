//! WebM files as a [`VideoSource`].

use std::time::Duration;

use aurea_media::webm::Reader;
use aurea_media::{Codec, Track};
use aurea_video::vp8;

use super::file::{Input, decode_error, video_error};
use super::gpu::{self, Gpu};
use super::{VideoFrame, VideoSource};
use crate::render::YuvImage;
use crate::{AureaError, AureaResult};

/// The largest picture decoded, twice an 8K one.
const MAX_PIXELS: u64 = 1 << 26;

enum Decoder {
    Vp8(vp8::Decoder),
    Gpu(gpu::Decoder),
}

impl Decoder {
    /// The picture of `packet`, `None` when it shows none.
    fn decode(&mut self, packet: &[u8]) -> AureaResult<Option<YuvImage>> {
        match self {
            Self::Vp8(decoder) => {
                let frame = decoder.decode(packet).map_err(decode_error)?;
                Ok(frame.map(YuvImage::from))
            }
            Self::Gpu(decoder) => decoder.decode(packet).map(Some),
        }
    }

    fn is_lost(&self) -> bool {
        match self {
            Self::Vp8(_) => false,
            Self::Gpu(decoder) => decoder.is_lost(),
        }
    }
}

/// The video track of a WebM file.
pub(super) struct Webm {
    reader: Reader<Input>,
    decoder: Decoder,
    packet: Vec<u8>,
    /// When the packet shows, while it is not decoded.
    unread: Option<Duration>,
    /// The picture a seek went to.
    found: Option<(Duration, YuvImage)>,
    /// The time of the last picture given.
    last: Duration,
    /// Why the last packet did not decode, until one does.
    error: Option<AureaError>,
}

impl Webm {
    pub(super) fn new(input: Input, gpu: Gpu) -> AureaResult<Self> {
        let mut reader = Reader::new(input, Track::Video).map_err(video_error)?;
        let mut packet = Vec::new();
        let unread = reader.next_packet(&mut packet).map_err(video_error)?;
        let decoder = match reader.codec() {
            Codec::Vp8 => Decoder::Vp8(vp8::Decoder::new(MAX_PIXELS)),
            codec => Decoder::Gpu(gpu::Decoder::new(gpu, codec, &packet)?),
        };
        Ok(Self {
            reader,
            decoder,
            packet,
            unread,
            found: None,
            last: Duration::ZERO,
            error: None,
        })
    }

    /// Reads the next packet, unless one is waiting, and gives when it shows.
    fn load(&mut self) -> AureaResult<Option<Duration>> {
        if self.unread.is_none() {
            let read = self.reader.next_packet(&mut self.packet);
            self.unread = read.map_err(video_error)?;
        }
        Ok(self.unread)
    }

    /// Decodes the waiting packet. A damaged one is skipped, and decoding recovers at the next key
    /// frame.
    fn decode(&mut self) -> AureaResult<Option<YuvImage>> {
        self.unread = None;
        match self.decoder.decode(&self.packet) {
            Ok(picture) => {
                self.error = None;
                Ok(picture)
            }
            Err(error) if error.is_unsupported() || self.decoder.is_lost() => Err(error),
            Err(error) => {
                self.error = Some(error);
                Ok(None)
            }
        }
    }

    fn next(&mut self) -> AureaResult<Option<(Duration, YuvImage)>> {
        if let Some(found) = self.found.take() {
            return Ok(Some(found));
        }
        while let Some(time) = self.load()? {
            if let Some(picture) = self.decode()? {
                return Ok(Some((time, picture)));
            }
        }
        self.error.take().map_or(Ok(None), Err)
    }

    /// Goes to the picture shown at `time`.
    fn go(&mut self, time: Duration) -> AureaResult<()> {
        self.reader.seek(time).map_err(video_error)?;
        self.unread = None;
        self.found = None;
        if let Decoder::Gpu(decoder) = &mut self.decoder {
            decoder.reset()?;
        }
        while let Some(at) = self.load()? {
            if at > time && self.found.is_some() {
                break;
            }
            if let Some(picture) = self.decode()? {
                self.found = Some((at, picture));
            }
        }
        Ok(())
    }

    /// Whether the device was lost, and decoding goes on with another.
    fn renew(&mut self) -> AureaResult<bool> {
        match &mut self.decoder {
            Decoder::Vp8(_) => Ok(false),
            Decoder::Gpu(decoder) => decoder.renew(),
        }
    }
}

impl VideoSource for Webm {
    fn next_frame(&mut self) -> AureaResult<Option<VideoFrame>> {
        let mut next = self.next();
        if self.renew()? {
            self.go(self.last)?;
            next = self.next();
        }
        Ok(next?.map(|(time, picture)| {
            self.last = time;
            VideoFrame::new(time, picture)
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Image;
    #[cfg(feature = "zengpu")]
    use crate::render::ZenGpuContext;
    use crate::ui::widget::video::VideoPicture;

    const VP8: &[u8] = include_bytes!("../../../../aurea-video/tests/clip.webm");
    #[cfg(feature = "zengpu")]
    const VP9: &[u8] = include_bytes!("../../../../aurea-video/tests/vp9.webm");

    fn rgba(frame: &VideoFrame) -> AureaResult<Image> {
        match &frame.picture {
            VideoPicture::Rgba(image) => Ok(image.clone()),
            VideoPicture::Yuv(image) => image.image(),
        }
    }

    fn seeks_as_it_plays(clip: &mut Webm) -> AureaResult<()> {
        let mut frames = Vec::new();
        while let Some(frame) = clip.next_frame()? {
            frames.push((frame.time, rgba(&frame)?));
        }
        for ms in [1400, 0, 500, 733, 9000] {
            let time = Duration::from_millis(ms);
            clip.seek(time)?;
            let at = frames.partition_point(|(at, _)| *at <= time);
            // the frame shown then, and the one after it
            for (time, pixels) in frames.iter().skip(at - 1).take(2) {
                let frame = clip.next_frame()?.expect("a frame");
                assert_eq!(frame.time, *time);
                assert!(rgba(&frame)?.data[..] == pixels.data[..], "at {ms} ms");
            }
        }
        Ok(())
    }

    #[test]
    fn a_seek_gives_the_frame_that_playing_there_shows() -> AureaResult<()> {
        let mut clip = Webm::new(Input::Bytes(VP8.into()), Gpu::of_this_thread())?;
        seeks_as_it_plays(&mut clip)
    }

    /// Not every GPU decodes VP9.
    #[cfg(feature = "zengpu")]
    fn vp9() -> Option<Webm> {
        let context = ZenGpuContext::new().ok()?;
        let gpu = Gpu::given(context.into());
        Webm::new(Input::Bytes(VP9.into()), gpu).ok()
    }

    #[cfg(feature = "zengpu")]
    #[test]
    fn a_seek_in_vp9_gives_the_frame_that_playing_there_shows() -> AureaResult<()> {
        vp9().map_or(Ok(()), |mut clip| seeks_as_it_plays(&mut clip))
    }

    #[cfg(all(feature = "zengpu", not(target_vendor = "apple")))]
    #[test]
    fn vp9_goes_on_where_it_was_after_the_device_is_lost() -> AureaResult<()> {
        let Some(mut clip) = vp9() else {
            return Ok(());
        };
        let mut last = Duration::ZERO;
        for _ in 0..5 {
            last = clip.next_frame()?.expect("a frame").time;
        }
        if let Decoder::Gpu(decoder) = &clip.decoder {
            decoder.context().device().simulate_loss();
        }
        assert_eq!(clip.next_frame()?.expect("a frame").time, last);
        assert!(clip.next_frame()?.expect("a frame").time > last);
        Ok(())
    }
}
