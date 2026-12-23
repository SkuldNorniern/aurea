//! AES with a key of 128 bits, the way back only, in CBC mode as HLS encrypts whole parts.

use alloc::vec::Vec;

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

/// What a byte adds to its column on the way back, replaced and mixed at once.
const MIXED: [[u8; 4]; 256] = {
    let mut out = [[0; 4]; 256];
    let mut at = 0;
    while at < 256 {
        let x = BOXES.1[at];
        out[at] = [times(x, 14), times(x, 9), times(x, 13), times(x, 11)];
        at += 1;
    }
    out
};

/// The same as numbers, turned for each row.
const TABLES: [[u32; 256]; 4] = {
    let mut out = [[0; 256]; 4];
    let mut at = 0;
    while at < 256 {
        let word = u32::from_be_bytes(MIXED[at]);
        out[0][at] = word;
        out[1][at] = word.rotate_right(8);
        out[2][at] = word.rotate_right(16);
        out[3][at] = word.rotate_right(24);
        at += 1;
    }
    out
};

pub(super) struct Aes {
    /// From the last round to the first.
    keys: [[u32; 4]; ROUNDS + 1],
}

impl Aes {
    pub(super) fn new(key: [u8; 16]) -> Self {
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
        let mut keys = [[0; 4]; ROUNDS + 1];
        for (key, words) in keys.iter_mut().zip(words.as_chunks().0.iter().rev()) {
            *key = *words;
        }
        for key in &mut keys[1..ROUNDS] {
            *key = key.map(|word| {
                let [a, b, c, d] = replace(word, &BOXES.0).map(usize::from);
                TABLES[0][a] ^ TABLES[1][b] ^ TABLES[2][c] ^ TABLES[3][d]
            });
        }
        Self { keys }
    }

    fn decrypt_block(&self, block: [u8; 16]) -> [u8; 16] {
        let mut state = [0; 4];
        for ((word, bytes), key) in state.iter_mut().zip(block.as_chunks().0).zip(self.keys[0]) {
            *word = u32::from_be_bytes(*bytes) ^ key;
        }
        // each row comes from a column further to the left
        let bytes = |state: &[u32; 4], at: usize| {
            [0, 3, 2, 1]
                .map(|step| state[(at + step) % 4])
                .map(u32::to_be_bytes)
        };
        for key in &self.keys[1..ROUNDS] {
            state = [0, 1, 2, 3].map(|at| {
                let [a, b, c, d] = bytes(&state, at);
                TABLES[0][usize::from(a[0])]
                    ^ TABLES[1][usize::from(b[1])]
                    ^ TABLES[2][usize::from(c[2])]
                    ^ TABLES[3][usize::from(d[3])]
                    ^ key[at]
            });
        }
        let mut out = [0; 16];
        for (at, column) in out.as_chunks_mut().0.iter_mut().enumerate() {
            let [a, b, c, d] = bytes(&state, at);
            let word = replace(u32::from_be_bytes([a[0], b[1], c[2], d[3]]), &BOXES.1);
            *column = (u32::from_be_bytes(word) ^ self.keys[ROUNDS][at]).to_be_bytes();
        }
        out
    }

    /// Decrypts `data` in place, and takes off what fills its last block.
    pub(super) fn decrypt(&self, start: [u8; 16], data: &mut Vec<u8>) -> Result<(), Error> {
        let mut last = start;
        let (blocks, rest) = data.as_chunks_mut::<16>();
        if !rest.is_empty() {
            return Err(Error::Damaged);
        }
        for block in blocks {
            let next = *block;
            let mixed = u128::from_be_bytes(self.decrypt_block(next));
            *block = (mixed ^ u128::from_be_bytes(last)).to_be_bytes();
            last = next;
        }
        let filled = usize::from(data.last().copied().unwrap_or(0));
        if !(1..=16).contains(&filled) {
            return Err(Error::Damaged);
        }
        data.truncate(data.len() - filled);
        Ok(())
    }
}

fn replace(word: u32, with: &[u8; 256]) -> [u8; 4] {
    word.to_be_bytes().map(|byte| with[usize::from(byte)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_undoes_the_example_of_the_standard() {
        let key = 0x0001_0203_0405_0607_0809_0a0b_0c0d_0e0f_u128;
        let block = 0x69c4_e0d8_6a7b_0430_d8cd_b780_70b4_c55a_u128;
        let plain = 0x0011_2233_4455_6677_8899_aabb_ccdd_eeff_u128;
        let aes = Aes::new(key.to_be_bytes());
        assert_eq!(aes.decrypt_block(block.to_be_bytes()), plain.to_be_bytes());
    }
}
