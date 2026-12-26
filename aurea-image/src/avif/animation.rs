//! Animated AVIF: a track of pictures that build on those before, and one with their alpha.

use super::boxes::Reader as Boxes;
use super::items::Property;
use super::track::{Sample, Track, Tracks};
use super::{add_alpha, place};
use crate::{Error, Frame, Image, Limits};
use alloc::vec::{IntoIter, Vec};
use aurea_video::av1::{Color, Decoder, Still};

/// The tracks of a file, `None` when it has only an image.
pub(crate) fn tracks(bytes: &[u8]) -> Result<Option<Boxes<'_>>, Error> {
    let mut boxes = Boxes(bytes);
    while let Some((kind, content)) = boxes.next_box()? {
        if kind == b"moov" {
            return Ok(Some(content));
        }
    }
    Ok(None)
}

/// Decodes the pictures one after another.
pub(crate) struct Reader<'a> {
    file: &'a [u8],
    limits: Limits,
    color: Pictures,
    alpha: Option<Pictures>,
    /// Whether the colours are times the alpha.
    scaled: bool,
    /// What is done to each picture.
    properties: Vec<Property<'a>>,
    loop_count: Option<u16>,
    /// How long the last picture is shown.
    delay_ms: u32,
}

/// The pictures of a track.
struct Pictures {
    decoder: Decoder,
    samples: IntoIter<Sample>,
    color: Option<Color>,
}

impl Pictures {
    fn new(track: &Track<'_>, limits: &Limits) -> Result<Self, Error> {
        let mut decoder = Decoder::new(limits.max_pixels);
        decoder.decode(track.header)?;
        // one more, so that too many are seen
        let most = limits.max_frames.saturating_add(1);
        Ok(Self {
            decoder,
            samples: track.samples(most)?.into_iter(),
            color: track.properties.iter().find_map(|own| match own {
                Property::Color(color) => Some(*color),
                _ => None,
            }),
        })
    }

    /// The next picture, and how long it is shown.
    fn next(&mut self, file: &[u8]) -> Result<Option<(Still, u32)>, Error> {
        let Some(sample) = self.samples.next() else {
            return Ok(None);
        };
        let still = self.decoder.decode(sample.data(file)?)?;
        let still = still.ok_or(Error::Damaged)?;
        let still = match self.color {
            Some(color) => still.with_color(color),
            None => still,
        };
        Ok(Some((still, sample.delay_ms)))
    }
}

impl<'a> Reader<'a> {
    pub(crate) fn new(file: &'a [u8], limits: &Limits) -> Result<Self, Error> {
        let moov = tracks(file)?.ok_or(Error::Unsupported)?;
        let tracks = Tracks::read(moov)?;
        let alpha = tracks.alpha.as_ref();
        Ok(Self {
            file,
            limits: *limits,
            color: Pictures::new(&tracks.color, limits)?,
            alpha: alpha.map(|own| Pictures::new(own, limits)).transpose()?,
            scaled: tracks.is_scaled(),
            loop_count: tracks.color.loop_count(),
            delay_ms: 0,
            properties: tracks.color.properties,
        })
    }

    pub(crate) fn loop_count(&self) -> Option<u16> {
        self.loop_count
    }

    pub(crate) fn next_frame(&mut self) -> Result<Option<Frame>, Error> {
        let mut pixels = Vec::new();
        let Some((width, height)) = self.read(&mut pixels)? else {
            return Ok(None);
        };
        let image = Image::new((width, height), pixels);
        Ok(Some(Frame::new(image, self.delay_ms)))
    }

    /// Puts the next picture in `pixels`, and gives its size.
    pub(super) fn read(&mut self, pixels: &mut Vec<u8>) -> Result<Option<(u32, u32)>, Error> {
        let Some((still, delay_ms)) = self.color.next(self.file)? else {
            return Ok(None);
        };
        let size = still.size();
        self.limits.rgba_len(size.0, size.1)?;
        still.to_rgba(pixels)?;
        if let Some(alpha) = &mut self.alpha {
            let (alpha, _) = alpha.next(self.file)?.ok_or(Error::Damaged)?;
            add_alpha(pixels, &still, &alpha, self.scaled)?;
        }
        let size = place::apply_all(&self.properties, pixels, size)?;
        self.delay_ms = delay_ms;
        Ok(Some(size))
    }
}
