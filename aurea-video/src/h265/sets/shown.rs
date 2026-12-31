//! What is told on how pictures are shown (annex E). Only colours are of use, but others follow.

use crate::common::nal::{Bits, Codes};

/// Reads all of it.
pub(super) fn read(bits: &mut Bits<'_>, layers: u32) -> Codes {
    let codes = Codes::read(bits);
    let codes = if bits.check().is_ok() {
        codes
    } else {
        Codes::default()
    };
    if bits.flag() {
        let _ = (bits.long(), bits.long());
    }
    bits.skip(3);
    if bits.flag() {
        skip(bits, 4);
    }
    if bits.flag() {
        bits.skip(64);
        if bits.flag() {
            bits.long();
        }
        if bits.flag() {
            buffers(bits, layers);
        }
    }
    if bits.flag() {
        bits.skip(3);
        skip(bits, 5);
    }
    codes
}

fn skip(bits: &mut Bits<'_>, values: u32) {
    for _ in 0..values {
        bits.long();
    }
}

/// How fast the stream comes.
fn buffers(bits: &mut Bits<'_>, layers: u32) {
    let kinds = [bits.flag(), bits.flag()]
        .into_iter()
        .filter(|&has| has)
        .count() as u32;
    let mut in_parts = false;
    if kinds > 0 {
        in_parts = bits.flag();
        bits.skip(if in_parts { 19 } else { 0 });
        bits.skip(8);
        bits.skip(if in_parts { 4 } else { 0 });
        bits.skip(15);
    }
    for _ in 0..=layers {
        let is_fixed = bits.flag() || bits.flag();
        let mut is_low = false;
        if is_fixed {
            bits.long();
        } else {
            is_low = bits.flag();
        }
        let count = if is_low { 1 } else { bits.long().min(31) + 1 };
        for _ in 0..kinds * count {
            skip(bits, if in_parts { 4 } else { 2 });
            bits.skip(1);
        }
    }
}
