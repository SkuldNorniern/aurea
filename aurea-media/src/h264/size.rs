//! The size of the pictures, from a sequence parameter set.

use alloc::vec::Vec;

/// The bits of a unit, without the bytes that keep it from looking like a mark. After the last
/// one they are 0.
struct Bits {
    bytes: Vec<u8>,
    at: usize,
    is_damaged: bool,
}

impl Bits {
    fn new(unit: &[u8]) -> Self {
        let mut bytes = Vec::with_capacity(unit.len());
        let mut zeros = 0;
        for &byte in unit {
            if zeros >= 2 && byte == 3 {
                zeros = 0;
                continue;
            }
            zeros = if byte == 0 { zeros + 1 } else { 0 };
            bytes.push(byte);
        }
        Self {
            bytes,
            at: 0,
            is_damaged: false,
        }
    }

    fn bit(&mut self) -> bool {
        let byte = self.bytes.get(self.at / 8);
        self.is_damaged |= byte.is_none();
        let bit = byte.is_some_and(|byte| byte >> (7 - self.at % 8) & 1 == 1);
        self.at += 1;
        bit
    }

    /// A number that takes more bits the larger it is.
    fn number(&mut self) -> u32 {
        let mut zeros = 0;
        while zeros < 32 && !self.bit() {
            zeros += 1;
        }
        if zeros == 32 {
            self.is_damaged = true;
            return 0;
        }
        let first = 1_u32 << zeros;
        first - 1 + (0..zeros).fold(0, |rest, _| rest << 1 | u32::from(self.bit()))
    }

    /// As [`number`](Self::number), for those that can be negative.
    fn signed(&mut self) -> i64 {
        let number = i64::from(self.number());
        if number % 2 == 0 {
            -number / 2
        } else {
            number / 2 + 1
        }
    }

    fn skip_numbers(&mut self, count: u32) {
        for _ in 0..count {
            self.number();
        }
    }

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
pub(super) fn read(set: &[u8]) -> Option<(u32, u32)> {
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
    let (mut sides, mut ends) = (0, 0);
    if bits.bit() {
        sides = bits.number().saturating_add(bits.number());
        ends = bits.number().saturating_add(bits.number());
    }
    let width = width.checked_sub(sides.saturating_mul(across))?;
    let height = height.checked_sub(ends.saturating_mul(down))?;
    (!bits.is_damaged).then_some((width, height))
}
