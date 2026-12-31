//! AV1: streams, and single pictures as AVIF files have them.
// samples, coefficients and places all fit what they are turned into
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

mod block;
mod canvas;
mod cdf;
mod cells;
mod copy;
mod deblock;
mod decoder;
mod directional;
mod frame;
mod grain;
mod header;
mod inter;
mod mode;
mod obu;
mod paint;
mod palette;
mod planes;
mod predict;
mod quantize;
mod queue;
mod reference;
mod residual;
mod restore;
mod rgba;
mod sequence;
mod sizes;
mod superres;
pub(crate) mod symbols;
// rows as the specification lays them out
#[rustfmt::skip]
mod tables;
mod tile;
mod tone;
mod transform;
mod yuv;

use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::Error;
use crate::common::crew;
use crate::common::picture::Plane;
use planes::{Planes, Stored};

pub use decoder::Decoder;

/// How the chroma of a picture is stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Layout {
    /// None, only luma.
    Mono,
    /// A sample for each two by two of luma.
    #[default]
    Yuv420,
    /// A sample for each two across.
    Yuv422,
    /// As many as luma has.
    Yuv444,
}

impl Layout {
    /// Planes of a picture.
    #[must_use]
    pub const fn planes(self) -> usize {
        match self {
            Self::Mono => 1,
            _ => 3,
        }
    }

    /// How many luma samples a chroma sample covers, across and down, as powers of two.
    const fn shifts(self) -> (u8, u8) {
        match self {
            Self::Yuv444 => (0, 0),
            Self::Yuv422 => (1, 0),
            Self::Mono | Self::Yuv420 => (1, 1),
        }
    }

    /// Samples across and down that a plane has of a picture.
    fn plane_size(self, plane: usize, (width, height): (u32, u32)) -> (usize, usize) {
        let (across, down) = if plane == 0 { (0, 0) } else { self.shifts() };
        let width = width.div_ceil(1 << across) as usize;
        (width, height.div_ceil(1 << down) as usize)
    }
}

/// What the samples stand for, in the code points of ITU-T H.273.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Color {
    /// The colours of full red, green and blue.
    pub primaries: u8,
    /// How light follows the samples.
    pub transfer: u8,
    /// How YUV follows red, green and blue. 0 for none, the planes are green, blue and red.
    pub matrix: u8,
    /// Whether samples use all of their range.
    pub full_range: bool,
}

impl Default for Color {
    fn default() -> Self {
        const UNSPECIFIED: u8 = 2;
        Self {
            primaries: UNSPECIFIED,
            transfer: UNSPECIFIED,
            matrix: UNSPECIFIED,
            full_range: false,
        }
    }
}

/// A decoded picture.
#[derive(Clone, Debug)]
pub struct Still {
    width: u32,
    height: u32,
    depth: u8,
    layout: Layout,
    color: Color,
    planes: Arc<Planes>,
}

impl Still {
    /// Pixels across and down.
    #[must_use]
    pub const fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Bits of a sample: 8, 10 or 12.
    #[must_use]
    pub const fn depth(&self) -> u8 {
        self.depth
    }

    /// How its chroma is stored.
    #[must_use]
    pub const fn layout(&self) -> Layout {
        self.layout
    }

    /// What its samples stand for.
    #[must_use]
    pub const fn color(&self) -> Color {
        self.color
    }

    /// The picture with its samples taken as `color`.
    #[must_use]
    pub fn with_color(self, color: Color) -> Self {
        Self { color, ..self }
    }

    /// The samples of luma, Cb or Cr, a row after the other. None when there is no such plane.
    pub fn samples(&self, plane: usize) -> impl Iterator<Item = u16> {
        let bytes = self.rows::<u8>(plane).flatten();
        let deep = self.rows::<u16>(plane).flatten();
        bytes.map(|&sample| sample.into()).chain(deep.copied())
    }

    /// The rows of a plane, if they have such samples.
    fn rows<S: Stored>(&self, plane: usize) -> impl Iterator<Item = &[S]> {
        let (width, height) = self.plane_size(plane);
        let plane = S::all(&self.planes).and_then(|planes| planes.get(plane));
        let rows = plane.into_iter();
        let rows = rows.flat_map(|plane| plane.samples.chunks(plane.stride));
        rows.take(height).map(move |row| &row[..width])
    }
}

impl Still {
    /// One picture of `size` from `parts`, rows of `columns` pictures alike in all but what they
    /// show. What reaches over the right and bottom is cut off.
    ///
    /// [`Error::Damaged`] when they are not alike, or do not cover the size.
    pub fn join(parts: &[Self], columns: usize, size: (u32, u32)) -> Result<Self, Error> {
        let first = parts.first().ok_or(Error::Damaged)?;
        let alike = |part: &Self| {
            part.size() == first.size()
                && part.layout == first.layout
                && part.depth == first.depth
                && part.color == first.color
        };
        let covers = |count: usize, part: u32, whole: u32| {
            let part = u64::from(part);
            whole > 0 && (count as u64).saturating_mul(part) >= whole.into()
        };
        // chroma of cells after the first starts on a sample of its own
        let (across, down) = first.layout.shifts();
        let whole =
            first.width.is_multiple_of(1 << across) && first.height.is_multiple_of(1 << down);
        if columns == 0
            || !parts.len().is_multiple_of(columns)
            || !parts.iter().all(alike)
            || !(whole || parts.len() == 1)
            || !covers(columns, first.width, size.0)
            || !covers(parts.len() / columns, first.height, size.1)
        {
            return Err(Error::Damaged);
        }
        let mut joined = Self {
            width: size.0,
            height: size.1,
            planes: Arc::default(),
            ..*first
        };
        joined.planes = Arc::new(match &*first.planes {
            Planes::Bytes(_) => Planes::Bytes(joined.beside(parts, columns)?),
            Planes::Deep(_) => Planes::Deep(joined.beside(parts, columns)?),
        });
        Ok(joined)
    }

    /// The planes of the picture, with the samples of its `parts`.
    fn beside<S: Stored>(&self, parts: &[Self], columns: usize) -> Result<Vec<Plane<S>>, Error> {
        let mut planes = Vec::new();
        for plane in 0..self.layout.planes() {
            let (width, height) = self.plane_size(plane);
            let mut out = Plane::new(width, height)?;
            let (part_width, part_height) = parts[0].plane_size(plane);
            for (at, part) in parts.iter().enumerate() {
                let (left, top) = (at % columns * part_width, at / columns * part_height);
                let len = part_width.min(width.saturating_sub(left));
                for (row, from) in (top..height).zip(part.rows::<S>(plane)) {
                    out.row_mut(left.min(width), row, len)
                        .copy_from_slice(&from[..len]);
                }
            }
            planes.push(out);
        }
        Ok(planes)
    }

    /// Converts the picture to RGBA8, opaque, replacing what `pixels` holds and reusing its
    /// allocation when it is large enough. [`Error::Unsupported`] when [`Color::matrix`] is not
    /// one this crate reads.
    ///
    /// HDR ([`Color::transfer`] 16 and 18) is brought to the light and colours of sRGB. For other
    /// pictures only the matrix and range of [`color`](Self::color) are applied, not its primaries
    /// nor its transfer.
    pub fn to_rgba(&self, pixels: &mut Vec<u8>) -> Result<(), Error> {
        rgba::convert(self, pixels)
    }

    /// [`to_rgba`](Self::to_rgba) into pixels of its size.
    pub(crate) fn write_rgba(&self, pixels: &mut [u8]) -> Result<(), Error> {
        rgba::convert_into(self, pixels)
    }

    /// Samples across and down of a plane.
    fn plane_size(&self, plane: usize) -> (usize, usize) {
        self.layout.plane_size(plane, self.size())
    }
}

/// Which picture of one in layers is decoded, each larger or better than the one before. The
/// default is the last.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Selection {
    /// The operating point, a set of layers the stream names.
    pub point: u8,
    /// The spatial layer. `None` for the last of the point.
    pub layer: Option<u8>,
}

impl Selection {
    /// The picture of a spatial `layer`, or the last, of an operating `point`.
    #[must_use]
    pub const fn new(point: u8, layer: Option<u8>) -> Self {
        Self { point, layer }
    }
}

/// Decodes the picture in `data`, the last one when it comes in layers. One of more than `max_pixels` is [`Error::TooLarge`].
pub fn decode_still(data: &[u8], max_pixels: u64) -> Result<Still, Error> {
    decode_selected(data, Selection::default(), max_pixels)
}

/// [`decode_still`] for another picture than the last of one in layers.
pub fn decode_selected(data: &[u8], selection: Selection, max_pixels: u64) -> Result<Still, Error> {
    Decoder::still(data, selection, max_pixels, usize::MAX)
}

/// [`decode_still`] for pictures that belong together, such as the parts of a larger one. Each may
/// have `max_pixels`. With the feature `threads` several are decoded at the same time.
pub fn decode_stills<T: AsRef<[u8]> + Sync>(
    data: &[T],
    max_pixels: u64,
) -> Result<Vec<Still>, Error> {
    /// Fewest pixels that parts of a large picture usually have.
    const PART: u64 = 1 << 17;
    let threads = crew::threads(data.len() as u64 * PART);
    let most = if threads > 1 { 1 } else { usize::MAX };
    let jobs = data.iter().enumerate().collect();
    let mut stills = crew::each(jobs, threads, |(at, data)| {
        let still = Decoder::still(data.as_ref(), Selection::default(), max_pixels, most);
        still.map(|still| (at, still))
    })?;
    stills.sort_unstable_by_key(|&(at, _)| at);
    Ok(stills.into_iter().map(|(_, still)| still).collect())
}
