//! Motion of whole frames (5.9.24 to 5.9.29).

use super::FrameHeader;
use crate::Error;
use crate::common::bits::Bits;

/// Bits below 1 in a [`Global`].
pub(in super::super) const PRECISION: u32 = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(in super::super) enum Motion {
    #[default]
    None,
    Translation,
    /// Turned and scaled.
    Similar,
    Affine,
}

/// How a frame moved from a reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct Global {
    pub(in super::super) motion: Motion,
    /// Down and across at the origin, then how the place of a sample turns into that in the
    /// reference: across from across and down, down from across and down.
    pub(in super::super) matrix: [i32; 6],
}

impl Default for Global {
    fn default() -> Self {
        const ONE: i32 = 1 << PRECISION;
        Self {
            motion: Motion::None,
            matrix: [0, 0, ONE, 0, 0, ONE],
        }
    }
}

impl Global {
    fn read(bits: &mut Bits<'_>, previous: &Self, precise: bool) -> Result<Self, Error> {
        let mut global = Self::default();
        global.motion = if !bits.flag()? {
            return Ok(global);
        } else if bits.flag()? {
            Motion::Similar
        } else if bits.flag()? {
            Motion::Translation
        } else {
            Motion::Affine
        };
        let mut read = |at: usize| {
            let scale = Scale::of(at, global.motion, precise);
            global.matrix[at] = scale.read(bits, previous.matrix[at])?;
            Ok(())
        };
        if global.motion >= Motion::Similar {
            read(2)?;
            read(3)?;
        }
        if global.motion == Motion::Affine {
            read(4)?;
            read(5)?;
        }
        read(0)?;
        read(1)?;
        if global.motion == Motion::Similar {
            global.matrix[4] = -global.matrix[3];
            global.matrix[5] = global.matrix[2];
        }
        Ok(global)
    }
}

/// How a value of a matrix is told.
struct Scale {
    /// Bits it takes, without the sign.
    bits: u32,
    /// Bits below 1.
    precision: u32,
    /// What it differs from.
    base: i32,
}

impl Scale {
    fn of(at: usize, motion: Motion, precise: bool) -> Self {
        let (bits, precision) = match (at, motion) {
            (0 | 1, Motion::Translation) => (8 + u32::from(precise), 2 + u32::from(precise)),
            (0 | 1, _) => (12, 6),
            _ => (12, 15),
        };
        let base = i32::from(at == 2 || at == 5);
        Self {
            bits,
            precision,
            base,
        }
    }

    fn read(&self, bits: &mut Bits<'_>, previous: i32) -> Result<i32, Error> {
        let most = 1 << self.bits;
        let shift = PRECISION - self.precision;
        let near = (previous >> shift) - (self.base << self.precision);
        // from the end of the range that is closer
        let count = 2 * most + 1;
        let near = near + most;
        let value = read_spread(bits, count as u32)? as i32;
        let value = if 2 * near <= count {
            around(near, value)
        } else {
            count - 1 - around(count - 1 - near, value)
        };
        Ok(((value - most) << shift) + (self.base << PRECISION))
    }
}

/// A value below `count` in more bits the larger it is.
fn read_spread(bits: &mut Bits<'_>, count: u32) -> Result<u32, Error> {
    let (mut start, mut width) = (0, 3);
    for at in 0.. {
        let size = 1 << width;
        if count <= start + 3 * size {
            return Ok(start + bits.below(count - start)?);
        }
        if !bits.flag()? {
            break;
        }
        start += size;
        width += u32::from(at > 0);
    }
    Ok(start + bits.bits(width)?)
}

/// The `value`th number around `near`, first those on both sides of it.
fn around(near: i32, value: i32) -> i32 {
    if value > 2 * near {
        value
    } else if value & 1 == 1 {
        near - (value + 1) / 2
    } else {
        near + value / 2
    }
}

/// Of each reference, the first for none. `previous` is what they differ from.
pub(super) fn read(
    bits: &mut Bits<'_>,
    header: &FrameHeader,
    previous: &[Global; 8],
) -> Result<[Global; 8], Error> {
    let mut all = [Global::default(); 8];
    for (global, previous) in all.iter_mut().zip(previous).skip(1) {
        *global = Global::read(bits, previous, header.motion.precise)?;
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_go_out_from_the_one_expected() {
        let values = [0, 1, 2, 3, 4, 5, 6].map(|value| around(2, value));
        assert_eq!(values, [2, 1, 3, 0, 4, 5, 6]);
    }

    #[test]
    fn nothing_new_keeps_the_motion() {
        let previous = Global {
            motion: Motion::Similar,
            matrix: [64 << 10, -(3 << 10), 70_000 & !1, 24, -24, 70_000 & !1],
        };
        // global, turned, then zeros
        let read = Global::read(&mut Bits::new(&[0b1100_0000, 0, 0, 0]), &previous, true);
        assert_eq!(read.unwrap(), previous);
    }
}
