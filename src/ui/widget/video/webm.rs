//! WebM files as a [`VideoSource`].

use std::time::Duration;

use aurea_media::Track;
use aurea_media::webm::Reader;
use aurea_video::Frame;
use aurea_video::vp8::Decoder;

use super::file::{Input, decode_error, video_error};
use super::{VideoFrame, VideoSource};
use crate::render::YuvImage;
use crate::{AureaError, AureaResult};

/// The largest picture decoded, twice an 8K one.
const MAX_PIXELS: u64 = 1 << 26;

/// The VP8 track of a WebM file.
pub(super) struct Webm {
    reader: Reader<Input>,
    decoder: Decoder,
    packet: Vec<u8>,
    /// When the packet shows, while it is not decoded.
    unread: Option<Duration>,
    /// The frame a seek went to.
    found: Option<(Duration, Frame)>,
    /// Why the last packet did not decode, until one does.
    error: Option<AureaError>,
}

impl Webm {
    pub(super) fn new(input: Input) -> AureaResult<Self> {
        Ok(Self {
            reader: Reader::new(input, Track::Video).map_err(video_error)?,
            decoder: Decoder::new(MAX_PIXELS),
            packet: Vec::new(),
            unread: None,
            found: None,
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

    /// Decodes the waiting packet. A damaged one is skipped, and decoding recovers at the next key frame.
    fn decode(&mut self) -> Option<Frame> {
        self.unread = None;
        match self.decoder.decode(&self.packet) {
            Ok(frame) => {
                self.error = None;
                frame
            }
            Err(error) => {
                self.error = Some(decode_error(error));
                None
            }
        }
    }

    fn next(&mut self) -> AureaResult<Option<(Duration, Frame)>> {
        if let Some(found) = self.found.take() {
            return Ok(Some(found));
        }
        while let Some(time) = self.load()? {
            if let Some(frame) = self.decode() {
                return Ok(Some((time, frame)));
            }
        }
        self.error.take().map_or(Ok(None), Err)
    }

    /// Goes to the frame shown at `time`.
    fn go(&mut self, time: Duration) -> AureaResult<()> {
        self.reader.seek(time).map_err(video_error)?;
        self.unread = None;
        self.found = None;
        while let Some(at) = self.load()? {
            if at > time && self.found.is_some() {
                break;
            }
            if let Some(frame) = self.decode() {
                self.found = Some((at, frame));
            }
        }
        Ok(())
    }
}

impl VideoSource for Webm {
    fn next_frame(&mut self) -> AureaResult<Option<VideoFrame>> {
        let Some((time, frame)) = self.next()? else {
            return Ok(None);
        };
        Ok(Some(VideoFrame::new(time, YuvImage::from(frame))))
    }

    fn seek(&mut self, time: Duration) -> AureaResult<()> {
        self.go(time)
    }

    fn duration(&self) -> Option<Duration> {
        self.reader.duration()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::Image;
    use crate::ui::widget::video::VideoPicture;

    const CLIP: &[u8] = include_bytes!("../../../../aurea-video/tests/clip.webm");

    fn rgba(frame: &VideoFrame) -> AureaResult<Image> {
        match &frame.picture {
            VideoPicture::Rgba(image) => Ok(image.clone()),
            VideoPicture::Yuv(image) => image.image(),
        }
    }

    #[test]
    fn a_seek_gives_the_frame_that_playing_there_shows() -> AureaResult<()> {
        let mut played = Webm::new(Input::Bytes(CLIP.into()))?;
        let mut frames = Vec::new();
        while let Some(frame) = played.next_frame()? {
            frames.push((frame.time, rgba(&frame)?));
        }
        let mut sought = Webm::new(Input::Bytes(CLIP.into()))?;
        for ms in [1400, 0, 500, 733, 9000] {
            let time = Duration::from_millis(ms);
            sought.seek(time)?;
            let at = frames.partition_point(|(at, _)| *at <= time);
            // the frame shown then, and the one after it
            for (time, pixels) in frames.iter().skip(at - 1).take(2) {
                let frame = sought.next_frame()?.expect("a frame");
                assert_eq!(frame.time, *time);
                assert!(rgba(&frame)?.data[..] == pixels.data[..], "at {ms} ms");
            }
        }
        Ok(())
    }
}
