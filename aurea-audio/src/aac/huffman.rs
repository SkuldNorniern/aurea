//! Codes of one to 19 bits.

use crate::bits::Bits;

/// Codes up to this many bits are looked up at once.
const FAST: usize = 9;
const LONGEST: usize = 19;

pub(super) struct Book {
    /// For each start of `FAST` bits, the value and in the low four bits the length, 0 when longer.
    fast: [u16; 1 << FAST],
    /// For each length, its first code, how many there are, and where their values start.
    lengths: [(u32, u32, u32); LONGEST + 1],
    values: &'static [u16],
}

impl Book {
    /// `counts` tells how many codes have each length from 1 bit on, and `values` what they mean, in
    /// their order. A value takes 12 bits at most.
    // the casts keep values that fit, and there is no other way in a const
    #[allow(clippy::cast_possible_truncation)]
    pub(super) const fn new(counts: &[u16], values: &'static [u16]) -> Self {
        let mut fast = [0; 1 << FAST];
        let mut lengths = [(0, 0, 0); LONGEST + 1];
        let (mut len, mut code, mut start) = (1, 0_u32, 0_u32);
        while len <= counts.len() {
            code <<= 1;
            let count = counts[len - 1] as u32;
            lengths[len] = (code, count, start);
            if len <= FAST {
                let spread = 1 << (FAST - len);
                let mut at = code as usize * spread;
                while at < (code + count) as usize * spread {
                    let value = values[start as usize + at / spread - code as usize];
                    fast[at] = value << 4 | len as u16;
                    at += 1;
                }
            }
            code += count;
            start += count;
            len += 1;
        }
        Self {
            fast,
            lengths,
            values,
        }
    }

    #[inline(always)]
    pub(super) fn read(&self, bits: &mut Bits<'_>) -> u16 {
        let next = bits.peek();
        let entry = self.fast[(next >> (32 - FAST)) as usize];
        if entry & 15 != 0 {
            bits.skip(usize::from(entry & 15));
            return entry >> 4;
        }
        self.read_long(next, bits)
    }

    fn read_long(&self, next: u32, bits: &mut Bits<'_>) -> u16 {
        for len in FAST + 1..=LONGEST {
            let (first, count, start) = self.lengths[len];
            let at = (next >> (32 - len)).wrapping_sub(first);
            if at < count {
                bits.skip(len);
                return self.values[(start + at) as usize];
            }
        }
        // the books have a code for every start
        0
    }
}
