//! The arithmetic decoder (8.2 of the specification).
#![allow(clippy::cast_possible_truncation)]

/// Reads the values of a tile.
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
        while self.spare <= 40 {
            // zeros follow the end
            let byte = match self.data.split_first() {
                Some((&byte, rest)) => {
                    self.data = rest;
                    byte
                }
                None => 0,
            };
            self.window |= u64::from(!byte) << (40 - self.spare);
            self.spare += 8;
        }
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
    pub(super) fn read(&mut self, cdf: &mut [u16]) -> usize {
        let count = cdf.len() - 1;
        let value = (self.window >> TOP) as u32;
        let scale = self.range >> 8;
        let (mut high, mut low) = (self.range, 0);
        let mut symbol = 0;
        while symbol + 1 < count {
            let above = u32::from(ONE - cdf[symbol]) >> 6;
            low = ((scale * above) >> 1) + 4 * (count - symbol - 1) as u32;
            if value >= low {
                break;
            }
            high = low;
            low = 0;
            symbol += 1;
        }
        self.take(low, high);
        if self.adapts {
            adapt(cdf, symbol);
        }
        symbol
    }

    #[inline(always)]
    pub(super) fn flag(&mut self, cdf: &mut [u16; 3]) -> bool {
        self.read(cdf) == 1
    }

    /// A value of two that has the `chance` out of 32768 to be true. No statistics follow it.
    pub(super) fn chance(&mut self, chance: u16) -> bool {
        let low = (((self.range >> 8) * u32::from(chance >> 6)) >> 1) + 4;
        let value = (self.window >> TOP) as u32;
        if value >= low {
            self.take(low, self.range);
            false
        } else {
            self.take(0, low);
            true
        }
    }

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

#[inline(always)]
fn adapt(cdf: &mut [u16], symbol: usize) {
    let count = cdf.len() - 1;
    let (chances, seen) = cdf.split_at_mut(count);
    let speed = 3 + u32::from(seen[0] > 15) + u32::from(seen[0] > 31) + count.ilog2().min(2);
    for (at, chance) in chances[..count - 1].iter_mut().enumerate() {
        if at >= symbol {
            *chance += (ONE - *chance) >> speed;
        } else {
            *chance -= *chance >> speed;
        }
    }
    seen[0] += u16::from(seen[0] < 32);
}
