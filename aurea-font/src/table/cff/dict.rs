//! CFF DICT: operands then an operator, over and over. Only the operators the outlines need are
//! looked up; the rest are skipped.

use crate::data::Data;

/// Most operands one operator takes in a DICT.
const MAX_OPERANDS: usize = 48;

/// One operator and its operands.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    /// One byte operators as is, two byte ones `1200 + second byte`.
    pub op: u16,
    operands: [f64; MAX_OPERANDS],
    len: usize,
}

impl Entry {
    pub(crate) fn operands(&self) -> &[f64] {
        &self.operands[..self.len]
    }

    /// Operand `i` as a byte offset or count.
    pub(crate) fn usize(&self, i: usize) -> Option<usize> {
        let v = *self.operands().get(i)?;
        (v >= 0.0 && v <= f64::from(u32::MAX)).then(|| {
            // checked above to be non-negative and within u32; a fraction truncates
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let v = v as usize;
            v
        })
    }
}

/// The entries of a DICT, in order. A malformed operand ends it.
pub(crate) struct Dict<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Dict<'a> {
    pub(crate) fn new(data: Data<'a>) -> Self {
        Self {
            bytes: data.bytes(),
            at: 0,
        }
    }
}

impl Iterator for Dict<'_> {
    type Item = Entry;

    fn next(&mut self) -> Option<Entry> {
        let mut entry = Entry {
            op: 0,
            operands: [0.0; MAX_OPERANDS],
            len: 0,
        };
        loop {
            let b0 = *self.bytes.get(self.at)?;
            if b0 <= 21 {
                entry.op = if b0 == 12 {
                    self.at += 1;
                    1200 + u16::from(*self.bytes.get(self.at)?)
                } else {
                    u16::from(b0)
                };
                self.at += 1;
                return Some(entry);
            }
            let (value, next) = operand(self.bytes, self.at)?;
            if entry.len < MAX_OPERANDS {
                entry.operands[entry.len] = value;
                entry.len += 1;
            }
            self.at = next;
        }
    }
}

/// The number at `at` and where the next item starts.
fn operand(bytes: &[u8], at: usize) -> Option<(f64, usize)> {
    let b0 = *bytes.get(at)?;
    let byte = |k: usize| bytes.get(at + k).copied().map(i32::from);
    Some(match b0 {
        28 => (
            f64::from(i16::from_be_bytes([
                *bytes.get(at + 1)?,
                *bytes.get(at + 2)?,
            ])),
            at + 3,
        ),
        29 => {
            let v = i32::from_be_bytes(bytes.get(at + 1..at + 5)?.try_into().ok()?);
            (f64::from(v), at + 5)
        }
        30 => real(bytes, at + 1)?,
        32..=246 => (f64::from(i32::from(b0) - 139), at + 1),
        247..=250 => (
            f64::from((i32::from(b0) - 247) * 256 + byte(1)? + 108),
            at + 2,
        ),
        251..=254 => (
            f64::from(-(i32::from(b0) - 251) * 256 - byte(1)? - 108),
            at + 2,
        ),
        _ => return None,
    })
}

/// A real number, packed as decimal nibbles, and where the next item starts.
fn real(bytes: &[u8], mut at: usize) -> Option<(f64, usize)> {
    let (mut mantissa, mut scale, mut exponent) = (0f64, 0i32, 0i32);
    let (mut negative, mut fraction, mut in_exponent, mut exponent_negative) =
        (false, false, false, false);
    loop {
        let byte = *bytes.get(at)?;
        at += 1;
        for nibble in [byte >> 4, byte & 15] {
            match nibble {
                // pow10 stops at 64 factors, so a longer exponent changes nothing
                0..=9 if in_exponent => {
                    exponent = (exponent * 10 + i32::from(nibble)).min(9999);
                }
                0..=9 => {
                    mantissa = mantissa * 10.0 + f64::from(nibble);
                    if fraction {
                        scale -= 1;
                    }
                }
                0xa => fraction = true,
                0xb => in_exponent = true,
                0xc => (in_exponent, exponent_negative) = (true, true),
                0xe => negative = true,
                0xf => {
                    let exponent = if exponent_negative {
                        -exponent
                    } else {
                        exponent
                    };
                    let value = mantissa * pow10(scale + exponent);
                    return Some((if negative { -value } else { value }, at));
                }
                _ => {}
            }
        }
    }
}

fn pow10(n: i32) -> f64 {
    let mut value = 1.0;
    for _ in 0..n.unsigned_abs().min(64) {
        value *= 10.0;
    }
    if n < 0 { 1.0 / value } else { value }
}

#[cfg(test)]
mod tests {
    use super::real;

    #[test]
    fn a_real_with_a_huge_exponent_reads_as_the_largest_one() {
        // 1E99999999999, then 1E-99999999999, each ended by F
        let big = [0x1b, 0x99, 0x99, 0x99, 0x99, 0x99, 0x9f];
        let small = [0x1c, 0x99, 0x99, 0x99, 0x99, 0x99, 0x9f];
        assert_eq!(
            real(&big, 0).map(|(v, at)| (v > 1e63, at)),
            Some((true, big.len()))
        );
        assert_eq!(real(&small, 0).map(|(v, _)| v < 1e-63), Some(true));
    }
}
