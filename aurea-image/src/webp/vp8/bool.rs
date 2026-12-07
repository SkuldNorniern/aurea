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

#[cfg(test)]
pub(crate) mod encoder {
    use alloc::vec::Vec;

    /// The encoder of RFC 6386 section 7.3, used to make test input.
    pub(crate) struct Encoder {
        out: Vec<u8>,
        range: u32,
        bottom: u32,
        bit_count: i32,
    }

    impl Encoder {
        pub(crate) fn new() -> Self {
            Self {
                out: Vec::new(),
                range: 255,
                bottom: 0,
                bit_count: 24,
            }
        }

        fn add_one_to_output(&mut self) {
            let mut i = self.out.len();
            while i > 0 {
                i -= 1;
                if self.out[i] == 255 {
                    self.out[i] = 0;
                } else {
                    self.out[i] += 1;
                    return;
                }
            }
        }

        pub(crate) fn put(&mut self, prob: u8, bit: bool) {
            let split = 1 + (((self.range - 1) * u32::from(prob)) >> 8);
            if bit {
                self.bottom = self.bottom.wrapping_add(split);
                self.range -= split;
            } else {
                self.range = split;
            }
            while self.range < 128 {
                self.range <<= 1;
                if self.bottom & (1 << 31) != 0 {
                    self.add_one_to_output();
                }
                self.bottom <<= 1;
                self.bit_count -= 1;
                if self.bit_count == 0 {
                    self.out.push((self.bottom >> 24) as u8);
                    self.bottom &= (1 << 24) - 1;
                    self.bit_count = 8;
                }
            }
        }

        pub(crate) fn finish(mut self) -> Vec<u8> {
            let mut c = self.bit_count;
            let mut v = self.bottom;
            if c < 32 && v & (1 << (32 - c)) != 0 {
                self.add_one_to_output();
            }
            v <<= (c & 7).cast_unsigned();
            c >>= 3;
            while {
                c -= 1;
                c >= 0
            } {
                v <<= 8;
            }
            for _ in 0..4 {
                self.out.push((v >> 24) as u8);
                v <<= 8;
            }
            self.out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::encoder::Encoder;
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn decodes_what_the_reference_encoder_wrote() {
        let mut seed = 12345u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            seed >> 16
        };
        let mut symbols = Vec::new();
        for _ in 0..2000 {
            let prob = u8::try_from(next() % 255 + 1).expect("1 to 255");
            let bit = next() % 256 >= u32::from(prob);
            symbols.push((prob, bit));
        }
        let mut encoder = Encoder::new();
        for &(prob, bit) in &symbols {
            encoder.put(prob, bit);
        }
        let data = encoder.finish();
        let mut decoder = BoolDecoder::new(&data);
        for (i, &(prob, bit)) in symbols.iter().enumerate() {
            assert_eq!(decoder.get(prob), bit, "bool {i}");
        }
    }

    #[test]
    fn signed_values_carry_their_sign_bit() {
        let mut encoder = Encoder::new();
        // 4-bit magnitude 5, then sign 1 (negative), each at probability one half.
        for bit in [false, true, false, true, true] {
            encoder.put(128, bit);
        }
        let data = encoder.finish();
        assert_eq!(BoolDecoder::new(&data).signed(4), -5);
    }
}
