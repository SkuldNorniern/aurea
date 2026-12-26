//! The frames of an animated file, decoded one at a time.

use crate::{Error, Format, Frame, Limits, avif, decode, gif, png, sniff, webp};
use alloc::boxed::Box;
use core::fmt::{Debug, Formatter, Result as FmtResult};
use core::mem::replace;

enum Reader<'a> {
    Gif(gif::Reader<'a>),
    Png(png::Reader<'a>),
    WebP(webp::Reader<'a>),
    Avif(Box<avif::Reader<'a>>),
    Still(&'a [u8]),
    Done,
}

/// Decodes a GIF, APNG, animated WebP or AVIF a frame at a time, in display order. Each [`Frame`] is the
/// whole canvas. A still image is one frame with a delay of zero.
///
/// It ends after the last frame or the first error, so a file cut short still gives the frames
/// before the cut. [`Limits::max_total_bytes`] is not applied, since the frames are the caller's.
///
/// ```
/// use aurea_image::{Frames, Limits};
///
/// // A 1x1 GIF with one frame and no loop extension.
/// const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\xff\xff\x00\x00\x00\
///     !\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
///
/// # fn main() -> Result<(), aurea_image::Error> {
/// for frame in Frames::new(GIF, &Limits::default())? {
///     let frame = frame?;
///     println!("{} ms", frame.delay_ms);
/// }
/// # Ok(())
/// # }
/// ```
#[must_use = "nothing is decoded until a frame is asked for"]
pub struct Frames<'a> {
    reader: Reader<'a>,
    limits: Limits,
    count: usize,
    loop_count: Option<u16>,
}

impl Debug for Frames<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Frames")
            .field("count", &self.count)
            .field("loop_count", &self.loop_count)
            .finish_non_exhaustive()
    }
}

impl<'a> Frames<'a> {
    /// Starts reading `bytes`.
    pub fn new(bytes: &'a [u8], limits: &Limits) -> Result<Self, Error> {
        if bytes.len() > limits.max_bytes {
            return Err(Error::TooLarge);
        }
        let reader = match sniff(bytes).ok_or(Error::NotAnImage)? {
            Format::Gif => Reader::Gif(gif::Reader::new(bytes, limits)?),
            Format::Png => Reader::Png(png::Reader::new(bytes, limits)),
            Format::WebP if webp::is_animated(bytes) => {
                Reader::WebP(webp::Reader::new(bytes, limits)?)
            }
            Format::Avif if avif::is_animated(bytes) => {
                Reader::Avif(Box::new(avif::Reader::new(bytes, limits)?))
            }
            _ => Reader::Still(bytes),
        };
        Ok(Self {
            reader,
            limits: *limits,
            count: 0,
            loop_count: None,
        })
    }

    /// [`Animation::loop_count`](crate::Animation::loop_count) as read so far, certain once the
    /// frames ended.
    #[must_use]
    pub fn loop_count(&self) -> Option<u16> {
        self.loop_count
    }

    fn read(&mut self) -> Result<Option<Frame>, Error> {
        let frame = match &mut self.reader {
            Reader::Gif(gif) => gif.next_frame()?,
            Reader::Png(png) => png.next_frame()?,
            Reader::WebP(webp) => webp.next_frame()?,
            Reader::Avif(avif) => avif.next_frame()?,
            Reader::Still(bytes) => {
                let image = decode(bytes, &self.limits)?;
                self.reader = Reader::Done;
                Some(Frame { image, delay_ms: 0 })
            }
            Reader::Done => None,
        };
        self.loop_count = match &self.reader {
            Reader::Gif(gif) => gif.loop_count,
            Reader::Png(png) => png.loop_count(),
            Reader::WebP(webp) => webp.loop_count(),
            Reader::Avif(avif) => avif.loop_count(),
            Reader::Still(_) | Reader::Done => self.loop_count,
        };
        if frame.is_some() {
            if self.count == self.limits.max_frames {
                return Err(Error::TooManyFrames);
            }
            self.count += 1;
        }
        Ok(frame)
    }
}

impl Iterator for Frames<'_> {
    type Item = Result<Frame, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let next = self.read().transpose();
        if !matches!(next, Some(Ok(_))) {
            drop(replace(&mut self.reader, Reader::Done));
        }
        next
    }
}
