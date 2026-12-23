//! WebM files as a [`VideoSource`].

use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use aurea_video::vp8::Decoder;
use aurea_video::webm::{Reader, Source};
use aurea_video::{Error, Frame};

use super::{VideoFrame, VideoSource};
use crate::image::{file_error, limit_error};
use crate::render::YuvImage;
use crate::{AureaError, AureaResult};

/// The largest picture decoded, twice an 8K one.
const MAX_PIXELS: u64 = 1 << 26;

enum Input {
    File(File),
    Bytes(Arc<[u8]>),
}

impl Source for Input {
    fn read_at(&mut self, at: u64, out: &mut [u8]) -> Result<usize, Error> {
        let file = match self {
            Self::Bytes(bytes) => return bytes.read_at(at, out),
            Self::File(file) => file,
        };
        file.seek(SeekFrom::Start(at)).map_err(|_| Error::Damaged)?;
        let mut len = 0;
        while len < out.len() {
            match file.read(&mut out[len..]) {
                Ok(0) => break,
                Ok(read) => len += read,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => return Err(Error::Damaged),
            }
        }
        Ok(len)
    }
}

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
    error: Option<Error>,
}

impl Webm {
    pub(super) fn open(path: &Path) -> AureaResult<Self> {
        let file = File::open(path).map_err(|error| file_error(path, &error))?;
        Self::new(Input::File(file))
    }

    pub(super) fn from_bytes(bytes: Arc<[u8]>) -> AureaResult<Self> {
        Self::new(Input::Bytes(bytes))
    }

    fn new(input: Input) -> AureaResult<Self> {
        Ok(Self {
            reader: Reader::new(input).map_err(video_error)?,
            decoder: Decoder::new(MAX_PIXELS),
            packet: Vec::new(),
            unread: None,
            found: None,
            error: None,
        })
    }

    /// Reads the next packet, unless one is waiting, and gives when it shows.
    fn load(&mut self) -> Result<Option<Duration>, Error> {
        if self.unread.is_none() {
            self.unread = self.reader.next_packet(&mut self.packet)?;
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
                self.error = Some(error);
                None
            }
        }
    }

    fn next(&mut self) -> Result<Option<(Duration, Frame)>, Error> {
        if let Some(found) = self.found.take() {
            return Ok(Some(found));
        }
        while let Some(time) = self.load()? {
            if let Some(frame) = self.decode() {
                return Ok(Some((time, frame)));
            }
        }
        self.error.map_or(Ok(None), Err)
    }

    /// Goes to the frame shown at `time`.
    fn go(&mut self, time: Duration) -> Result<(), Error> {
        self.reader.seek(time)?;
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
        let Some((time, frame)) = self.next().map_err(video_error)? else {
            return Ok(None);
        };
        Ok(Some(VideoFrame::new(time, YuvImage::from(frame))))
    }

    fn seek(&mut self, time: Duration) -> AureaResult<()> {
        self.go(time).map_err(video_error)
    }

    fn duration(&self) -> Option<Duration> {
        self.reader.duration()
    }
}

fn video_error(error: Error) -> AureaError {
    match error {
        Error::TooLarge => limit_error(),
        Error::Unsupported => AureaError::unsupported("video_codec"),
        _ => AureaError::ElementOperationFailed,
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
        let mut played = Webm::from_bytes(CLIP.into())?;
        let mut frames = Vec::new();
        while let Some(frame) = played.next_frame()? {
            frames.push((frame.time, rgba(&frame)?));
        }
        let mut sought = Webm::from_bytes(CLIP.into())?;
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
