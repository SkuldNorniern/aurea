//! The header of a frame that needs no other (5.9 of the specification).

mod filters;
mod grain;
mod quant;
mod tiles;

use super::bits::Bits;
use super::obu::Layer;
use super::sequence::Sequence;
use crate::Error;

pub(super) use filters::{Cdef, CdefStrength, LoopFilter, Restoration, RestorationKind};
pub(super) use grain::{ChromaGrain, FilmGrain, GrainPoint};
pub(super) use quant::{BlockDeltas, Quantizer, Segment, Segments};
pub(super) use tiles::Tiles;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct FrameSize {
    /// The picture's width.
    pub(super) width: u32,
    pub(super) height: u32,
    /// The width the blocks are coded in, less with superres.
    pub(super) coded_width: u32,
    /// Eighths of the coded width the picture has.
    pub(super) eighths: u32,
}

#[derive(Clone, Debug, Default)]
pub(super) struct FrameHeader {
    pub(super) shown: bool,
    pub(super) disable_cdf_update: bool,
    pub(super) screen_content: bool,
    pub(super) size: FrameSize,
    /// Whether blocks may be copied from the frame itself.
    pub(super) block_copy: bool,
    pub(super) tiles: Tiles,
    pub(super) quantizer: Quantizer,
    pub(super) segments: Segments,
    pub(super) deltas: BlockDeltas,
    pub(super) filter: LoopFilter,
    pub(super) cdef: Option<Cdef>,
    pub(super) restoration: Option<Restoration>,
    /// Whether blocks tell their transform sizes. If not they have the largest.
    pub(super) select_transforms: bool,
    pub(super) reduced_transforms: bool,
    pub(super) grain: Option<FilmGrain>,
}

/// Reads the header of a frame. There is none if it shows a picture again, or is predicted from
/// others.
pub(super) fn read(
    bits: &mut Bits<'_>,
    sequence: &Sequence,
    layer: Layer,
) -> Result<Option<FrameHeader>, Error> {
    let Some(kind) = Kind::read(bits, sequence)? else {
        return Ok(None);
    };
    let mut header = FrameHeader {
        shown: kind.shown,
        disable_cdf_update: bits.flag()?,
        screen_content: sequence.screen_content.make(bits)?,
        ..FrameHeader::default()
    };
    if header.screen_content && sequence.tells_integer_motion() {
        // copied blocks move by whole pixels anyway
        bits.skip(1);
    }
    let size_override = kind.pass_order(bits, sequence, layer)?;
    header.size = FrameSize::read(bits, sequence, size_override)?;
    let size = header.size;
    header.block_copy = header.screen_content && size.coded_width == size.width && bits.flag()?;
    if !sequence.reduced && !header.disable_cdf_update {
        // whether later frames start from its statistics
        bits.skip(1);
    }
    let coded = (size.coded_width, size.height);
    header.tiles = Tiles::read(bits, coded, sequence.large_blocks)?;
    header.quantizer = Quantizer::read(bits, sequence)?;
    header.segments = Segments::read(bits, &header.quantizer)?;
    header.deltas = BlockDeltas::read(bits, &header)?;
    filters::read(bits, &mut header, sequence)?;
    header.select_transforms = !header.segments.is_lossless() && bits.flag()?;
    header.reduced_transforms = bits.flag()?;
    if sequence.grain && (kind.shown || kind.showable) {
        header.grain = FilmGrain::read(bits, sequence.layout)?;
    }
    Ok(Some(header))
}

/// What a frame is, of those that need no other.
struct Kind {
    /// Whether it starts a stream.
    key: bool,
    shown: bool,
    showable: bool,
    error_resilient: bool,
}

impl Kind {
    /// `None` when it needs another frame.
    fn read(bits: &mut Bits<'_>, sequence: &Sequence) -> Result<Option<Self>, Error> {
        const KEY: u8 = 0;
        const INTRA_ONLY: u8 = 2;
        if sequence.reduced {
            return Ok(Some(Self {
                key: true,
                shown: true,
                showable: false,
                error_resilient: true,
            }));
        }
        // one shown again
        if bits.flag()? {
            return Ok(None);
        }
        let kind = bits.byte(2)?;
        if kind != KEY && kind != INTRA_ONLY {
            return Ok(None);
        }
        let key = kind == KEY;
        let shown = bits.flag()?;
        let showable = if shown {
            bits.skip(sequence.presentation_bits());
            !key
        } else {
            bits.flag()?
        };
        Ok(Some(Self {
            key,
            shown,
            showable,
            error_resilient: (key && shown) || bits.flag()?,
        }))
    }

    /// Passes the frame's place in the stream. Tells whether it has a size of its own.
    fn pass_order(
        &self,
        bits: &mut Bits<'_>,
        sequence: &Sequence,
        layer: Layer,
    ) -> Result<bool, Error> {
        bits.skip(sequence.frame_id_bits as usize);
        let size_override = !sequence.reduced && bits.flag()?;
        let hint_bits = usize::from(sequence.order_hint_bits);
        bits.skip(hint_bits);
        if let Some(times) = sequence.removal_bits(layer)
            && bits.flag()?
        {
            bits.skip(times);
        }
        if !(self.key && self.shown) {
            let replaced = bits.byte(8)?;
            if replaced != 0xFF && self.error_resilient {
                // the order hints of all references
                bits.skip(8 * hint_bits);
            }
        }
        Ok(size_override)
    }
}

impl FrameSize {
    fn read(bits: &mut Bits<'_>, sequence: &Sequence, own: bool) -> Result<Self, Error> {
        /// Eighths a frame coded in its full width has.
        const FULL: u32 = 8;
        let (width, height) = if own {
            let (width, height) = sequence.size_bits;
            (bits.bits(width.into())? + 1, bits.bits(height.into())? + 1)
        } else {
            sequence.max_size
        };
        let eighths = if sequence.superres && bits.flag()? {
            bits.bits(3)? + FULL + 1
        } else {
            FULL
        };
        if bits.flag()? {
            // a size to show it at
            bits.skip(32);
        }
        Ok(Self {
            width,
            height,
            coded_width: (width * FULL + eighths / 2) / eighths,
            eighths,
        })
    }
}
