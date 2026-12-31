//! Values that were stored by how likely they are (9.3 of both specifications).

use crate::Error;

/// The next state of a context, after the less likely value and after the other one.
const NEXT: [[u8; 128]; 2] = {
    let mut next = [[0; 128]; 2];
    let mut state = 0;
    while state < 64 {
        let mut likely = 0;
        while likely < 2 {
            let at = 2 * state + likely;
            let more = if state < 62 { state + 1 } else { state };
            next[0][at] = (2 * more + likely) as u8;
            let turned = if state == 0 { 1 - likely } else { likely };
            next[1][at] = 2 * LESS[state] + turned as u8;
            likely += 1;
        }
        state += 1;
    }
    next
};

/// Reads values that were stored by how likely they are.
#[derive(Clone, Copy)]
pub(crate) struct Arithmetic<'a> {
    pub(crate) bytes: &'a [u8],
    at: usize,
    /// What was read, with `spare` bits more than the range has.
    value: u64,
    spare: i32,
    range: u32,
}

impl<'a> Arithmetic<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        let mut reader = Self {
            bytes,
            at: 0,
            value: 0,
            spare: -9,
            range: 510,
        };
        reader.fill();
        reader
    }

    #[inline(always)]
    fn fill(&mut self) {
        let next = self.bytes.get(self.at..).and_then(<[u8]>::first_chunk);
        self.value =
            self.value << 32 | u64::from(u32::from_be_bytes(next.copied().unwrap_or_default()));
        self.at += 4;
        self.spare += 32;
    }

    #[inline(always)]
    pub(crate) fn read(&mut self, context: &mut u8) -> bool {
        // no value takes more
        if self.spare < 8 {
            self.fill();
        }
        let state = usize::from(*context & 127);
        let part = u32::from(PARTS[state / 2][(self.range >> 6 & 3) as usize]);
        let rest = self.range - part;
        let limit = u64::from(rest) << self.spare;
        let is_less = self.value >= limit;
        self.range = if is_less { part } else { rest };
        self.value -= if is_less { limit } else { 0 };
        *context = NEXT[usize::from(is_less)][state];
        let shift = self.range.leading_zeros() - 23;
        self.range <<= shift;
        self.spare -= shift as i32;
        (state & 1 == 1) != is_less
    }

    /// A value that is as likely as the other.
    #[inline(always)]
    pub(crate) fn even(&mut self) -> bool {
        if self.spare < 8 {
            self.fill();
        }
        self.spare -= 1;
        let limit = u64::from(self.range) << self.spare;
        let is_above = self.value >= limit;
        self.value -= if is_above { limit } else { 0 };
        is_above
    }

    /// A value behind the first ones of a level or a vector, from the lowest of `bits` bits on.
    pub(crate) fn far(&mut self, mut bits: u32) -> Result<i32, Error> {
        let mut value = 0;
        while self.even() {
            value += 1 << bits;
            bits += 1;
            if bits > 24 {
                return Err(Error::Damaged);
            }
        }
        for bit in (0..bits).rev() {
            value += i32::from(self.even()) << bit;
        }
        Ok(value)
    }

    /// Makes the next even values bits of the stream.
    pub(crate) const fn align(&mut self) {
        self.range = 256;
    }

    /// Whether the slice, or this part of it, ends.
    pub(crate) fn end(&mut self) -> bool {
        if self.spare < 8 {
            self.fill();
        }
        self.range -= 2;
        let is_end = self.value >= u64::from(self.range) << self.spare;
        if !is_end {
            let shift = self.range.leading_zeros() - 23;
            self.range <<= shift;
            self.spare -= shift as i32;
        }
        is_end
    }

    /// Bytes that were read, the last one maybe in part.
    pub(crate) fn bytes(&self) -> usize {
        (8 * self.at)
            .saturating_sub(self.spare.max(0) as usize)
            .div_ceil(8)
    }
}

/// How a context starts, by the quantizer and what the specification has for it.
pub(crate) fn context(slope: i32, offset: i32, quantizer: i32) -> u8 {
    let value = ((slope * quantizer.clamp(0, 51)) >> 4) + offset;
    let value = value.clamp(1, 126);
    (if value < 64 {
        2 * (63 - value)
    } else {
        2 * (value - 64) + 1
    }) as u8
}

/// The part of the range for the less likely value, by state and by where the range is.
const PARTS: [[u8; 4]; 64] = [
    [128, 176, 208, 240],
    [128, 167, 197, 227],
    [128, 158, 187, 216],
    [123, 150, 178, 205],
    [116, 142, 169, 195],
    [111, 135, 160, 185],
    [105, 128, 152, 175],
    [100, 122, 144, 166],
    [95, 116, 137, 158],
    [90, 110, 130, 150],
    [85, 104, 123, 142],
    [81, 99, 117, 135],
    [77, 94, 111, 128],
    [73, 89, 105, 122],
    [69, 85, 100, 116],
    [66, 80, 95, 110],
    [62, 76, 90, 104],
    [59, 72, 86, 99],
    [56, 69, 81, 94],
    [53, 65, 77, 89],
    [51, 62, 73, 85],
    [48, 59, 69, 80],
    [46, 56, 66, 76],
    [43, 53, 63, 72],
    [41, 50, 59, 69],
    [39, 48, 56, 65],
    [37, 45, 54, 62],
    [35, 43, 51, 59],
    [33, 41, 48, 56],
    [32, 39, 46, 53],
    [30, 37, 43, 50],
    [29, 35, 41, 48],
    [27, 33, 39, 45],
    [26, 31, 37, 43],
    [24, 30, 35, 41],
    [23, 28, 33, 39],
    [22, 27, 32, 37],
    [21, 26, 30, 35],
    [20, 24, 29, 33],
    [19, 23, 27, 31],
    [18, 22, 26, 30],
    [17, 21, 25, 28],
    [16, 20, 23, 27],
    [15, 19, 22, 25],
    [14, 18, 21, 24],
    [14, 17, 20, 23],
    [13, 16, 19, 22],
    [12, 15, 18, 21],
    [12, 14, 17, 20],
    [11, 14, 16, 19],
    [11, 13, 15, 18],
    [10, 12, 15, 17],
    [10, 12, 14, 16],
    [9, 11, 13, 15],
    [9, 11, 12, 14],
    [8, 10, 12, 14],
    [8, 9, 11, 13],
    [7, 9, 11, 12],
    [7, 9, 10, 12],
    [7, 8, 10, 11],
    [6, 8, 9, 11],
    [6, 7, 9, 10],
    [6, 7, 8, 9],
    [2, 2, 2, 2],
];

/// The state after the less likely value.
const LESS: [u8; 64] = [
    0, 0, 1, 2, 2, 4, 4, 5, 6, 7, 8, 9, 9, 11, 11, 12, 13, 13, 15, 15, 16, 16, 18, 18, 19, 19, 21,
    21, 22, 22, 23, 24, 24, 25, 26, 26, 27, 27, 28, 29, 29, 30, 30, 30, 31, 32, 32, 33, 33, 33, 34,
    34, 35, 35, 35, 36, 36, 36, 37, 37, 37, 38, 38, 63,
];
