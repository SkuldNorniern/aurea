//! AV1: single pictures, as AVIF files have them. Frames predicted from others are not read.
// samples, coefficients and places all fit what they are turned into
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_lossless
)]

mod bits;
mod block;
mod cdf;
mod copy;
mod crew;
mod deblock;
mod directional;
mod frame;
mod grain;
mod header;
mod lane;
mod mode;
mod obu;
mod palette;
mod picture;
mod predict;
mod quantize;
mod residual;
mod restore;
mod rgba;
mod sequence;
mod sizes;
mod superres;
mod symbols;
// rows as the specification lays them out
#[rustfmt::skip]
mod tables;
mod tile;
mod transform;
mod window;

use alloc::sync::Arc;
use alloc::vec::Vec;

use self::bits::Bits;
use self::frame::{Frame, Settings};
use self::header::{FrameHeader, Header, SLOTS};
use self::obu::{Kind, Units};
use self::picture::Plane;
use self::sequence::Sequence;
use self::tile::Tile;
use crate::Error;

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
    planes: Vec<Plane>,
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

    /// The rows of luma, Cb or Cr. None when there is no such plane.
    pub fn rows(&self, plane: usize) -> impl Iterator<Item = &[u16]> {
        let (width, height) = self.plane_size(plane);
        let plane = self.planes.get(plane).into_iter();
        let rows = plane.flat_map(|plane| plane.samples.chunks(plane.stride));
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
            planes: Vec::new(),
            ..*first
        };
        for plane in 0..first.layout.planes() {
            let (width, height) = joined.plane_size(plane);
            let mut out = Plane::new(width, height)?;
            let (part_width, part_height) = first.plane_size(plane);
            for (at, part) in parts.iter().enumerate() {
                let (left, top) = (at % columns * part_width, at / columns * part_height);
                let len = part_width.min(width.saturating_sub(left));
                for (row, from) in (top..height).zip(part.rows(plane)) {
                    out.row_mut(left.min(width), row, len)
                        .copy_from_slice(&from[..len]);
                }
            }
            joined.planes.push(out);
        }
        Ok(joined)
    }

    /// Converts the picture to RGBA8, opaque, replacing what `pixels` holds and reusing its
    /// allocation when it is large enough. [`Error::Unsupported`] when [`Color::matrix`] is not
    /// one this crate reads.
    ///
    /// Only the matrix and range of [`color`](Self::color) are applied, not its primaries nor its
    /// transfer.
    pub fn to_rgba(&self, pixels: &mut Vec<u8>) -> Result<(), Error> {
        rgba::convert(self, pixels)
    }

    /// Samples across and down of a plane.
    fn plane_size(&self, plane: usize) -> (usize, usize) {
        let (across, down) = if plane == 0 {
            (0, 0)
        } else {
            self.layout.shifts()
        };
        let width = self.width.div_ceil(1 << across) as usize;
        (width, self.height.div_ceil(1 << down) as usize)
    }
}

/// Decodes the picture in `data`. Where it comes in layers this is the last of those that do not
/// build on another. One of more than `max_pixels` is [`Error::TooLarge`].
pub fn decode_still(data: &[u8], max_pixels: u64) -> Result<Still, Error> {
    decode(data, max_pixels, usize::MAX)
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
        decode(data.as_ref(), max_pixels, most).map(|still| (at, still))
    })?;
    stills.sort_unstable_by_key(|&(at, _)| at);
    Ok(stills.into_iter().map(|(_, still)| still).collect())
}

/// [`decode_still`] on no more than `threads`.
fn decode(data: &[u8], max_pixels: u64, threads: usize) -> Result<Still, Error> {
    let mut decoder = Decoder {
        max_pixels,
        threads,
        sequence: None,
        kept: [const { None }; SLOTS],
        open: None,
        shown: None,
    };
    let mut units = Units(data);
    while let Some(unit) = units.next()? {
        let sequence = decoder.sequence.as_ref();
        let layers = sequence.map_or(0, Sequence::layers);
        if unit.layer.is_some_and(|layer| !layer.is_in(layers)) {
            continue;
        }
        match unit.kind {
            Kind::Sequence => decoder.sequence = Some(Sequence::read(unit.content)?),
            Kind::FrameHeader | Kind::Frame => {
                let len = decoder.start(unit.content, unit.layer.unwrap_or_default())?;
                if unit.kind == Kind::Frame {
                    decoder.read_tiles(&unit.content[len..])?;
                }
            }
            Kind::TileGroup => decoder.read_tiles(unit.content)?,
            Kind::Other => {}
        }
    }
    decoder.shown.ok_or(if decoder.open.is_some() {
        Error::Damaged
    } else {
        Error::Unsupported
    })
}

struct Decoder {
    max_pixels: u64,
    threads: usize,
    sequence: Option<Sequence>,
    kept: [Option<Arc<Reference>>; SLOTS],
    open: Option<Open>,
    shown: Option<Still>,
}

/// A frame kept for others.
struct Reference {
    header: FrameHeader,
}

/// A frame whose tiles are still coming.
struct Open {
    settings: Settings,
    frame: Frame,
    next: usize,
}

impl Decoder {
    /// Reads a frame's header, how many bytes it takes.
    fn start(&mut self, data: &[u8], layer: obu::Layer) -> Result<usize, Error> {
        if self.open.is_some() {
            // the same header again
            return Ok(0);
        }
        let sequence = self.sequence.as_ref().ok_or(Error::Damaged)?;
        let mut bits = Bits::new(data);
        let known = self.kept.each_ref();
        let known = known.map(|kept| kept.as_ref().map(|kept| &kept.header));
        let Header::Frame(header) = header::read(&mut bits, sequence, layer, &known)? else {
            return Ok(data.len());
        };
        if !header.is_intra() {
            return Ok(data.len());
        }
        let size = header.size;
        if u64::from(size.width) * u64::from(size.height) > self.max_pixels {
            return Err(Error::TooLarge);
        }
        let settings = Settings::new(sequence.clone(), *header, self.threads);
        let frame = Frame::new(&settings)?;
        self.open = Some(Open {
            settings,
            frame,
            next: 0,
        });
        Ok(bits.bytes())
    }

    fn read_tiles(&mut self, data: &[u8]) -> Result<(), Error> {
        let Some(open) = &mut self.open else {
            // of a frame that is not read
            return Ok(());
        };
        open.read_tiles(data)?;
        if open.next == open.settings.header.tiles.count() {
            let Some((still, header)) = self.open.take().map(Open::finish).transpose()? else {
                return Ok(());
            };
            if header.shown {
                self.shown = Some(still);
            }
            let refresh = header.refresh;
            let reference = Arc::new(Reference { header });
            for (at, slot) in self.kept.iter_mut().enumerate() {
                if refresh >> at & 1 == 1 {
                    *slot = Some(Arc::clone(&reference));
                }
            }
        }
        Ok(())
    }
}

impl Open {
    fn read_tiles(&mut self, data: &[u8]) -> Result<(), Error> {
        let tiles = &self.settings.header.tiles;
        let mut bits = Bits::new(data);
        let (mut first, mut last) = (0, tiles.count() - 1);
        if last > 0 && bits.flag()? {
            first = bits.bits(tiles.bits())? as usize;
            last = bits.bits(tiles.bits())? as usize;
        }
        if first != self.next || last < first || last >= tiles.count() {
            return Err(Error::Damaged);
        }
        let mut data = data.get(bits.bytes()..).ok_or(Error::Damaged)?;
        let columns = tiles.columns.count();
        let shares = self.frame.split(&self.settings);
        let mut jobs = Vec::with_capacity(last - first + 1);
        for (at, share) in shares.into_iter().enumerate().take(last + 1).skip(first) {
            let mut tile = data;
            if at < last {
                let (size, rest) = data
                    .split_at_checked(tiles.size_bytes)
                    .ok_or(Error::Damaged)?;
                let size = size.iter().rev();
                let size = size.fold(0, |size, &byte| size << 8 | usize::from(byte)) + 1;
                (tile, data) = rest.split_at_checked(size).ok_or(Error::Damaged)?;
            }
            jobs.push(((at % columns, at / columns), share, tile));
        }
        let settings = &self.settings;
        let restored = crew::each(jobs, settings.threads, |(place, share, tile)| {
            Tile::new(settings, share, place, tile)?.decode()
        })?;
        for (plane, (column, row), unit) in restored.into_iter().flatten() {
            *self.frame.units[plane].at_mut(column, row) = unit;
        }
        self.next = last + 1;
        Ok(())
    }

    /// Filters the frame.
    fn finish(self) -> Result<(Still, FrameHeader), Error> {
        let Self {
            settings,
            mut frame,
            ..
        } = self;
        let header = &settings.header;
        deblock::deblock(&settings, &mut frame)?;
        if header.restoration.is_some() {
            let mut before = frame.planes.clone();
            directional::filter(&settings, &mut frame)?;
            superres::widen(&settings, &mut before)?;
            superres::widen(&settings, &mut frame.planes)?;
            restore::restore(&settings, &before, &mut frame)?;
        } else {
            directional::filter(&settings, &mut frame)?;
            superres::widen(&settings, &mut frame.planes)?;
        }
        grain::add(&settings, &mut frame.planes)?;
        let size = settings.header.size;
        let still = Still {
            width: size.width,
            height: size.height,
            depth: settings.sequence.depth,
            layout: settings.sequence.layout,
            color: settings.sequence.color,
            planes: frame.planes,
        };
        Ok((still, settings.header))
    }
}
