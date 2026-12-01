//! Adler-32 (RFC 1950): `a` sums the bytes, `b` sums the running `a`, both mod 65521.
//!
//! Over a block of `n` bytes, `a` gains the bytes and `b` gains `n` times the old `a` plus each
//! byte weighted by how many sums it is in. The SIMD kernels take that shape a chunk at a time;
//! the scalar code is the reference and does what they leave over.

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[allow(unsafe_code)]
mod x86;

#[cfg(target_arch = "aarch64")]
#[allow(unsafe_code)]
mod aarch64;

const MOD: u32 = 65521;
/// The most bytes between reductions that can't overflow 32 bits.
const MAX_RUN: usize = 5552;

/// Adler-32 kept as the output grows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Adler {
    a: u32,
    b: u32,
}

impl Default for Adler {
    fn default() -> Self {
        Self { a: 1, b: 0 }
    }
}

impl Adler {
    pub(crate) fn update(&mut self, bytes: &[u8]) {
        #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
        let bytes = x86::update(self, bytes);
        #[cfg(target_arch = "aarch64")]
        let bytes = aarch64::update(self, bytes);
        self.scalar(bytes);
    }

    pub(crate) fn value(&self) -> u32 {
        self.b << 16 | self.a
    }

    /// 16 bytes at a time: a group's sums fit 16 bits.
    fn scalar(&mut self, bytes: &[u8]) {
        const WEIGHTS: [u16; 16] = [16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1];
        let (mut a, mut b) = (self.a, self.b);
        for run in bytes.chunks(MAX_RUN) {
            let (groups, rest) = run.as_chunks::<16>();
            for group in groups {
                let (mut sum, mut weighted) = (0u16, 0u16);
                for (&byte, weight) in group.iter().zip(WEIGHTS) {
                    sum += u16::from(byte);
                    weighted += weight * u16::from(byte);
                }
                b += 16 * a + u32::from(weighted);
                a += u32::from(sum);
            }
            for &byte in rest {
                a += u32::from(byte);
                b += a;
            }
            a %= MOD;
            b %= MOD;
        }
        (self.a, self.b) = (a, b);
    }

    /// Folds in a run a kernel summed: `len` bytes adding `sum` to `a`, `weighted` to `b`
    /// beyond `len` times the old `a`. All in u64, reduced once.
    #[cfg(any(
        all(target_arch = "x86_64", target_feature = "sse2"),
        target_arch = "aarch64"
    ))]
    #[allow(clippy::cast_possible_truncation)] // both are below 65521 after the reduction
    fn fold(&mut self, len: usize, sum: u64, weighted: u64) {
        let (a, b) = (u64::from(self.a), u64::from(self.b));
        let modulus = u64::from(MOD);
        let b = (b + len as u64 * a + weighted) % modulus;
        let a = (a + sum) % modulus;
        (self.a, self.b) = (a as u32, b as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::Adler;
    use alloc::vec::Vec;

    /// A byte at a time, the definition.
    fn plain(bytes: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in bytes {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        b << 16 | a
    }

    #[test]
    fn matches_the_reference() {
        let mut adler = Adler::default();
        adler.update(b"Wiki");
        adler.update(b"pedia");
        assert_eq!(adler.value(), 0x11e6_0398);
    }

    /// Every length and starting offset around the kernels' chunk sizes, and runs long enough
    /// to need reductions, give what the definition gives.
    #[test]
    fn every_length_and_offset_matches_the_definition() {
        let mut seed = 0x9e37_79b9_u32;
        let bytes: Vec<u8> = (0..40_000)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed.to_le_bytes()[0]
            })
            .collect();
        for offset in 0..33 {
            for len in (0..200).chain([5551, 5552, 5553, 11_104, 30_000]) {
                let slice = &bytes[offset..offset + len];
                let mut adler = Adler::default();
                adler.update(slice);
                assert_eq!(adler.value(), plain(slice), "offset {offset} length {len}");
            }
        }
        let ones = [0xffu8; 100_000];
        let mut adler = Adler::default();
        adler.update(&ones);
        assert_eq!(adler.value(), plain(&ones), "all 0xff");
    }
}
