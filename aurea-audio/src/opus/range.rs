//! The range coder: symbols from the front of a frame, and plain bits from its end.

pub(super) struct Range<'a> {
    data: &'a [u8],
    /// Bytes taken from the front.
    front: usize,
    /// Bits taken from the end.
    back: usize,
    /// The last byte taken from the front, whose lowest bit is still to be used.
    held: u32,
    value: u32,
    width: u32,
    /// Bits taken in all, those in `value` included.
    taken: u32,
}

/// The number of bits up to the highest one.
pub(super) fn bits_of(x: u32) -> u32 {
    32 - x.leading_zeros()
}

impl<'a> Range<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        let held: u32 = data.first().copied().unwrap_or(0).into();
        let mut range = Self {
            data,
            front: 1,
            back: 0,
            held,
            value: 127 - (held >> 1),
            width: 128,
            taken: 9,
        };
        range.fill();
        range
    }

    fn fill(&mut self) {
        while self.width <= 1 << 23 {
            let next: u32 = self.data.get(self.front).copied().unwrap_or(0).into();
            self.front += 1;
            let byte = ((self.held << 8 | next) >> 1) & 255;
            self.held = next;
            self.value = ((self.value << 8) + (255 - byte)) & 0x7FFF_FFFF;
            self.width <<= 8;
            self.taken += 8;
        }
    }

    /// The place of the next symbol in `total`.
    fn place(&self, total: u32) -> u32 {
        let step = self.width / total;
        total - (self.value / step + 1).min(total)
    }

    /// Takes the symbol from `low` to `high` in `total`.
    fn take(&mut self, low: u32, high: u32, total: u32) {
        let step = self.width / total;
        let above = step * (total - high);
        self.value = self.value.wrapping_sub(above);
        self.width = if low > 0 {
            step * (high - low)
        } else {
            self.width - above
        };
        self.fill();
    }

    /// A symbol out of `total`, where `find` gives the start, the end and the meaning of the one at
    /// a place.
    pub(super) fn find<T>(&mut self, total: u32, find: impl FnOnce(u32) -> (u32, u32, T)) -> T {
        let (low, high, meaning) = find(self.place(total));
        self.take(low, high, total);
        meaning
    }

    /// The number of a symbol, from how often each is there. They add up to a power of two.
    pub(super) fn symbol(&mut self, shares: &[u8]) -> usize {
        let total = shares.iter().map(|share| u32::from(*share)).sum::<u32>();
        self.find(total.max(1), |place| {
            let mut low = 0;
            for (number, share) in shares.iter().enumerate() {
                let high = low + u32::from(*share);
                if place < high {
                    return (low, high, number);
                }
                low = high;
            }
            (0, 1, 0)
        })
    }

    /// Whether the one in `1 << shift` is there.
    pub(super) fn rare(&mut self, shift: u32) -> bool {
        let part = self.width >> shift;
        let rare = self.value < part;
        if rare {
            self.width = part;
        } else {
            self.value -= part;
            self.width -= part;
        }
        self.fill();
        rare
    }

    /// A number below `total`, all as likely.
    pub(super) fn even(&mut self, total: u32) -> u32 {
        let low_bits = bits_of(total - 1).saturating_sub(8);
        let high = self.find(((total - 1) >> low_bits) + 1, |place| {
            (place, place + 1, place)
        });
        if low_bits == 0 {
            return high;
        }
        (high << low_bits | self.plain(low_bits)).min(total - 1)
    }

    /// The next `count` plain bits, up to 24.
    pub(super) fn plain(&mut self, count: u32) -> u32 {
        let first = self.back / 8;
        let mut bits = 0;
        for at in 0..4 {
            let byte = self.data.len().checked_sub(first + at + 1);
            let byte = byte.map_or(0, |byte| self.data[byte]);
            bits |= u32::from(byte) << (8 * at);
        }
        let bits = bits >> (self.back % 8) & ((1 << count) - 1);
        self.back += count as usize;
        self.taken += count;
        bits
    }

    /// The bits there are.
    pub(super) fn size(&self) -> i32 {
        i32::try_from(self.data.len() * 8).unwrap_or(i32::MAX)
    }

    /// The bits used, rounded up.
    pub(super) fn used(&self) -> i32 {
        self.taken.cast_signed() - bits_of(self.width).cast_signed()
    }

    /// The eighths of a bit used, rounded up.
    pub(super) fn used_eighths(&self) -> i32 {
        let bits = bits_of(self.width);
        let mut rest = self.width >> (bits - 16);
        let mut eighths = bits;
        for _ in 0..3 {
            rest = (rest * rest) >> 15;
            let over = rest >> 16;
            eighths = eighths << 1 | over;
            rest >>= over;
        }
        (self.taken << 3).cast_signed() - eighths.cast_signed()
    }

    /// Whether more was read than there is.
    pub(super) fn is_over(&self) -> bool {
        self.used() > self.size()
    }

    /// Reads all that is left.
    pub(super) fn finish(&mut self) {
        let left = self.size() - self.used();
        self.taken = self.taken.saturating_add_signed(left);
    }

    /// Cuts `count` bytes off the end and gives them.
    pub(super) fn cut(&mut self, count: usize) -> &'a [u8] {
        let (kept, cut) = self.data.split_at(self.data.len().saturating_sub(count));
        self.data = kept;
        cut
    }

    /// Where the coder stands, which seeds the noise of the next frame.
    pub(super) fn state(&self) -> u32 {
        self.width
    }
}
