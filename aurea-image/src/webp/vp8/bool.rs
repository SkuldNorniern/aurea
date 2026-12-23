//! The boolean entropy decoder that every VP8 partition is coded with (RFC 6386 section 7).

/// Reads bools coded at a probability of `prob / 256` of being zero. Reading past the end of the
/// partition yields zeros, as the reference decoder does.
pub(crate) struct BoolDecoder<'a> {
    input: &'a [u8],
    pos: usize,
    range: u32,
    value: u32,
    bit_count: u32,
}

impl<'a> BoolDecoder<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        let value = match data {
            [a, b, ..] => (u32::from(*a) << 8) | u32::from(*b),
            _ => 0,
        };
        Self {
            input: data,
            pos: data.len().min(2),
            range: 255,
            value,
            bit_count: 0,
        }
    }

    /// The next bool, coded at probability `prob` of being zero.
    pub(crate) fn get(&mut self, prob: u8) -> bool {
        let split = 1 + (((self.range - 1) * u32::from(prob)) >> 8);
        let big_split = split << 8;
        let bit = if self.value >= big_split {
            self.range -= split;
            self.value -= big_split;
            true
        } else {
            self.range = split;
            false
        };
        while self.range < 128 {
            self.value <<= 1;
            self.range <<= 1;
            self.bit_count += 1;
            if self.bit_count == 8 {
                self.bit_count = 0;
                if let Some(&byte) = self.input.get(self.pos) {
                    self.value |= u32::from(byte);
                    self.pos += 1;
                }
            }
        }
        bit
    }

    /// A bool at probability one half.
    pub(crate) fn flag(&mut self) -> bool {
        self.get(128)
    }

    /// An unsigned `bits`-bit number, most significant bit first.
    pub(crate) fn uint(&mut self, bits: u32) -> u32 {
        let mut value = 0;
        for _ in 0..bits {
            value = (value << 1) | u32::from(self.flag());
        }
        value
    }

    /// A `bits`-bit magnitude followed by a sign bit.
    pub(crate) fn signed(&mut self, bits: u32) -> i32 {
        let magnitude = self.uint(bits) as i32;
        if self.flag() { -magnitude } else { magnitude }
    }

    /// A flag, then a signed value of `bits` bits when the flag is set, else zero.
    pub(crate) fn optional_signed(&mut self, bits: u32) -> i32 {
        if self.flag() { self.signed(bits) } else { 0 }
    }

    /// The leaf a tree-coded value names. `tree` holds pairs of branch indices, where a
    /// non-positive entry is a leaf holding the negated value; `probs` holds one probability per
    /// pair.
    pub(crate) fn tree(&mut self, tree: &[i8], probs: &[u8]) -> usize {
        let mut index: i32 = 0;
        loop {
            // a branch index is never negative, and a leaf's value is `-index`
            let at = index.unsigned_abs() as usize;
            let bit = usize::from(self.get(probs[at >> 1]));
            index = i32::from(tree[at + bit]);
            if index <= 0 {
                return index.unsigned_abs() as usize;
            }
        }
    }
}
