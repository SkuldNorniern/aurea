//! The bits of a unit.

use alloc::vec::Vec;

/// The bits of a unit, without the bytes that keep it from looking like a mark. After the last
/// one they are 0.
pub(super) struct Bits {
    pub(super) bytes: Vec<u8>,
    pub(super) at: usize,
    pub(super) is_damaged: bool,
}

impl Bits {
    pub(super) fn new(unit: &[u8]) -> Self {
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

    pub(super) fn bit(&mut self) -> bool {
        let byte = self.bytes.get(self.at / 8);
        self.is_damaged |= byte.is_none();
        let bit = byte.is_some_and(|byte| byte >> (7 - self.at % 8) & 1 == 1);
        self.at += 1;
        bit
    }

    pub(super) fn bits(&mut self, count: u32) -> u32 {
        (0..count).fold(0, |bits, _| bits << 1 | u32::from(self.bit()))
    }

    /// A number that takes more bits the larger it is.
    pub(super) fn number(&mut self) -> u32 {
        let mut zeros = 0;
        while zeros < 32 && !self.bit() {
            zeros += 1;
        }
        if zeros == 32 {
            self.is_damaged = true;
            return 0;
        }
        let first = 1_u32 << zeros;
        first - 1 + self.bits(zeros)
    }

    /// As [`number`](Self::number), for those that can be negative.
    pub(super) fn signed(&mut self) -> i64 {
        let number = i64::from(self.number());
        if number % 2 == 0 {
            -number / 2
        } else {
            number / 2 + 1
        }
    }

    pub(super) fn skip_numbers(&mut self, count: u32) {
        for _ in 0..count {
            self.number();
        }
    }

    /// A size without what is cut off at each side, told in so many samples at once. It is the last
    /// to be read: `None` when more was read than there is.
    pub(super) fn cut(
        &mut self,
        (width, height): (u32, u32),
        (across, down): (u32, u32),
    ) -> Option<(u32, u32)> {
        let (mut sides, mut ends) = (0, 0);
        if self.bit() {
            sides = self.number().saturating_add(self.number());
            ends = self.number().saturating_add(self.number());
        }
        let width = width.checked_sub(sides.saturating_mul(across))?;
        let height = height.checked_sub(ends.saturating_mul(down))?;
        (!self.is_damaged).then_some((width, height))
    }
}
