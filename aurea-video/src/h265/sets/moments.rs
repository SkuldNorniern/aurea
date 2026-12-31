//! Which references stay, by how far they are from a picture (7.3.7 and 7.4.8 of the specification).

use alloc::vec::Vec;

use crate::Error;
use crate::common::nal::Bits;

/// The most references a picture has.
const MOST: usize = 16;

/// Orders of references as steps from the picture's own, and whether it uses them. The next ones first.
#[derive(Clone, Debug, Default)]
pub(in crate::h265) struct Moments {
    pub(in crate::h265) before: Vec<(i32, bool)>,
    pub(in crate::h265) after: Vec<(i32, bool)>,
}

impl Moments {
    /// `others` are those of the sequence that are read. `is_own` tells that it is of a slice.
    pub(in crate::h265) fn read(
        bits: &mut Bits<'_>,
        others: &[Self],
        is_own: bool,
    ) -> Result<Self, Error> {
        if !others.is_empty() && bits.flag() {
            let back = if is_own { bits.long() as usize } else { 0 };
            let from = others.len().checked_sub(back.saturating_add(1));
            return Self::moved(bits, &others[from.ok_or(Error::Damaged)?]);
        }
        let counts = [bits.up_to(MOST as u32)?, bits.up_to(MOST as u32)?];
        let mut read = |count: u32, sign: i32| -> Result<Vec<_>, Error> {
            let mut step = 0;
            let steps = (0..count).map(|_| {
                step += sign * (bits.up_to((1 << 15) - 1)? as i32 + 1);
                Ok((step, bits.flag()))
            });
            steps.collect()
        };
        let moments = Self {
            before: read(counts[0], -1)?,
            after: read(counts[1], 1)?,
        };
        moments.checked()
    }

    /// Those of another picture, seen from this one.
    fn moved(bits: &mut Bits<'_>, from: &Self) -> Result<Self, Error> {
        let is_back = bits.flag();
        let by = bits.up_to((1 << 15) - 1)? as i32 + 1;
        let by = if is_back { -by } else { by };
        let mut steps = Vec::new();
        // the other picture itself comes last
        let others = from.before.iter().chain(&from.after);
        for step in others.map(|other| other.0).chain([0]) {
            let is_used = bits.flag();
            if is_used || bits.flag() {
                steps.push((step + by, is_used));
            }
        }
        steps.sort_by_key(|step| step.0);
        let before = steps.iter().rev().filter(|step| step.0 < 0);
        let after = steps.iter().filter(|step| step.0 > 0);
        let moments = Self {
            before: before.copied().collect(),
            after: after.copied().collect(),
        };
        moments.checked()
    }

    fn checked(self) -> Result<Self, Error> {
        if self.before.len() + self.after.len() > MOST {
            return Err(Error::Damaged);
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::nal::Payload;

    #[test]
    fn moments_of_the_next_picture_are_those_of_the_last_one_moved() {
        let last = Moments {
            before: [(-1, true), (-3, true)].into(),
            after: [(2, true)].into(),
        };
        // moved by -1, then used, not used but there, not there, used
        let bits = [0b1111_0100, 0b1100_0000, 0, 0, 0, 0, 0, 0];
        let payload = Payload::new(&bits, 0).unwrap();
        let next = Moments::read(&mut payload.bits(), &[last], false).unwrap();
        assert_eq!(next.before, [(-1, true), (-2, true), (-4, false)]);
        assert!(next.after.is_empty());
    }
}
