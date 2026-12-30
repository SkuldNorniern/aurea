//! The arithmetic decoder (8.2 of the specification).
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use crate::common::lane::{Found, four};

/// Reads the values of a tile.
#[derive(Clone)]
pub(super) struct Symbols<'a> {
    data: &'a [u8],
    /// What the next value is told by in the highest 16 bits, those that follow below, each flipped.
    window: u64,
    /// Bits in the window beyond those 16.
    spare: i32,
    range: u32,
    /// Whether statistics follow what is read.
    adapts: bool,
}

const TOP: u32 = 48;
/// What a certain value has in the statistics.
const ONE: u16 = 1 << 15;

impl<'a> Symbols<'a> {
    pub(super) fn new(data: &'a [u8], adapts: bool) -> Self {
        let mut symbols = Self {
            data,
            window: 0,
            // the first bit is not in the data
            spare: -15,
            range: 1 << 15,
            adapts,
        };
        symbols.fill();
        symbols
    }

    #[inline(always)]
    fn fill(&mut self) {
        // whole bytes that there is room for, zeros after the end
        let count = ((48 - self.spare) / 8) as usize;
        let bytes = match self.data.first_chunk() {
            Some(&bytes) => u64::from_be_bytes(bytes),
            None => last_bytes(self.data),
        };
        self.data = &self.data[count.min(self.data.len())..];
        let bits = 8 * count as i32;
        self.window |= (!bytes >> (64 - bits)) << (48 - self.spare - bits);
        self.spare += bits;
    }

    /// Takes the part of the range from `low` up to `high`.
    #[inline(always)]
    fn take(&mut self, low: u32, high: u32) {
        self.window -= u64::from(low) << TOP;
        let range = high - low;
        let shift = range.leading_zeros() - 16;
        self.range = range << shift;
        self.window <<= shift;
        self.spare -= shift as i32;
        if self.spare < 0 {
            self.fill();
        }
    }

    /// A value with the statistics `cdf`: for each value the chance of it or a lower one, then how
    /// often one was read.
    #[inline(always)]
    pub(super) fn read<const N: usize>(&mut self, cdf: &mut [u16; N]) -> usize {
        self.read_in(cdf, &mut [0; N])
    }

    /// [`read`](Self::read) with statistics whose length is not known before.
    pub(super) fn read_any(&mut self, cdf: &mut [u16]) -> usize {
        self.read_in(cdf, &mut [0; 17][..cdf.len()])
    }

    /// [`read`](Self::read) for four values, which most coefficients are read by.
    #[inline(always)]
    pub(super) fn read_4(&mut self, cdf: &mut [u16; 5]) -> usize {
        let value = (self.window >> TOP) as u32;
        let found = four(cdf, self.range, value, self.adapts);
        self.take(found.low, found.high);
        found.symbol
    }

    /// Reads with room for where the parts of all values start.
    #[inline(always)]
    fn read_in(&mut self, cdf: &mut [u16], starts: &mut [u32]) -> usize {
        let value = (self.window >> TOP) as u32;
        let found = find(cdf, starts, self.range, value);
        self.take(found.low, found.high);
        if self.adapts {
            adapt(cdf, found.symbol);
        }
        found.symbol
    }

    #[inline(always)]
    pub(super) fn flag(&mut self, cdf: &mut [u16; 3]) -> bool {
        self.read(cdf) == 1
    }

    /// A value of two that has the `chance` out of 32768 to be true. No statistics follow it.
    #[inline]
    pub(super) fn chance(&mut self, chance: u16) -> bool {
        let low = (((self.range >> 8) * u32::from(chance >> 6)) >> 1) + 4;
        let is_true = ((self.window >> TOP) as u32) < low;
        let (from, to) = if is_true { (0, low) } else { (low, self.range) };
        self.take(from, to);
        is_true
    }

    #[inline]
    pub(super) fn bit(&mut self) -> bool {
        self.chance(ONE / 2)
    }

    /// `count` bits, the highest first.
    pub(super) fn bits(&mut self, count: u32) -> u32 {
        (0..count).fold(0, |value, _| value << 1 | u32::from(self.bit()))
    }

    /// A value below `end`, in as few bits as it takes.
    pub(super) fn below(&mut self, end: u32) -> u32 {
        let width = 32 - end.leading_zeros();
        let short = (1 << width) - end;
        let value = self.bits(width - 1);
        if value < short {
            return value;
        }
        (value << 1) - short + u32::from(self.bit())
    }
}

/// Fewer than 8 bytes, then zeros.
#[cold]
fn last_bytes(data: &[u8]) -> u64 {
    let mut bytes = [0; 8];
    bytes[..data.len()].copy_from_slice(data);
    u64::from_be_bytes(bytes)
}

/// Finds the value at `value` of the range, with room for where the parts of all start.
#[inline(always)]
pub(crate) fn find(cdf: &[u16], starts: &mut [u32], range: u32, value: u32) -> Found {
    let count = cdf.len() - 1;
    let scale = range >> 8;
    // the end of the first one before
    starts[0] = range;
    let mut symbol = 0;
    for at in 1..count {
        let above = u32::from(ONE - cdf[at - 1]) >> 6;
        let start = ((scale * above) >> 1) + 4 * (count - at) as u32;
        starts[at] = start;
        // counted without a branch, which could not be foreseen
        symbol += usize::from(value < start);
    }
    Found {
        symbol,
        low: starts[symbol + 1],
        high: starts[symbol],
    }
}

/// Moves the statistics towards a value that was read.
#[inline(always)]
pub(crate) fn adapt(cdf: &mut [u16], symbol: usize) {
    let count = cdf.len() - 1;
    let (chances, seen) = cdf.split_at_mut(count);
    let speed = 3 + u32::from(seen[0] > 15) + u32::from(seen[0] > 31) + count.ilog2().min(2);
    // what they move towards, so that both ways round down
    let top = i32::from(ONE) + 1 - (1 << speed);
    for (at, chance) in chances[..count - 1].iter_mut().enumerate() {
        // all bits from the symbol on, without a branch
        let mask = (symbol as i32 - at as i32 - 1) >> 31;
        let now = i32::from(*chance);
        *chance = (now - ((now - (top & mask)) >> speed)) as u16;
    }
    seen[0] += u16::from(seen[0] < 32);
}
