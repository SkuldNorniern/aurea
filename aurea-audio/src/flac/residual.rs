//! What is left of the samples after a prediction, in codes that are short for small numbers.

use crate::Error;
use crate::bits::Bits;

/// Reads what is left of the samples of `block` after the first `order`.
pub(super) fn read(bits: &mut Bits<'_>, order: usize, block: &mut [i32]) -> Result<(), Error> {
    let width = match bits.take(2) {
        0 => 4,
        1 => 5,
        _ => return Err(Error::Damaged),
    };
    let parts = 1 << bits.index(4);
    let len = block.len() / parts;
    if len * parts != block.len() || len < order {
        return Err(Error::Damaged);
    }
    let mut from = order;
    for part in 1..=parts {
        let low = bits.take(width);
        let part = &mut block[from..part * len];
        if low == (1 << width) - 1 {
            read_plain(bits, part);
        } else {
            read_codes(bits, low, part)?;
        }
        from += part.len();
    }
    bits.check()
}

fn read_plain(bits: &mut Bits<'_>, part: &mut [i32]) {
    let width = bits.take(5);
    if width == 0 {
        part.fill(0);
        return;
    }
    for left in part {
        *left = super::signed(bits, width);
    }
}

/// Reads codes of a count of zeros, a one, and `low` bits.
fn read_codes(bits: &mut Bits<'_>, low: u32, part: &mut [i32]) -> Result<(), Error> {
    for left in part {
        let next = bits.peek();
        let zeros = next.leading_zeros();
        let len = zeros + 1 + low;
        let code = if len <= 32 {
            bits.skip(len as usize);
            // the one is left out
            let rest = u64::from(next) >> (32 - len) & ((1 << low) - 1);
            zeros << low | u32::try_from(rest).unwrap_or(0)
        } else {
            read_long(bits, low)?
        };
        // the last bit is the sign
        *left = (code >> 1).cast_signed() ^ -(code & 1).cast_signed();
    }
    Ok(())
}

#[cold]
fn read_long(bits: &mut Bits<'_>, low: u32) -> Result<u32, Error> {
    let mut high = 0_u32;
    while bits.peek() == 0 {
        bits.skip(32);
        bits.check()?;
        high += 32;
    }
    let zeros = bits.peek().leading_zeros();
    bits.skip(zeros as usize + 1);
    let rest = if low == 0 { 0 } else { bits.take(low) };
    Ok((high + zeros).wrapping_shl(low) | rest)
}
