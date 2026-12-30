//! The part of a frame's header that is not compressed (6.2 of the specification).

use alloc::boxed::Box;

use crate::Error;
use crate::common::bits::Bits;

const FRAME_MARKER: u8 = 0b10;
const SYNC_CODE: u32 = 0x49_83_42;
/// Colours of a stream without chroma, as red, green and blue.
pub(super) const RGB: u8 = 7;
/// Bits of each segment feature, and whether a sign follows.
const FEATURES: [(u32, bool); 4] = [(8, true), (6, true), (2, false), (0, false)];
/// Most and fewest 64-sample blocks across a tile.
const TILE_BLOCKS: (usize, usize) = (64, 4);
/// The filter that each block tells.
pub(super) const SWITCHABLE: u8 = 4;

/// What samples a stream has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Format {
    pub(super) depth: u8,
    pub(super) space: u8,
    pub(super) full_range: bool,
    /// How many luma samples one of chroma covers, across and down, as powers of two.
    pub(super) shifts: (u8, u8),
}

impl Default for Format {
    fn default() -> Self {
        Self {
            depth: 8,
            space: 1,
            full_range: false,
            shifts: (1, 1),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct LoopFilter {
    pub(super) level: u8,
    pub(super) sharpness: u8,
    pub(super) delta_enabled: bool,
    pub(super) reference_deltas: [i8; 4],
    pub(super) mode_deltas: [i8; 2],
}

/// What a segment changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Feature {
    Quantizer,
    Filter,
    Reference,
    Skip,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Segmentation {
    pub(super) enabled: bool,
    pub(super) update_map: bool,
    pub(super) temporal: bool,
    /// The features hold values, not differences.
    pub(super) absolute: bool,
    pub(super) tree: [u8; 7],
    pub(super) told: [u8; 3],
    features: [[Option<i16>; 4]; 8],
}

impl Segmentation {
    pub(super) fn feature(&self, segment: u8, feature: Feature) -> Option<i32> {
        if !self.enabled {
            return None;
        }
        self.features[usize::from(segment)][feature as usize].map(i32::from)
    }
}

/// What a frame leaves for the next ones, besides its picture.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Carried {
    pub(super) format: Format,
    filter: LoopFilter,
    segmentation: Segmentation,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Quantizer {
    base: u8,
    /// Differences for the first coefficient of luma and chroma, then for the others of chroma.
    deltas: [i8; 3],
}

impl Quantizer {
    /// The steps' index for the first coefficient and the others of a plane.
    pub(super) fn indices(self, segments: &Segmentation, segment: u8, plane: usize) -> [usize; 2] {
        let base = i32::from(self.base);
        let base = match segments.feature(segment, Feature::Quantizer) {
            Some(value) if segments.absolute => value,
            Some(value) => base + value,
            None => base,
        };
        let base = base.clamp(0, 255);
        let [luma, first, other] = self.deltas.map(i32::from);
        let deltas = if plane == 0 {
            [luma, 0]
        } else {
            [first, other]
        };
        deltas.map(|delta| (base + delta).clamp(0, 255) as usize)
    }

    pub(super) fn is_lossless(self) -> bool {
        self.base == 0 && self.deltas == [0; 3]
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Header {
    pub(super) key: bool,
    pub(super) shown: bool,
    pub(super) resilient: bool,
    pub(super) intra_only: bool,
    /// Which chances start anew: 2 for those of `context`, 3 for all.
    pub(super) reset: u8,
    /// Which slots the frame goes to, by bit.
    pub(super) refresh: u8,
    /// The slots it is predicted from.
    pub(super) references: [usize; 3],
    /// Whether each reference, from 1 on, is a later picture.
    pub(super) later: [bool; 4],
    pub(super) size: (u32, u32),
    /// Vectors have eighths of a sample.
    pub(super) precise: bool,
    /// The filter between samples, or [`SWITCHABLE`].
    pub(super) taps: u8,
    pub(super) keep_chances: bool,
    /// Chances do not learn from the frame.
    pub(super) parallel: bool,
    pub(super) context: usize,
    pub(super) format: Format,
    pub(super) filter: LoopFilter,
    pub(super) quantizer: Quantizer,
    pub(super) segments: Segmentation,
    /// Tile columns and rows, as powers of two.
    pub(super) tiles: (u8, u8),
    /// Bytes of this header, and of the compressed one after it.
    pub(super) len: usize,
    pub(super) compressed: usize,
}

pub(super) enum Request {
    /// To show what a slot has.
    Show(usize),
    Decode(Box<Header>),
}

/// Reads the header of `frame`. `sizes` are those of the slots.
pub(super) fn read(
    frame: &[u8],
    carried: &mut Carried,
    sizes: &[Option<(u32, u32)>; 8],
) -> Result<Request, Error> {
    let bits = &mut Bits::new(frame);
    if bits.byte(2)? != FRAME_MARKER {
        return Err(Error::Damaged);
    }
    let profile = u8::from(bits.flag()?) | u8::from(bits.flag()?) << 1;
    if profile == 3 && bits.flag()? {
        return Err(Error::Unsupported);
    }
    if bits.flag()? {
        return Ok(Request::Show(usize::from(bits.byte(3)?)));
    }
    let mut header = Header {
        key: !bits.flag()?,
        shown: bits.flag()?,
        resilient: bits.flag()?,
        ..Header::default()
    };
    if header.key {
        sync(bits)?;
        carried.format = format(bits, profile)?;
        header.refresh = 0xFF;
        header.size = frame_size(bits)?;
        render_size(bits)?;
    } else {
        predicted(bits, &mut header, sizes, (profile, &mut carried.format))?;
    }
    header.format = carried.format;
    header.parallel = true;
    if !header.resilient {
        header.keep_chances = bits.flag()?;
        header.parallel = bits.flag()?;
    }
    header.context = usize::from(bits.byte(2)?);
    if header.is_intra() || header.resilient {
        carried.filter = LoopFilter {
            reference_deltas: [1, 0, -1, -1],
            ..LoopFilter::default()
        };
        carried.segmentation = Segmentation::default();
    }
    loop_filter(bits, &mut carried.filter)?;
    header.filter = carried.filter;
    header.quantizer.base = bits.byte(8)?;
    for delta in &mut header.quantizer.deltas {
        if bits.flag()? {
            *delta = bits.sized(4)? as i8;
        }
    }
    segmentation(bits, &mut carried.segmentation)?;
    header.segments = carried.segmentation;
    header.tiles = tiles(bits, header.size.0)?;
    header.compressed = bits.bits(16)? as usize;
    header.len = bits.bytes();
    if header.compressed == 0 {
        return Err(Error::Damaged);
    }
    Ok(Request::Decode(Box::new(header)))
}

impl Header {
    /// Whether it needs no other picture.
    pub(super) fn is_intra(&self) -> bool {
        self.key || self.intra_only
    }
}

fn sync(bits: &mut Bits<'_>) -> Result<(), Error> {
    if bits.bits(24)? == SYNC_CODE {
        Ok(())
    } else {
        Err(Error::Damaged)
    }
}

fn format(bits: &mut Bits<'_>, profile: u8) -> Result<Format, Error> {
    let depth = match profile {
        0 | 1 => 8,
        _ if bits.flag()? => 12,
        _ => 10,
    };
    let odd = profile & 1 == 1;
    let space = bits.byte(3)?;
    let full_range = space == RGB || bits.flag()?;
    let shifts = match (odd, space) {
        (false, RGB) => return Err(Error::Damaged),
        (false, _) => (1, 1),
        (true, RGB) => (0, 0),
        (true, _) => (bits.byte(1)?, bits.byte(1)?),
    };
    if odd && (shifts == (1, 1) || bits.flag()?) {
        return Err(Error::Damaged);
    }
    Ok(Format {
        depth,
        space,
        full_range,
        shifts,
    })
}

fn frame_size(bits: &mut Bits<'_>) -> Result<(u32, u32), Error> {
    Ok((bits.bits(16)? + 1, bits.bits(16)? + 1))
}

/// Passes over the size to show it at, a hint.
fn render_size(bits: &mut Bits<'_>) -> Result<(), Error> {
    if bits.flag()? {
        frame_size(bits)?;
    }
    Ok(())
}

/// The part of a header that only a frame other than a key frame has.
fn predicted(
    bits: &mut Bits<'_>,
    header: &mut Header,
    sizes: &[Option<(u32, u32)>; 8],
    (profile, own): (u8, &mut Format),
) -> Result<(), Error> {
    header.intra_only = !header.shown && bits.flag()?;
    if !header.resilient {
        header.reset = bits.byte(2)?;
    }
    if header.intra_only {
        sync(bits)?;
        *own = if profile == 0 {
            Format::default()
        } else {
            format(bits, profile)?
        };
        header.refresh = bits.byte(8)?;
        header.size = frame_size(bits)?;
        return render_size(bits);
    }
    header.refresh = bits.byte(8)?;
    let mut found = None;
    for (at, slot) in header.references.iter_mut().enumerate() {
        *slot = usize::from(bits.byte(3)?);
        header.later[at + 1] = bits.flag()?;
    }
    for slot in header.references {
        if bits.flag()? {
            found = Some(sizes[slot].ok_or(Error::Damaged)?);
            break;
        }
    }
    header.size = match found {
        Some(size) => size,
        None => frame_size(bits)?,
    };
    render_size(bits)?;
    header.precise = bits.flag()?;
    header.taps = if bits.flag()? {
        SWITCHABLE
    } else {
        // the first two are the other way round here
        [1, 0, 2, 3][usize::from(bits.byte(2)?)]
    };
    Ok(())
}

fn loop_filter(bits: &mut Bits<'_>, filter: &mut LoopFilter) -> Result<(), Error> {
    filter.level = bits.byte(6)?;
    filter.sharpness = bits.byte(3)?;
    filter.delta_enabled = bits.flag()?;
    if filter.delta_enabled && bits.flag()? {
        let deltas = filter.reference_deltas.iter_mut();
        for delta in deltas.chain(&mut filter.mode_deltas) {
            if bits.flag()? {
                *delta = bits.sized(6)? as i8;
            }
        }
    }
    Ok(())
}

fn chance(bits: &mut Bits<'_>) -> Result<u8, Error> {
    if bits.flag()? { bits.byte(8) } else { Ok(255) }
}

fn segmentation(bits: &mut Bits<'_>, segments: &mut Segmentation) -> Result<(), Error> {
    segments.enabled = bits.flag()?;
    segments.update_map = segments.enabled && bits.flag()?;
    segments.temporal = false;
    if segments.update_map {
        for chance_of in &mut segments.tree {
            *chance_of = chance(bits)?;
        }
        segments.temporal = bits.flag()?;
        if segments.temporal {
            for chance_of in &mut segments.told {
                *chance_of = chance(bits)?;
            }
        }
    }
    if segments.enabled && bits.flag()? {
        segments.absolute = bits.flag()?;
        for features in &mut segments.features {
            for (value, (count, signed)) in features.iter_mut().zip(FEATURES) {
                *value = match (bits.flag()?, signed) {
                    (false, _) => None,
                    (true, true) => Some(bits.sized(count)?),
                    (true, false) => Some(bits.byte(count)?.into()),
                };
            }
        }
    }
    Ok(())
}

/// Tile columns and rows of a frame `width` samples wide, as powers of two.
fn tiles(bits: &mut Bits<'_>, width: u32) -> Result<(u8, u8), Error> {
    let blocks = width.div_ceil(64) as usize;
    let (most, fewest) = TILE_BLOCKS;
    let mut columns = 0;
    while most << columns < blocks {
        columns += 1;
    }
    while blocks >> (columns + 1) >= fewest && bits.flag()? {
        columns += 1;
    }
    let rows = if bits.flag()? { 1 + bits.byte(1)? } else { 0 };
    Ok((columns, rows))
}
