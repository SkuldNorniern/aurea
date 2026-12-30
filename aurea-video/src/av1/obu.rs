//! The units a picture is made of (5.3 of the specification).

use crate::Error;
use crate::common::bits::Bits;

/// What a unit holds, of what is read here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Sequence,
    FrameHeader,
    TileGroup,
    /// A frame header, then a tile group.
    Frame,
    Other,
}

/// The layer a unit belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Layer {
    pub(super) temporal: u8,
    pub(super) spatial: u8,
}

impl Layer {
    /// Whether an operating point with layers `point` has it. Zero has all.
    pub(super) fn is_in(self, point: u16) -> bool {
        point == 0 || (point >> self.temporal & 1 == 1 && point >> (self.spatial + 8) & 1 == 1)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Unit<'a> {
    pub(super) kind: Kind,
    /// `None` when it does not tell.
    pub(super) layer: Option<Layer>,
    pub(super) content: &'a [u8],
}

/// The units in a run of bytes.
pub(super) struct Units<'a>(pub(super) &'a [u8]);

impl<'a> Units<'a> {
    /// The next unit, `None` at the end.
    pub(super) fn next(&mut self) -> Result<Option<Unit<'a>>, Error> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let bits = &mut Bits::new(self.0);
        let forbidden = bits.flag()?;
        let kind = match bits.byte(4)? {
            1 => Kind::Sequence,
            // the header, and the same one again
            3 | 7 => Kind::FrameHeader,
            4 => Kind::TileGroup,
            6 => Kind::Frame,
            _ => Kind::Other,
        };
        let (extended, sized) = (bits.flag()?, bits.flag()?);
        if forbidden {
            return Err(Error::Damaged);
        }
        bits.skip(1);
        let mut layer = None;
        if extended {
            layer = Some(Layer {
                temporal: bits.byte(3)?,
                spatial: bits.byte(2)?,
            });
            bits.skip(3);
        }
        let size = if sized { Some(length(bits)?) } else { None };
        let rest = &self.0[bits.bytes()..];
        let size = size.unwrap_or(rest.len());
        let (content, rest) = rest.split_at_checked(size).ok_or(Error::Damaged)?;
        self.0 = rest;
        Ok(Some(Unit {
            kind,
            layer,
            content,
        }))
    }
}

/// A length, 7 bits in each byte, the lowest first.
fn length(bits: &mut Bits<'_>) -> Result<usize, Error> {
    let mut value = 0;
    for at in 0..8 {
        let more = bits.flag()?;
        value |= u64::from(bits.bits(7)?) << (7 * at);
        if !more {
            return usize::try_from(value).map_err(|_| Error::Damaged);
        }
    }
    Err(Error::Damaged)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn a_packet_is_cut_into_its_units() {
        // a delimiter, a sequence of 2 bytes, a frame without a size
        let mut units = Units(&[0x12, 0, 0x0A, 2, 7, 8, 0x30, 1, 2, 3]);
        let mut found = Vec::new();
        while let Some(unit) = units.next().unwrap() {
            found.push((unit.kind, unit.content));
        }
        assert_eq!(
            found,
            [
                (Kind::Other, &[][..]),
                (Kind::Sequence, &[7, 8]),
                (Kind::Frame, &[1, 2, 3])
            ]
        );
        assert!(Units(&[0x0A, 3, 7, 7]).next().is_err());
    }
}
