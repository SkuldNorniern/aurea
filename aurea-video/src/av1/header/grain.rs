//! Film grain put on a frame when it is shown (5.9.30).

use alloc::vec::Vec;

use super::super::Layout;
use super::{Kind, Known, kept};
use crate::Error;
use crate::common::bits::Bits;

/// Strength of the grain at a brightness.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct GrainPoint {
    pub(in super::super) value: u8,
    pub(in super::super) scaling: u8,
}

/// How grain of Cb or Cr follows luma.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct ChromaGrain {
    pub(in super::super) points: Vec<GrainPoint>,
    pub(in super::super) coefficients: Vec<i32>,
    pub(in super::super) factor: i32,
    pub(in super::super) luma_factor: i32,
    pub(in super::super) offset: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct FilmGrain {
    pub(in super::super) seed: u16,
    pub(in super::super) luma_points: Vec<GrainPoint>,
    pub(in super::super) luma_coefficients: Vec<i32>,
    pub(in super::super) chroma_from_luma: bool,
    /// Of Cb, then Cr.
    pub(in super::super) chroma: [ChromaGrain; 2],
    /// Bits below 1 in the strength of the grain.
    pub(in super::super) scaling: u32,
    /// How far the coefficients reach.
    pub(in super::super) lag: usize,
    /// Bits below 1 in the coefficients.
    pub(in super::super) coefficient_shift: u32,
    pub(in super::super) scale_shift: u32,
    pub(in super::super) overlap: bool,
    pub(in super::super) clip: bool,
}

impl FilmGrain {
    /// `None` when the frame has none. One of `kind` may have that of a frame in `known`.
    pub(super) fn read(
        bits: &mut Bits<'_>,
        layout: Layout,
        kind: Kind,
        known: &Known<'_>,
    ) -> Result<Option<Self>, Error> {
        if !bits.flag()? {
            return Ok(None);
        }
        let [low, high, ..] = bits.bits(16)?.to_le_bytes();
        let seed = u16::from_le_bytes([low, high]);
        if kind == Kind::Inter && !bits.flag()? {
            let grain = kept(known, bits.byte(3)?)?.grain.clone();
            return Ok(grain.map(|grain| Self { seed, ..grain }));
        }
        let mut grain = Self {
            seed,
            ..Self::default()
        };
        grain.read_points(bits, layout)?;
        grain.read_coefficients(bits)?;
        for chroma in &mut grain.chroma {
            if !chroma.points.is_empty() {
                chroma.factor = i32::from(bits.byte(8)?) - 128;
                chroma.luma_factor = i32::from(bits.byte(8)?) - 128;
                let offset = i32::from(bits.byte(8)?) * 2 + i32::from(bits.flag()?);
                chroma.offset = offset - 256;
            }
        }
        grain.overlap = bits.flag()?;
        grain.clip = bits.flag()?;
        Ok(Some(grain))
    }

    fn read_points(&mut self, bits: &mut Bits<'_>, layout: Layout) -> Result<(), Error> {
        const MOST_LUMA: usize = 14;
        const MOST_CHROMA: usize = 10;
        self.luma_points = points(bits, MOST_LUMA)?;
        self.chroma_from_luma = layout != Layout::Mono && bits.flag()?;
        let without_chroma = layout == Layout::Mono
            || self.chroma_from_luma
            || (layout == Layout::Yuv420 && self.luma_points.is_empty());
        if !without_chroma {
            for chroma in &mut self.chroma {
                chroma.points = points(bits, MOST_CHROMA)?;
            }
        }
        Ok(())
    }

    fn read_coefficients(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        self.scaling = bits.bits(2)? + 8;
        self.lag = usize::from(bits.byte(2)?);
        let mut count = 2 * self.lag * (self.lag + 1);
        if !self.luma_points.is_empty() {
            self.luma_coefficients = coefficients(bits, count)?;
            // and one for luma
            count += 1;
        }
        for chroma in &mut self.chroma {
            if self.chroma_from_luma || !chroma.points.is_empty() {
                chroma.coefficients = coefficients(bits, count)?;
            }
        }
        self.coefficient_shift = bits.bits(2)? + 6;
        self.scale_shift = bits.bits(2)?;
        Ok(())
    }
}

fn coefficients(bits: &mut Bits<'_>, count: usize) -> Result<Vec<i32>, Error> {
    (0..count)
        .map(|_| Ok(i32::from(bits.byte(8)?) - 128))
        .collect()
}

fn points(bits: &mut Bits<'_>, most: usize) -> Result<Vec<GrainPoint>, Error> {
    let count = usize::from(bits.byte(4)?);
    if count > most {
        return Err(Error::Damaged);
    }
    let mut points: Vec<GrainPoint> = Vec::new();
    for _ in 0..count {
        let point = GrainPoint {
            value: bits.byte(8)?,
            scaling: bits.byte(8)?,
        };
        if points.last().is_some_and(|last| last.value >= point.value) {
            return Err(Error::Damaged);
        }
        points.push(point);
    }
    Ok(points)
}
