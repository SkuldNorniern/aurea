//! One decoder for all formats.

use alloc::boxed::Box;
#[cfg(feature = "zengpu")]
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt::{Debug, Formatter, Result as FmtResult};

#[cfg(feature = "zengpu")]
use zengpu::hal::VideoCodec;

#[cfg(feature = "zengpu")]
use crate::gpu;
use crate::{Error, Frame, YuvTransfer, av1, h264, h265, vp8, vp9};

/// A decoded picture, where it was decoded.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Picture {
    /// In memory.
    Frame(Frame),
    /// In textures of the GPU.
    #[cfg(feature = "zengpu")]
    Gpu(gpu::Picture),
}

/// The format of a stream, with what a decoder is told apart from its packets.
enum Format {
    Vp8,
    Vp9,
    Av1 { header: Vec<u8> },
    H264 { sets: Vec<Vec<u8>> },
    H265 { sets: Vec<Vec<u8>> },
}

enum Software {
    Vp8(vp8::Decoder),
    Vp9(vp9::Decoder),
    Av1(Box<av1::Decoder>),
    H264(Box<h264::Decoder>),
    H265(Box<h265::Decoder>),
}

/// Who decodes the stream.
enum Way {
    /// Told by the next packet.
    Open,
    Software(Software),
    #[cfg(feature = "zengpu")]
    Gpu(gpu::Decoder),
}

/// Decodes a stream a packet at a time, in the order they are stored: on a GPU when it is given one
/// that does, and in software otherwise.
///
/// Pictures come in that order too, one for each packet that shows one.
///
/// ```
/// use aurea_video::{Decoder, Picture};
///
/// # fn main() -> Result<(), aurea_video::Error> {
/// let mut decoder = Decoder::vp9(1920 * 1080);
/// # let packets: [&[u8]; 0] = [];
/// for packet in packets {
///     if let Some(Picture::Frame(frame)) = decoder.decode(&[packet])? {
///         println!("{}x{}", frame.width(), frame.height());
///     }
/// }
/// # Ok(())
/// # }
/// ```
pub struct Decoder {
    format: Format,
    max_pixels: u64,
    /// Where the stream does not tell.
    transfer: Option<YuvTransfer>,
    #[cfg(feature = "zengpu")]
    context: Option<Arc<dyn gpu::Context>>,
    way: Way,
}

impl Decoder {
    /// For VP8. Pictures decoded in software have `max_pixels` at most, here and in the others.
    pub fn vp8(max_pixels: u64) -> Self {
        Self::new(Format::Vp8, max_pixels)
    }

    /// For VP9.
    pub fn vp9(max_pixels: u64) -> Self {
        Self::new(Format::Vp9, max_pixels)
    }

    /// For AV1. `header` has the units that MP4 and WebM files keep apart from the packets. It may
    /// be empty.
    pub fn av1(max_pixels: u64, header: &[u8]) -> Self {
        let header = header.to_vec();
        Self::new(Format::Av1 { header }, max_pixels)
    }

    /// For H.264 with the parameter sets `sets`, as NAL units without start codes.
    pub fn h264(max_pixels: u64, sets: &[&[u8]]) -> Self {
        let sets = sets.iter().map(|set| set.to_vec()).collect();
        Self::new(Format::H264 { sets }, max_pixels)
    }

    /// For H.265 with the parameter sets `sets`, as for [`h264`](Self::h264).
    pub fn h265(max_pixels: u64, sets: &[&[u8]]) -> Self {
        let sets = sets.iter().map(|set| set.to_vec()).collect();
        Self::new(Format::H265 { sets }, max_pixels)
    }

    const fn new(format: Format, max_pixels: u64) -> Self {
        Self {
            format,
            max_pixels,
            transfer: None,
            #[cfg(feature = "zengpu")]
            context: None,
            way: Way::Open,
        }
    }

    /// Takes the light of video that does not tell it as following `transfer`, which its file may
    /// have. For a new decoder.
    #[must_use]
    pub fn transfer(mut self, transfer: YuvTransfer) -> Self {
        self.transfer = Some(transfer);
        self
    }

    /// Decodes on `context` what its GPU can. For a new decoder.
    #[cfg(feature = "zengpu")]
    #[must_use]
    pub fn on_gpu(mut self, context: Arc<dyn gpu::Context>) -> Self {
        self.context = Some(context);
        self
    }

    /// Decodes a packet: the NAL units of one picture for H.264 and H.265, or one packet of the others.
    ///
    /// After [`Error::Damaged`] decoding recovers at the next key frame. After
    /// [`Error::DeviceLost`] it goes on with [`renew`](Self::renew).
    pub fn decode(&mut self, units: &[&[u8]]) -> Result<Option<Picture>, Error> {
        if matches!(self.way, Way::Open) {
            self.way = self.open(units)?;
        }
        #[cfg(feature = "zengpu")]
        if let Way::Gpu(decoder) = &mut self.way {
            match decoder.decode(units) {
                // the stream went on as something it does not decode
                Err(Error::Unsupported) => self.way = Way::Software(self.software()?),
                decoded => return decoded.map(Picture::Gpu).map(Some),
            }
        }
        let Way::Software(decoder) = &mut self.way else {
            return Ok(None);
        };
        let frame = decoder.decode(units)?;
        Ok(frame.map(|frame| Picture::Frame(self.told(frame))))
    }

    /// Forgets the pictures decoded so far, for a jump to a key frame.
    pub fn reset(&mut self) -> Result<(), Error> {
        match &mut self.way {
            #[cfg(feature = "zengpu")]
            Way::Gpu(decoder) => decoder.reset(),
            Way::Software(Software::H264(decoder)) => {
                decoder.reset();
                Ok(())
            }
            Way::Software(Software::H265(decoder)) => {
                decoder.reset();
                Ok(())
            }
            // they start anew with a key frame
            Way::Open | Way::Software(_) => Ok(()),
        }
    }

    /// The GPU it was given, or the one that took its place.
    #[cfg(feature = "zengpu")]
    pub fn context(&self) -> Option<&Arc<dyn gpu::Context>> {
        self.context.as_ref()
    }

    /// Whether the GPU decodes the stream.
    #[cfg(feature = "zengpu")]
    pub fn is_on_gpu(&self) -> bool {
        matches!(self.way, Way::Gpu(_))
    }

    /// Whether it decoded on a GPU that is lost.
    pub fn is_lost(&self) -> bool {
        #[cfg(feature = "zengpu")]
        if self.is_on_gpu() {
            return self.context.as_ref().is_some_and(|it| it.is_lost());
        }
        false
    }

    /// Goes on with the next GPU when this one [is lost](Self::is_lost), from the next key frame.
    /// Whether it was.
    pub fn renew(&mut self) -> Result<bool, Error> {
        let is_lost = self.is_lost();
        #[cfg(feature = "zengpu")]
        if is_lost && let Some(context) = &self.context {
            self.context = Some(context.replacement()?);
            self.way = Way::Open;
        }
        Ok(is_lost)
    }

    #[cfg(not(feature = "zengpu"))]
    fn open(&self, _: &[&[u8]]) -> Result<Way, Error> {
        self.software().map(Way::Software)
    }

    #[cfg(feature = "zengpu")]
    fn open(&mut self, units: &[&[u8]]) -> Result<Way, Error> {
        match self.open_on_gpu(units) {
            Err(Error::DeviceLost) => Err(Error::DeviceLost),
            Err(_) => self.software().map(Way::Software),
            Ok(decoder) => Ok(Way::Gpu(decoder)),
        }
    }

    #[cfg(feature = "zengpu")]
    fn open_on_gpu(&mut self, units: &[&[u8]]) -> Result<gpu::Decoder, Error> {
        let context = self.context.as_mut().ok_or(Error::Unsupported)?;
        if context.is_lost() {
            *context = context.replacement()?;
        }
        let mut parts: Vec<&[u8]> = Vec::new();
        let codec = match &self.format {
            Format::Vp8 | Format::H265 { .. } => return Err(Error::Unsupported),
            Format::Vp9 => VideoCodec::Vp9,
            Format::Av1 { header } => {
                parts.push(header);
                VideoCodec::Av1
            }
            Format::H264 { sets } => {
                parts.extend(sets.iter().map(Vec::as_slice));
                VideoCodec::H264
            }
        };
        if codec != VideoCodec::H264 {
            parts.extend(units);
        }
        gpu::Decoder::new(context, codec, &parts, self.transfer.unwrap_or_default())
    }

    fn software(&self) -> Result<Software, Error> {
        Ok(match &self.format {
            Format::Vp8 => Software::Vp8(vp8::Decoder::new(self.max_pixels)),
            Format::Vp9 => Software::Vp9(vp9::Decoder::new(self.max_pixels)),
            Format::Av1 { header } => {
                let mut decoder = av1::Decoder::new(self.max_pixels);
                decoder.decode(header)?;
                Software::Av1(Box::new(decoder))
            }
            Format::H264 { sets } => {
                let sets: Vec<&[u8]> = sets.iter().map(Vec::as_slice).collect();
                let mut decoder = h264::Decoder::new(self.max_pixels);
                decoder.decode(&sets)?;
                Software::H264(Box::new(decoder))
            }
            Format::H265 { sets } => {
                let sets: Vec<&[u8]> = sets.iter().map(Vec::as_slice).collect();
                let mut decoder = h265::Decoder::new(self.max_pixels);
                decoder.decode(&sets)?;
                Software::H265(Box::new(decoder))
            }
        })
    }

    /// With what the file tells, where the stream does not.
    fn told(&self, frame: Frame) -> Frame {
        let colors = frame.colors();
        match (&self.format, self.transfer) {
            (Format::Av1 { .. }, _) | (_, None) => frame,
            // what the stream tells comes first
            (Format::H264 { .. } | Format::H265 { .. }, _)
                if colors.transfer != YuvTransfer::Sdr =>
            {
                frame
            }
            (_, Some(transfer)) => frame.with_colors(colors.transfer(transfer)),
        }
    }
}

impl Debug for Decoder {
    fn fmt(&self, f: &mut Formatter<'_>) -> FmtResult {
        f.debug_struct("Decoder")
            .field("max_pixels", &self.max_pixels)
            .field("transfer", &self.transfer)
            .finish_non_exhaustive()
    }
}

impl Software {
    /// The last picture that is shown.
    fn decode(&mut self, units: &[&[u8]]) -> Result<Option<Frame>, Error> {
        let mut shown = None;
        for unit in units {
            let frame = match self {
                // they take all units of a picture at once
                Self::H264(decoder) => return decoder.decode(units),
                Self::H265(decoder) => return decoder.decode(units),
                Self::Vp8(decoder) => decoder.decode(unit)?,
                Self::Vp9(decoder) => decoder.decode(unit)?,
                Self::Av1(decoder) => {
                    let still = decoder.decode(unit)?;
                    still.map(|still| still.to_frame()).transpose()?
                }
            };
            shown = frame.or(shown);
        }
        Ok(shown)
    }
}
