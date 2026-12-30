//! What is done to a frame after its blocks (5.9.11, 5.9.19 and 5.9.20).

use super::super::sequence::Sequence;
use super::FrameHeader;
use crate::Error;
use crate::common::bits::Bits;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct LoopFilter {
    /// Luma across and down, Cb, Cr.
    pub(in super::super) levels: [u8; 4],
    pub(in super::super) sharpness: u8,
    pub(in super::super) deltas: FilterDeltas,
    /// Whether the deltas are added.
    pub(in super::super) uses_deltas: bool,
}

/// What is added to the loop filter levels of a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct FilterDeltas {
    /// For its reference, the first without one.
    pub(in super::super) references: [i8; 8],
    /// For its vector, being the global one or not.
    pub(in super::super) modes: [i8; 2],
}

impl Default for FilterDeltas {
    fn default() -> Self {
        Self {
            references: [1, 0, 0, 0, -1, 0, -1, -1],
            modes: [0; 2],
        }
    }
}

impl FilterDeltas {
    fn read(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        for delta in self.references.iter_mut().chain(&mut self.modes) {
            if bits.flag()? {
                *delta = bits.signed(7)? as i8;
            }
        }
        Ok(())
    }
}

impl LoopFilter {
    fn read(&mut self, bits: &mut Bits<'_>, chroma: bool) -> Result<(), Error> {
        let filter = self;
        filter.levels[0] = bits.byte(6)?;
        filter.levels[1] = bits.byte(6)?;
        if chroma && filter.levels != [0; 4] {
            filter.levels[2] = bits.byte(6)?;
            filter.levels[3] = bits.byte(6)?;
        }
        filter.sharpness = bits.byte(3)?;
        filter.uses_deltas = bits.flag()?;
        if filter.uses_deltas && bits.flag()? {
            filter.deltas.read(bits)?;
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

/// All three. A lossless frame has none of them, nor one with blocks copied from itself. `deltas`
/// are those before this frame.
pub(super) fn read(
    bits: &mut Bits<'_>,
    header: &mut FrameHeader,
    sequence: &Sequence,
    deltas: FilterDeltas,
) -> Result<(), Error> {
    if header.block_copy {
        return Ok(());
    }
    let chroma = sequence.layout.planes() > 1;
    let lossless = header.segments.is_lossless();
    if !lossless {
        header.filter.deltas = deltas;
        header.filter.read(bits, chroma)?;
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
