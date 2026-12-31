//! The boolean entropy decoder that every VP8 partition is coded with (RFC 6386 section 7).

/// Reads bools coded at a probability of `prob / 256` of being zero. Reading past the end of the
/// partition yields zeros, as the reference decoder does.
#[derive(Clone, Copy)]
pub(crate) struct BoolDecoder<'a> {
    input: &'a [u8],
    /// `bits + 8` bits of the partition, the next ones at the top.
    value: u64,
    range: u32,
    /// Bits in `value` past the eight that `range` is compared with. Negative: time to refill.
    bits: i32,
}

impl<'a> BoolDecoder<'a> {
    pub fn new(input: &'a [u8]) -> Self {
        Self {
            input,
            value: 0,
            range: 255,
            bits: -8,
        }
    }

    #[inline]
    fn fill(&mut self) {
        if let Some((word, rest)) = self.input.split_first_chunk::<4>() {
            self.value = self.value << 32 | u64::from(u32::from_be_bytes(*word));
            self.bits += 32;
            self.input = rest;
            return;
        }
        let byte = match self.input.split_first() {
            Some((byte, rest)) => {
                self.input = rest;
                *byte
            }
            None => 0,
        };
        self.value = self.value << 8 | u64::from(byte);
        self.bits += 8;
    }

    /// The next bool, coded at probability `prob` of being zero.
    #[inline]
    pub fn get(&mut self, prob: u8) -> bool {
        if self.bits < 0 {
            self.fill();
        }
        let split = 1 + (((self.range - 1) * u32::from(prob)) >> 8);
        let big_split = u64::from(split) << self.bits;
        let bit = self.value >= big_split;
        if bit {
            self.range -= split;
            self.value -= big_split;
        } else {
            self.range = split;
        }
        // range is 1 to 255, and goes back to 128 or more
        let shift = self.range.leading_zeros() - 24;
        self.range <<= shift;
        self.bits -= shift.cast_signed();
        bit
    }

    /// A bool at probability one half.
    #[inline]
    pub fn flag(&mut self) -> bool {
        self.get(128)
    }

    /// `value`, or less than zero by as much when the next flag is set. Nobody can tell which, so it
    /// is no branch.
    #[inline(always)]
    pub fn with_sign(&mut self, value: i32) -> i32 {
        if self.bits < 0 {
            self.fill();
        }
        let split = (self.range + 1) >> 1;
        let big_split = u64::from(split) << self.bits;
        let is_less = u32::from(self.value >= big_split);
        let mask = is_less.wrapping_neg();
        self.value -= big_split & u64::from(is_less).wrapping_neg();
        self.range = split ^ (split ^ (self.range - split)) & mask;
        let shift = self.range.leading_zeros() - 24;
        self.range <<= shift;
        self.bits -= shift.cast_signed();
        let mask = mask.cast_signed();
        (value ^ mask) - mask
    }

    /// An unsigned number of up to eight bits, most significant bit first.
    pub fn byte(&mut self, bits: u32) -> u8 {
        (0..bits).fold(0, |value, _| value << 1 | u8::from(self.flag()))
    }

    /// A `bits`-bit magnitude followed by a sign bit.
    pub fn signed(&mut self, bits: u32) -> i32 {
        let magnitude = i32::from(self.byte(bits));
        if self.flag() { -magnitude } else { magnitude }
    }

    /// A flag, then a signed value of `bits` bits when the flag is set, else zero.
    pub fn optional_signed(&mut self, bits: u32) -> i32 {
        if self.flag() { self.signed(bits) } else { 0 }
    }

    /// The leaf a tree-coded value names. `tree` holds pairs of branch indices, where a
    /// non-positive entry is a leaf holding the negated value; `probs` holds one probability per
    /// pair.
    pub fn tree(&mut self, tree: &[i8], probs: &[u8]) -> u8 {
        let mut at = 0;
        loop {
            let next = tree[at + usize::from(self.get(probs[at >> 1]))];
            if next <= 0 {
                return next.unsigned_abs();
            }
            at = usize::from(next.unsigned_abs());
        }
    }
}
