//! Quantizers and segments (5.9.12 to 5.9.18).

use super::super::sequence::Sequence;
use super::FrameHeader;
use crate::Error;
use crate::common::bits::Bits;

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
    /// The reference of its blocks, 0 for none.
    pub(in super::super) reference: Option<i8>,
    pub(in super::super) skip: bool,
    /// Whether its blocks move as the whole frame.
    pub(in super::super) global: bool,
    pub(in super::super) lossless: bool,
    /// Whether it has any settings.
    used: bool,
}

impl Segment {
    /// The quantizer of its blocks where theirs would be `base`.
    pub(in super::super) fn quantizer(&self, base: u8) -> u8 {
        let index = i16::from(base) + self.quantizer;
        index.clamp(0, 255).to_le_bytes()[0]
    }

    fn read(bits: &mut Bits<'_>) -> Result<Self, Error> {
        let mut segment = Self::default();
        let mut used = false;
        let mut told = |bits: &mut Bits<'_>| {
            let told = bits.flag()?;
            used |= told;
            Ok(told)
        };
        if told(bits)? {
            segment.quantizer = signed(bits, 8, 255)?;
        }
        for filter in &mut segment.filter {
            if told(bits)? {
                *filter = signed(bits, 6, 63)?;
            }
        }
        if told(bits)? {
            segment.reference = Some(bits.byte(3)? as i8);
        }
        segment.skip = told(bits)?;
        segment.global = told(bits)?;
        segment.used = used;
        Ok(segment)
    }

    /// Whether it tells something about how its blocks are predicted.
    pub(in super::super) fn is_early(&self) -> bool {
        self.reference.is_some() || self.skip || self.global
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
    /// Whether blocks tell their segments. If not they have those of the frame before.
    pub(in super::super) told: bool,
    /// Whether blocks may have the segment the frame before had there.
    pub(in super::super) from_before: bool,
    /// Whether a block tells its segment before whether it is skipped.
    pub(in super::super) before_skip: bool,
    /// One more than the last one with settings, or 1.
    pub(in super::super) used: u8,
    pub(in super::super) all: [Segment; 8],
}

impl Segments {
    /// `before` are the ones of the frame this one starts from.
    pub(super) fn read(
        bits: &mut Bits<'_>,
        quantizer: &Quantizer,
        before: Option<&Self>,
    ) -> Result<Self, Error> {
        let mut segments = Self {
            enabled: bits.flag()?,
            used: 1,
            ..Self::default()
        };
        if segments.enabled {
            segments.told = before.is_none() || bits.flag()?;
            segments.from_before = before.is_some() && segments.told && bits.flag()?;
            match before {
                Some(before) if !bits.flag()? => segments.all = before.all,
                _ => {
                    for segment in &mut segments.all {
                        *segment = Segment::read(bits)?;
                    }
                }
            }
        }
        for (segment, count) in segments.all.iter_mut().zip(1..) {
            segment.lossless =
                segment.quantizer(quantizer.base) == 0 && quantizer.deltas == [[0; 2]; 3];
            if segment.used {
                segments.used = count;
                segments.before_skip |= segment.is_early();
            }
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
