//! AES with a key of 128 bits.

#[cfg(feature = "std")]
use alloc::vec::Vec;

#[cfg(feature = "std")]
use crate::Error;

const ROUNDS: usize = 10;

/// `a` times `b` in the field the cipher counts in.
const fn times(a: u8, b: u8) -> u8 {
    let (mut a, mut b, mut out) = (a, b, 0);
    while b != 0 {
        if b & 1 == 1 {
            out ^= a;
        }
        a = a << 1 ^ if a & 0x80 == 0 { 0 } else { 0x1B };
        b >>= 1;
    }
    out
}

/// What each byte is replaced with, and the way back.
const BOXES: ([u8; 256], [u8; 256]) = {
    let (mut there, mut back) = ([0; 256], [0; 256]);
    // 3 gives every number but 0 when multiplied by itself, and 0xF6 undoes it
    let (mut power, mut inverse) = (1_u8, 1_u8);
    let mut left = 255;
    while left > 0 {
        let x = inverse;
        let mixed =
            x ^ x.rotate_left(1) ^ x.rotate_left(2) ^ x.rotate_left(3) ^ x.rotate_left(4) ^ 0x63;
        there[power as usize] = mixed;
        back[mixed as usize] = power;
        power = times(power, 3);
        inverse = times(inverse, 0xF6);
        left -= 1;
    }
    there[0] = 0x63;
    back[0x63] = 0;
    (there, back)
};

/// What a byte adds to its column, replaced with that of a box and mixed at once. One for each row.
const fn mix(with: &[u8; 256], by: [u8; 4]) -> [[u32; 256]; 4] {
    let mut out = [[0; 256]; 4];
    let mut at = 0;
    while at < 256 {
        let x = with[at];
        let word = u32::from_be_bytes([
            times(x, by[0]),
            times(x, by[1]),
            times(x, by[2]),
            times(x, by[3]),
        ]);
        out[0][at] = word;
        out[1][at] = word.rotate_right(8);
        out[2][at] = word.rotate_right(16);
        out[3][at] = word.rotate_right(24);
        at += 1;
    }
    out
}

static THERE: [[u32; 256]; 4] = mix(&BOXES.0, [2, 1, 1, 3]);
static BACK: [[u32; 256]; 4] = mix(&BOXES.1, [14, 9, 13, 11]);

type Rounds = [[u32; 4]; ROUNDS + 1];

/// The keys of the rounds that a key gives.
#[derive(Clone)]
pub(crate) struct Aes {
    there: Rounds,
    /// From the last round to the first.
    back: Rounds,
}

impl Aes {
    pub(crate) fn new(key: [u8; 16]) -> Self {
        let mut words = [0; 4 * (ROUNDS + 1)];
        for (word, bytes) in words.iter_mut().zip(key.as_chunks().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        let mut round = 1;
        for at in 4..words.len() {
            let mut word = words[at - 1];
            if at % 4 == 0 {
                word = u32::from_be_bytes(replace(word.rotate_left(8), &BOXES.0));
                word ^= u32::from(round) << 24;
                round = times(round, 2);
            }
            words[at] = words[at - 4] ^ word;
        }
        let mut there = [[0; 4]; ROUNDS + 1];
        there.copy_from_slice(words.as_chunks().0);
        let mut back = there;
        back.reverse();
        for key in &mut back[1..ROUNDS] {
            *key = key.map(|word| {
                let [a, b, c, d] = replace(word, &BOXES.0).map(usize::from);
                BACK[0][a] ^ BACK[1][b] ^ BACK[2][c] ^ BACK[3][d]
            });
        }
        Self { there, back }
    }

    fn encrypt_block(&self, block: [u8; 16]) -> [u8; 16] {
        run(block, &self.there, &THERE, &BOXES.0, [0, 1, 2, 3])
    }

    fn decrypt_block(&self, block: [u8; 16]) -> [u8; 16] {
        run(block, &self.back, &BACK, &BOXES.1, [0, 3, 2, 1])
    }

    /// The numbers from `start` on.
    pub(super) fn count_from(&self, start: [u8; 16]) -> Counter<'_> {
        Counter {
            aes: self,
            next: start,
            mixed: [0; 16],
            used: 16,
        }
    }

    /// Decrypts the blocks of `data`, each mixed with the one before it.
    fn open_chain<'a>(&self, start: [u8; 16], blocks: impl Iterator<Item = &'a mut [u8; 16]>) {
        let mut last = start;
        for block in blocks {
            let next = *block;
            let mixed = u128::from_be_bytes(self.decrypt_block(next));
            *block = (mixed ^ u128::from_be_bytes(last)).to_be_bytes();
            last = next;
        }
    }

    /// Decrypts `sealed` blocks of `data` in place, leaves the `clear` ones after them, and so on.
    /// All are encrypted when `sealed` is 0. A last block that is not whole is clear.
    pub(super) fn open_pattern(
        &self,
        start: [u8; 16],
        data: &mut [u8],
        (sealed, clear): (usize, usize),
    ) {
        let blocks = data.as_chunks_mut::<16>().0;
        let (sealed, all) = if sealed == 0 {
            (1, 1)
        } else {
            (sealed, sealed + clear)
        };
        let is_sealed = |(at, _): &(usize, &mut [u8; 16])| at % all < sealed;
        let blocks = blocks.iter_mut().enumerate().filter(is_sealed);
        self.open_chain(start, blocks.map(|(_, block)| block));
    }

    /// Decrypts `data` in place, and takes off what fills its last block, as HLS encrypts a file.
    #[cfg(feature = "std")]
    pub(crate) fn decrypt(&self, start: [u8; 16], data: &mut Vec<u8>) -> Result<(), Error> {
        let (blocks, rest) = data.as_chunks_mut::<16>();
        if !rest.is_empty() {
            return Err(Error::Damaged);
        }
        self.open_chain(start, blocks.iter_mut());
        let filled = usize::from(data.last().copied().unwrap_or(0));
        if !(1..=16).contains(&filled) {
            return Err(Error::Damaged);
        }
        data.truncate(data.len() - filled);
        Ok(())
    }
}

/// Runs `block` through the rounds. `steps` tells how many columns further each row comes from.
fn run(
    block: [u8; 16],
    keys: &Rounds,
    tables: &[[u32; 256]; 4],
    last: &[u8; 256],
    steps: [usize; 4],
) -> [u8; 16] {
    let mut state = [0; 4];
    for ((word, bytes), key) in state.iter_mut().zip(block.as_chunks().0).zip(keys[0]) {
        *word = u32::from_be_bytes(*bytes) ^ key;
    }
    let bytes = |state: &[u32; 4], at: usize| {
        let [a, b, c, d] = steps.map(|step| state[(at + step) % 4].to_be_bytes());
        [a[0], b[1], c[2], d[3]]
    };
    for key in &keys[1..ROUNDS] {
        state = [0, 1, 2, 3].map(|at| {
            let [a, b, c, d] = bytes(&state, at).map(usize::from);
            tables[0][a] ^ tables[1][b] ^ tables[2][c] ^ tables[3][d] ^ key[at]
        });
    }
    let mut out = [0; 16];
    for (at, column) in out.as_chunks_mut().0.iter_mut().enumerate() {
        let word = replace(u32::from_be_bytes(bytes(&state, at)), last);
        *column = (u32::from_be_bytes(word) ^ keys[ROUNDS][at]).to_be_bytes();
    }
    out
}

/// Bytes that others are mixed with.
pub(super) struct Counter<'a> {
    aes: &'a Aes,
    next: [u8; 16],
    mixed: [u8; 16],
    /// How many of those are used.
    used: usize,
}

impl Counter<'_> {
    pub(super) fn mix(&mut self, data: &mut [u8]) {
        for byte in data {
            if self.used == 16 {
                self.mixed = self.aes.encrypt_block(self.next);
                self.used = 0;
                // only the last half counts
                let low = &mut self.next.as_chunks_mut::<8>().0[1];
                *low = u64::from_be_bytes(*low).wrapping_add(1).to_be_bytes();
            }
            *byte ^= self.mixed[self.used];
            self.used += 1;
        }
    }
}

fn replace(word: u32, with: &[u8; 256]) -> [u8; 4] {
    word.to_be_bytes().map(|byte| with[usize::from(byte)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_gives_the_example_of_the_standard_both_ways() {
        let key = 0x0001_0203_0405_0607_0809_0a0b_0c0d_0e0f_u128;
        let block = 0x69c4_e0d8_6a7b_0430_d8cd_b780_70b4_c55a_u128;
        let plain = 0x0011_2233_4455_6677_8899_aabb_ccdd_eeff_u128;
        let aes = Aes::new(key.to_be_bytes());
        assert_eq!(aes.decrypt_block(block.to_be_bytes()), plain.to_be_bytes());
        assert_eq!(aes.encrypt_block(plain.to_be_bytes()), block.to_be_bytes());
    }
}
