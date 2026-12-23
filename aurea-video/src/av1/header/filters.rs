//! What is done to a frame after its blocks (5.9.11, 5.9.19 and 5.9.20).

use super::super::bits::Bits;
use super::super::sequence::Sequence;
use super::FrameHeader;
use crate::Error;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct LoopFilter {
    /// Luma across and down, Cb, Cr.
    pub(in super::super) levels: [u8; 4],
    pub(in super::super) sharpness: u8,
    /// Added for every block, as they all are without a reference.
    pub(in super::super) delta: i16,
}

impl LoopFilter {
    fn read(bits: &mut Bits<'_>, chroma: bool) -> Result<Self, Error> {
        const DEFAULT_DELTA: i16 = 1;
        let mut filter = Self::default();
        filter.levels[0] = bits.byte(6)?;
        filter.levels[1] = bits.byte(6)?;
        if chroma && filter.levels != [0; 4] {
            filter.levels[2] = bits.byte(6)?;
            filter.levels[3] = bits.byte(6)?;
        }
        filter.sharpness = bits.byte(3)?;
        if bits.flag()? {
            filter.delta = DEFAULT_DELTA;
            if bits.flag()? {
                filter.read_deltas(bits)?;
            }
        }
        Ok(filter)
    }

    fn read_deltas(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        // of the references, the first of them without one, then of the modes
        for at in 0..10 {
            if bits.flag()? {
                let delta = bits.signed(7)?;
                if at == 0 {
                    self.delta = delta;
                }
            }
        }
        Ok(())
    }
}

/// Strengths of the directional filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct CdefStrength {
    pub(in super::super) primary: u8,
    pub(in super::super) secondary: u8,
}

/// The constrained directional enhancement filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Cdef {
    pub(in super::super) damping: u8,
    /// Bits a block chooses its strengths with.
    pub(in super::super) bits: u32,
    /// Of luma, then chroma.
    pub(in super::super) strengths: [[CdefStrength; 2]; 8],
}

impl Cdef {
    fn read(bits: &mut Bits<'_>, chroma: bool) -> Result<Self, Error> {
        let mut cdef = Self {
            damping: bits.byte(2)? + 3,
            bits: bits.bits(2)?,
            ..Self::default()
        };
        for strengths in &mut cdef.strengths[..1 << cdef.bits] {
            for strength in &mut strengths[..1 + usize::from(chroma)] {
                strength.primary = bits.byte(4)?;
                strength.secondary = bits.byte(2)?;
                if strength.secondary == 3 {
                    strength.secondary = 4;
                }
            }
        }
        Ok(cdef)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) enum RestorationKind {
    #[default]
    None,
    Wiener,
    SelfGuided,
    /// Told by each unit.
    Switchable,
}

/// The loop restoration filter, for luma, Cb and Cr.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Restoration {
    pub(in super::super) kinds: [RestorationKind; 3],
    /// Samples across a unit.
    pub(in super::super) units: [u32; 3],
}

impl Restoration {
    /// `None` when no plane is filtered.
    fn read(bits: &mut Bits<'_>, sequence: &Sequence) -> Result<Option<Self>, Error> {
        let mut kinds = [RestorationKind::None; 3];
        for kind in &mut kinds[..sequence.layout.planes()] {
            *kind = match bits.bits(2)? {
                0 => RestorationKind::None,
                1 => RestorationKind::Switchable,
                2 => RestorationKind::Wiener,
                _ => RestorationKind::SelfGuided,
            };
        }
        if kinds == [RestorationKind::None; 3] {
            return Ok(None);
        }
        let mut shift = bits.bits(1)?;
        if sequence.large_blocks {
            shift += 1;
        } else if shift == 1 {
            shift += bits.bits(1)?;
        }
        let on_chroma = kinds[1..] != [RestorationKind::None; 2];
        let smaller = on_chroma && sequence.layout.shifts() == (1, 1) && bits.flag()?;
        let luma = 64 << shift;
        let chroma = luma >> u32::from(smaller);
        Ok(Some(Self {
            kinds,
            units: [luma, chroma, chroma],
        }))
    }
}

/// All three. A lossless frame has none of them, nor one with blocks copied from itself.
pub(super) fn read(
    bits: &mut Bits<'_>,
    header: &mut FrameHeader,
    sequence: &Sequence,
) -> Result<(), Error> {
    if header.block_copy {
        return Ok(());
    }
    let chroma = sequence.layout.planes() > 1;
    let lossless = header.segments.is_lossless();
    if !lossless {
        header.filter = LoopFilter::read(bits, chroma)?;
        if sequence.cdef {
            header.cdef = Some(Cdef::read(bits, chroma)?);
        }
    }
    let scaled = header.size.coded_width != header.size.width;
    if sequence.restoration && (!lossless || scaled) {
        header.restoration = Restoration::read(bits, sequence)?;
    }
    Ok(())
}
