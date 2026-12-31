//! The units of H.264.

use super::Unit;
use super::bits::Bits;

/// What the unit `unit` is.
pub(super) fn kind(unit: &[u8]) -> Unit {
    let Some(first) = unit.first() else {
        return Unit::Nothing;
    };
    match first & 0x1F {
        kind @ 1..=5 => Unit::Slice {
            // the number of its first block is 0
            is_first: unit.get(1).is_some_and(|byte| byte & 0x80 != 0),
            is_key: kind == 5,
        },
        6 => Unit::Before,
        7 => Unit::Sequence,
        8 => Unit::Picture,
        9 => Unit::Mark,
        12 => Unit::Nothing,
        _ => Unit::After,
    }
}

impl Bits {
    /// Passes over a table of `count` weights.
    fn skip_weights(&mut self, count: u32) {
        let (mut last, mut next) = (8, 8);
        for _ in 0..count {
            if next != 0 {
                next = (last + self.signed()).rem_euclid(256);
            }
            last = if next == 0 { last } else { next };
        }
    }

    /// How colours are stored: 1 with half the width and height, 2 with half the width, 3 in full.
    fn chroma(&mut self, profile: u8) -> u32 {
        /// The profiles that tell it.
        const HIGH: [u8; 13] = [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135];
        if !HIGH.contains(&profile) {
            return 1;
        }
        let chroma = self.number();
        if chroma == 3 {
            self.bit();
        }
        self.skip_numbers(2);
        self.bit();
        let tables = if self.bit() { 8 } else { 0 };
        let tables = if chroma == 3 { tables / 2 * 3 } else { tables };
        for table in 0..tables {
            if self.bit() {
                self.skip_weights(if table < 6 { 16 } else { 64 });
            }
        }
        chroma
    }

    /// Passes over how pictures are counted.
    fn skip_order(&mut self) {
        self.number();
        match self.number() {
            0 => self.skip_numbers(1),
            1 => {
                self.bit();
                self.skip_numbers(2);
                let count = self.number().min(255);
                self.skip_numbers(count);
            }
            _ => {}
        }
    }
}

/// Width and height of the pictures of the sequence parameter set `set`.
pub(super) fn size(set: &[u8]) -> Option<(u32, u32)> {
    let mut bits = Bits::new(set.get(1..)?);
    let profile = *bits.bytes.first()?;
    // the profile, what it is limited to, and the level
    bits.at = 24;
    bits.number();
    let chroma = bits.chroma(profile);
    bits.skip_order();
    bits.number();
    bits.bit();
    let width = bits.number().saturating_add(1).saturating_mul(16);
    let height = bits.number().saturating_add(1);
    let fields = if bits.bit() { 1 } else { 2 };
    let height = height.saturating_mul(16 * fields);
    if fields == 2 {
        bits.bit();
    }
    bits.bit();
    let across = if matches!(chroma, 1 | 2) { 2 } else { 1 };
    let down = if chroma == 1 { 2 * fields } else { fields };
    bits.cut((width, height), (across, down))
}
