//! A fast hasher for small keys that come from the app, not from outside: widget ids, glyph keys,
//! text being measured.

use core::hash::{BuildHasherDefault, Hasher};

const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

/// A fast hasher for keys the app makes itself. Hashes 8 bytes at a time.
///
/// ```
/// use aurea_foundation::FastBuild;
/// use std::collections::HashMap;
///
/// let mut names: HashMap<u32, &str, FastBuild> = HashMap::default();
/// names.insert(7, "seven");
/// assert_eq!(names.get(&7), Some(&"seven"));
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct FastHasher {
    hash: u64,
}

impl FastHasher {
    /// [`Hasher::finish`] with the bits mixed, so every input bit can reach the low bits. Use it
    /// when the value picks a slot by its low bits.
    ///
    /// ```
    /// use aurea_foundation::FastHasher;
    /// use std::hash::Hasher;
    ///
    /// let mut hasher = FastHasher::default();
    /// hasher.write_u32(7);
    /// assert_ne!(hasher.finish_mixed(), hasher.finish());
    /// ```
    #[inline]
    pub fn finish_mixed(&self) -> u64 {
        let x = (self.hash ^ (self.hash >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    }

    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(SEED);
    }
}

impl Hasher for FastHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.add(u64::from_le_bytes(*word));
        }
        let mut tail = [0u8; 8];
        tail[..rest.len()].copy_from_slice(rest);
        self.add(u64::from_le_bytes(tail) ^ ((rest.len() as u64) << 56));
    }

    #[inline]
    fn write_u8(&mut self, n: u8) {
        self.add(u64::from(n));
    }

    #[inline]
    fn write_u16(&mut self, n: u16) {
        self.add(u64::from(n));
    }

    #[inline]
    fn write_u32(&mut self, n: u32) {
        self.add(u64::from(n));
    }

    #[inline]
    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }

    #[inline]
    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

/// Builds [`FastHasher`]s, for `HashMap<K, V, FastBuild>`. Its `default()` makes an empty map.
pub type FastBuild = BuildHasherDefault<FastHasher>;

#[cfg(test)]
mod tests {
    use super::*;
    use core::hash::Hash;

    fn hash(value: impl Hash) -> u64 {
        let mut h = FastHasher::default();
        value.hash(&mut h);
        h.finish()
    }

    #[test]
    fn nearby_keys_hash_apart() {
        assert_ne!(hash(1u32), hash(2u32));
        assert_ne!(hash("ab"), hash("ba"));
        assert_ne!(hash(("a", "b")), hash(("ab", "")));
        assert_eq!(hash("same text"), hash("same text"));
    }
}
