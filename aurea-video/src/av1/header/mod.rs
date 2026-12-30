//! The header of a frame (5.9 of the specification).

mod filters;
mod global;
mod grain;
mod order;
mod quant;
mod tiles;

use alloc::boxed::Box;

use super::obu::Layer;
use super::sequence::Sequence;
use crate::Error;
use crate::common::bits::Bits;

pub(super) use filters::{
    Cdef, CdefStrength, FilterDeltas, LoopFilter, Restoration, RestorationKind,
};
pub(super) use global::{Global, Motion, PRECISION};
pub(super) use grain::{ChromaGrain, FilmGrain, GrainPoint};
pub(super) use order::Clock;
pub(super) use quant::{BlockDeltas, Quantizer, Segment, Segments};
pub(super) use tiles::Tiles;

/// How many frames are kept for others.
pub(super) const SLOTS: usize = 8;

/// The slots of the seven references of a frame.
pub(super) type References = [u8; 7];

/// The headers of the frames kept.
pub(super) type Known<'a> = [Option<&'a FrameHeader>; SLOTS];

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

/// What a frame is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Kind {
    /// Starts a stream.
    #[default]
    Key,
    /// Predicted from others.
    Inter,
    /// Needs no other.
    Intra,
    /// Predicted from others, and those after it need none before it.
    Switch,
}

/// How samples between those of a reference are made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Interpolation {
    #[default]
    Regular,
    Smooth,
    Sharp,
    Bilinear,
    /// Told by each block.
    Switchable,
}

/// How a frame is predicted from others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Moves {
    /// Whether vectors go to eighths of a sample, not quarters.
    pub(super) precise: bool,
    /// Whether they are whole samples.
    pub(super) whole: bool,
    pub(super) interpolation: Interpolation,
    /// Whether blocks tell how neighbours are blended in.
    pub(super) switchable: bool,
    /// Whether the vectors of the references are used.
    pub(super) from_references: bool,
    /// Whether blocks may have two references.
    pub(super) compound: bool,
    /// The two references of blocks that tell nothing, if there may be such.
    pub(super) skip_pair: Option<[i8; 2]>,
    pub(super) warped: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct FrameHeader {
    pub(super) kind: Kind,
    pub(super) shown: bool,
    /// Whether it may be shown later.
    pub(super) showable: bool,
    pub(super) error_resilient: bool,
    /// When it is shown, see [`Clock`].
    pub(super) order: u8,
    /// Slots it is kept in, a bit for each.
    pub(super) refresh: u8,
    /// The slot whose statistics and settings it starts from.
    pub(super) primary: Option<u8>,
    pub(super) references: References,
    /// When each of its references is shown, the first for none.
    pub(super) orders: [u8; 8],
    pub(super) disable_cdf_update: bool,
    /// Whether later frames start from the statistics at its end.
    pub(super) keeps_statistics: bool,
    pub(super) screen_content: bool,
    pub(super) size: FrameSize,
    /// Whether blocks may be copied from the frame itself.
    pub(super) block_copy: bool,
    pub(super) motion: Moves,
    pub(super) global: [Global; 8],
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

/// What a frame header tells.
pub(super) enum Header {
    /// The frame in a slot is shown.
    Shown(usize),
    Frame(Box<FrameHeader>),
}

/// Reads the header of a frame, `known` those of the frames kept.
pub(super) fn read(
    bits: &mut Bits<'_>,
    sequence: &Sequence,
    layer: Layer,
    known: &Known<'_>,
) -> Result<Header, Error> {
    if !sequence.reduced && bits.flag()? {
        // the rest is times and its number
        return Ok(Header::Shown(bits.byte(3)?.into()));
    }
    let mut header = Box::<FrameHeader>::default();
    header.read_kind(bits, sequence)?;
    header.disable_cdf_update = bits.flag()?;
    header.screen_content = sequence.screen_content.make(bits)?;
    let whole = header.screen_content && sequence.integer_motion.make(bits)?;
    header.motion.whole = whole || header.is_intra();
    let size_override = header.read_order(bits, sequence, layer)?;
    if header.is_intra() {
        header.size = FrameSize::read(bits, sequence, size_override)?;
        let size = header.size;
        header.block_copy =
            header.screen_content && size.coded_width == size.width && bits.flag()?;
    } else {
        header.read_references(bits, sequence, known, size_override)?;
    }
    header.keeps_statistics = !sequence.reduced && !header.disable_cdf_update && !bits.flag()?;
    header.read_coding(bits, sequence, known)?;
    Ok(Header::Frame(header))
}

/// The header of the frame in `slot`.
fn kept<'a>(known: &Known<'a>, slot: u8) -> Result<&'a FrameHeader, Error> {
    known[usize::from(slot)].ok_or(Error::Damaged)
}

impl FrameHeader {
    /// Whether it needs no other.
    pub(super) fn is_intra(&self) -> bool {
        matches!(self.kind, Kind::Key | Kind::Intra)
    }

    fn read_kind(&mut self, bits: &mut Bits<'_>, sequence: &Sequence) -> Result<(), Error> {
        if sequence.reduced {
            (self.shown, self.error_resilient) = (true, true);
            return Ok(());
        }
        self.kind = match bits.byte(2)? {
            0 => Kind::Key,
            1 => Kind::Inter,
            2 => Kind::Intra,
            _ => Kind::Switch,
        };
        self.shown = bits.flag()?;
        self.showable = if self.shown {
            bits.skip(sequence.presentation_bits());
            self.kind != Kind::Key
        } else {
            bits.flag()?
        };
        self.error_resilient = self.is_switch() || bits.flag()?;
        Ok(())
    }

    /// Whether no frame after it needs one before it.
    fn is_switch(&self) -> bool {
        self.kind == Kind::Switch || (self.kind == Kind::Key && self.shown)
    }

    /// The frame's place in the stream. Tells whether it has a size of its own.
    fn read_order(
        &mut self,
        bits: &mut Bits<'_>,
        sequence: &Sequence,
        layer: Layer,
    ) -> Result<bool, Error> {
        const NO_PRIMARY: u8 = 7;
        const ALL: u8 = 0xFF;
        bits.skip(sequence.frame_id_bits as usize);
        let own_size = self.kind == Kind::Switch || (!sequence.reduced && bits.flag()?);
        let hint_bits = sequence.clock.bits;
        self.order = bits.byte(hint_bits.into())?;
        if !self.is_intra() && !self.error_resilient {
            // a slot among the references, which are not known yet
            self.primary = Some(bits.byte(3)?).filter(|&at| at != NO_PRIMARY);
        }
        if let Some(times) = sequence.removal_bits(layer)
            && bits.flag()?
        {
            bits.skip(times);
        }
        self.refresh = if self.is_switch() { ALL } else { bits.byte(8)? };
        if (!self.is_intra() || self.refresh != ALL) && self.error_resilient {
            // the order hints of all slots
            bits.skip(SLOTS * usize::from(hint_bits));
        }
        Ok(own_size)
    }

    /// The references, the size, and how blocks are predicted.
    fn read_references(
        &mut self,
        bits: &mut Bits<'_>,
        sequence: &Sequence,
        known: &Known<'_>,
        own_size: bool,
    ) -> Result<(), Error> {
        let clock = sequence.clock;
        let short = clock.bits > 0 && bits.flag()?;
        if short {
            self.references = order::read_short(bits, known, clock, self.order)?;
        }
        for slot in &mut self.references {
            if !short {
                *slot = bits.byte(3)?;
            }
            bits.skip(sequence.id_delta_bits as usize);
        }
        if let Some(primary) = &mut self.primary {
            *primary = self.references[usize::from(*primary)];
        }
        for (order, &slot) in self.orders[1..].iter_mut().zip(&self.references) {
            *order = kept(known, slot)?.order;
        }
        self.size = if own_size && !self.error_resilient {
            FrameSize::read_like(bits, sequence, known, &self.references)?
        } else {
            FrameSize::read(bits, sequence, own_size)?
        };
        self.motion.precise = !self.motion.whole && bits.flag()?;
        self.motion.interpolation = Interpolation::read(bits)?;
        self.motion.switchable = bits.flag()?;
        self.motion.from_references =
            !self.error_resilient && sequence.reference_motion && bits.flag()?;
        Ok(())
    }

    /// How the blocks are coded and filtered.
    fn read_coding(
        &mut self,
        bits: &mut Bits<'_>,
        sequence: &Sequence,
        known: &Known<'_>,
    ) -> Result<(), Error> {
        let primary = self.primary.map(|slot| kept(known, slot)).transpose()?;
        let coded = (self.size.coded_width, self.size.height);
        self.tiles = Tiles::read(bits, coded, sequence.large_blocks)?;
        self.quantizer = Quantizer::read(bits, sequence)?;
        let segments = primary.map(|primary| &primary.segments);
        self.segments = Segments::read(bits, &self.quantizer, segments)?;
        self.deltas = BlockDeltas::read(bits, self)?;
        let filter = primary.map_or_else(FilterDeltas::default, |primary| primary.filter.deltas);
        filters::read(bits, self, sequence, filter)?;
        self.select_transforms = !self.segments.is_lossless() && bits.flag()?;
        if !self.is_intra() {
            self.read_blending(bits, sequence)?;
        }
        self.reduced_transforms = bits.flag()?;
        if !self.is_intra() {
            let previous = primary.map_or_else(Default::default, |primary| primary.global);
            self.global = global::read(bits, self, &previous)?;
        }
        if sequence.grain && (self.shown || self.showable) {
            self.grain = FilmGrain::read(bits, sequence.layout, self.kind, known)?;
        }
        Ok(())
    }

    fn read_blending(&mut self, bits: &mut Bits<'_>, sequence: &Sequence) -> Result<(), Error> {
        self.motion.compound = bits.flag()?;
        if self.motion.compound
            && let Some(pair) = order::skip_pair(&self.orders[1..], sequence.clock, self.order)
            && bits.flag()?
        {
            self.motion.skip_pair = Some(pair);
        }
        self.motion.warped = !self.error_resilient && sequence.warped_motion && bits.flag()?;
        Ok(())
    }
}

impl Interpolation {
    fn read(bits: &mut Bits<'_>) -> Result<Self, Error> {
        if bits.flag()? {
            return Ok(Self::Switchable);
        }
        Ok(match bits.byte(2)? {
            0 => Self::Regular,
            1 => Self::Smooth,
            2 => Self::Sharp,
            _ => Self::Bilinear,
        })
    }
}

impl FrameSize {
    fn read(bits: &mut Bits<'_>, sequence: &Sequence, own: bool) -> Result<Self, Error> {
        let picture = if own {
            let (width, height) = sequence.size_bits;
            (bits.bits(width.into())? + 1, bits.bits(height.into())? + 1)
        } else {
            sequence.max_size
        };
        let size = Self::read_scaled(bits, sequence, picture)?;
        if bits.flag()? {
            // a size to show it at
            bits.skip(32);
        }
        Ok(size)
    }

    /// The size of one of the `references`, or its own.
    fn read_like(
        bits: &mut Bits<'_>,
        sequence: &Sequence,
        known: &Known<'_>,
        references: &References,
    ) -> Result<Self, Error> {
        for &slot in references {
            if bits.flag()? {
                let size = kept(known, slot)?.size;
                return Self::read_scaled(bits, sequence, (size.width, size.height));
            }
        }
        Self::read(bits, sequence, true)
    }

    /// How far a picture of the size is scaled.
    fn read_scaled(
        bits: &mut Bits<'_>,
        sequence: &Sequence,
        (width, height): (u32, u32),
    ) -> Result<Self, Error> {
        /// Eighths a frame coded in its full width has.
        const FULL: u32 = 8;
        let eighths = if sequence.superres && bits.flag()? {
            bits.bits(3)? + FULL + 1
        } else {
            FULL
        };
        Ok(Self {
            width,
            height,
            coded_width: (width * FULL + eighths / 2) / eighths,
            eighths,
        })
    }
}
