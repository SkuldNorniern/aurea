//! Quantizers and segments (5.9.12 to 5.9.18).

use super::super::bits::Bits;
use super::super::sequence::Sequence;
use super::FrameHeader;
use crate::Error;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Quantizer {
    pub(in super::super) base: u8,
    /// Added for DC and AC, of luma, Cb and Cr. That of luma's AC is 0.
    pub(in super::super) deltas: [[i16; 2]; 3],
    /// Matrices of the planes.
    pub(in super::super) matrices: Option<[u8; 3]>,
}

impl Quantizer {
    pub(super) fn read(bits: &mut Bits<'_>, sequence: &Sequence) -> Result<Self, Error> {
        let mut quantizer = Self {
            base: bits.byte(8)?,
            ..Self::default()
        };
        quantizer.deltas[0][0] = delta(bits)?;
        if sequence.layout.planes() > 1 {
            let differs = sequence.separate_chroma_q && bits.flag()?;
            let cb = [delta(bits)?, delta(bits)?];
            quantizer.deltas[1] = cb;
            quantizer.deltas[2] = if differs {
                [delta(bits)?, delta(bits)?]
            } else {
                cb
            };
        }
        if bits.flag()? {
            let (luma, cb) = (bits.byte(4)?, bits.byte(4)?);
            let cr = if sequence.separate_chroma_q {
                bits.byte(4)?
            } else {
                cb
            };
            quantizer.matrices = Some([luma, cb, cr]);
        }
        Ok(quantizer)
    }
}

/// A difference that is only there after a set bit.
fn delta(bits: &mut Bits<'_>) -> Result<i16, Error> {
    if bits.flag()? { bits.signed(7) } else { Ok(0) }
}

/// Settings of a part of the frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Segment {
    /// Added to the quantizer.
    quantizer: i16,
    /// Added to the loop filter levels.
    pub(in super::super) filter: [i16; 4],
    pub(in super::super) skip: bool,
    pub(in super::super) lossless: bool,
}

impl Segment {
    /// The quantizer of its blocks where theirs would be `base`.
    pub(in super::super) fn quantizer(&self, base: u8) -> u8 {
        let index = i16::from(base) + self.quantizer;
        index.clamp(0, 255).to_le_bytes()[0]
    }

    /// Reads the settings, and takes note in `segments` when this one, the `at`th, has any.
    fn read(bits: &mut Bits<'_>, segments: &mut Segments, at: u8) -> Result<Self, Error> {
        let mut segment = Self::default();
        let mut told = |bits: &mut Bits<'_>, before_skip: bool| {
            let told = bits.flag()?;
            if told {
                segments.used = at + 1;
                segments.before_skip |= before_skip;
            }
            Ok(told)
        };
        if told(bits, false)? {
            segment.quantizer = signed(bits, 8, 255)?;
        }
        for filter in &mut segment.filter {
            if told(bits, false)? {
                *filter = signed(bits, 6, 63)?;
            }
        }
        // a reference, and whether motion is global
        if told(bits, true)? {
            bits.skip(3);
        }
        segment.skip = told(bits, true)?;
        told(bits, true)?;
        Ok(segment)
    }
}

/// `count` bits and a sign, `most` at most.
fn signed(bits: &mut Bits<'_>, count: u32, most: i16) -> Result<i16, Error> {
    let negative = bits.flag()?;
    let value = i16::from(bits.byte(count)?);
    let value = if negative {
        value - (1 << count)
    } else {
        value
    };
    Ok(value.clamp(-most, most))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct Segments {
    pub(in super::super) enabled: bool,
    /// Whether a block tells its segment before whether it is skipped.
    pub(in super::super) before_skip: bool,
    /// One more than the last one with settings, or 1.
    pub(in super::super) used: u8,
    pub(in super::super) all: [Segment; 8],
}

impl Segments {
    pub(super) fn read(bits: &mut Bits<'_>, quantizer: &Quantizer) -> Result<Self, Error> {
        let mut segments = Self {
            enabled: bits.flag()?,
            used: 1,
            ..Self::default()
        };
        for at in 0..8 {
            let mut segment = Segment::default();
            if segments.enabled {
                segment = Segment::read(bits, &mut segments, at)?;
            }
            segment.lossless =
                segment.quantizer(quantizer.base) == 0 && quantizer.deltas == [[0; 2]; 3];
            segments.all[usize::from(at)] = segment;
        }
        Ok(segments)
    }

    /// Whether every segment is coded without loss.
    pub(in super::super) fn is_lossless(&self) -> bool {
        self.all.iter().all(|segment| segment.lossless)
    }
}

/// How far blocks may change the quantizer and the loop filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct BlockDeltas {
    /// Steps of the quantizer, as a power of two.
    pub(in super::super) quantizer: Option<u8>,
    /// Steps of the loop filter, as a power of two.
    pub(in super::super) filter: Option<u8>,
    /// Whether each direction and plane has a loop filter change of its own.
    pub(in super::super) filter_multi: bool,
}

impl BlockDeltas {
    pub(super) fn read(bits: &mut Bits<'_>, header: &FrameHeader) -> Result<Self, Error> {
        let mut deltas = Self::default();
        if header.quantizer.base == 0 || !bits.flag()? {
            return Ok(deltas);
        }
        deltas.quantizer = Some(bits.byte(2)?);
        if !header.block_copy && bits.flag()? {
            deltas.filter = Some(bits.byte(2)?);
            deltas.filter_multi = bits.flag()?;
        }
        Ok(deltas)
    }
}
