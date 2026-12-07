//! DCT coefficient tokens: the probability-coded residuals of one macroblock, dequantized and
//! placed in zigzag order (RFC 6386 sections 13 and 14.1).

use super::super::vp8_tables::{
    COEFF_BANDS, COEFF_TREE, PCAT1, PCAT2, PCAT3, PCAT4, PCAT5, PCAT6, ZIGZAG,
};
use super::bool::BoolDecoder;
use super::header::{CoeffProbs, Quant, Segmentation};
use crate::webp::wrap::Low;

/// Coefficients of one macroblock: 25 blocks of 16, the sixteen luma blocks, the four U, the
/// four V, then the Y2 block that holds the luma DC values.
pub(crate) type Coeffs = [i16; 25 * 16];

/// Index of the Y2 block in [`Coeffs`].
pub(crate) const Y2_BLOCK: usize = 24;

/// Block types, the first index of the coefficient probabilities.
const TYPE_Y_AFTER_Y2: usize = 0;
const TYPE_Y2: usize = 1;
const TYPE_CHROMA: usize = 2;
const TYPE_Y_WITH_DC: usize = 3;

/// Which left and above context entry each block reads and writes. Entries 0 to 3 are luma,
/// 4 and 5 U, 6 and 7 V, and 8 is Y2.
const LEFT_CONTEXT: [usize; 25] = [
    0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8,
];
const ABOVE_CONTEXT: [usize; 25] = [
    0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 0, 1, 2, 3, 4, 5, 4, 5, 6, 7, 6, 7, 8,
];

/// Dequantization factors for one segment: `[dc, ac]` for each block kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Factors {
    pub y1: [i32; 2],
    pub y2: [i32; 2],
    pub uv: [i32; 2],
}

/// The factors of every segment, from the frame's quantizer and the segment adjustments
/// (section 14.1).
pub(crate) fn factors(quant: &Quant, segmentation: &Segmentation) -> [Factors; 4] {
    let mut out = [Factors::default(); 4];
    for (segment, factors) in out.iter_mut().enumerate() {
        let mut q = quant.index;
        if segmentation.enabled {
            q = if segmentation.absolute {
                segmentation.quant[segment]
            } else {
                q + segmentation.quant[segment]
            };
        }
        let dc = |delta: i32| i32::from(super::super::vp8_tables::DC_QUANT[clamp_q(q + delta)]);
        let ac = |delta: i32| i32::from(super::super::vp8_tables::AC_QUANT[clamp_q(q + delta)]);
        factors.y1 = [dc(quant.y1_dc), ac(0)];
        factors.uv = [dc(quant.uv_dc).min(132), ac(quant.uv_ac)];
        factors.y2 = [dc(quant.y2_dc) * 2, (ac(quant.y2_ac) * 155 / 100).max(8)];
    }
    out
}

fn clamp_q(q: i32) -> usize {
    q.clamp(0, 127).unsigned_abs() as usize
}

/// Reads the tokens of one macroblock into `coeffs` (which must start zeroed). `left` and
/// `above` are the nonzero contexts, updated in place. Returns whether any block had a token.
pub(crate) fn read_mb(
    reader: &mut BoolDecoder<'_>,
    probs: &CoeffProbs,
    factors: &Factors,
    has_y2: bool,
    left: &mut [u8; 9],
    above: &mut [u8; 9],
    coeffs: &mut Coeffs,
) -> bool {
    let mut any = false;
    let (y_type, y_first) = if has_y2 {
        (TYPE_Y_AFTER_Y2, 1)
    } else {
        (TYPE_Y_WITH_DC, 0)
    };
    let mut blocks: [usize; 25] = [0; 25];
    let mut count = 0;
    if has_y2 {
        blocks[count] = Y2_BLOCK;
        count += 1;
    }
    for block in 0..16 {
        blocks[count] = block;
        count += 1;
    }
    for block in 16..24 {
        blocks[count] = block;
        count += 1;
    }
    for &block in &blocks[..count] {
        let (kind, first, block_factors) = if block == Y2_BLOCK {
            (TYPE_Y2, 0, factors.y2)
        } else if block < 16 {
            (y_type, y_first, factors.y1)
        } else {
            (TYPE_CHROMA, 0, factors.uv)
        };
        let ctx = usize::from(left[LEFT_CONTEXT[block]] + above[ABOVE_CONTEXT[block]]);
        let nonzero = read_block(
            reader,
            probs,
            kind,
            first,
            ctx,
            block_factors,
            &mut coeffs[block * 16..block * 16 + 16],
        );
        left[LEFT_CONTEXT[block]] = u8::from(nonzero);
        above[ABOVE_CONTEXT[block]] = u8::from(nonzero);
        any |= nonzero;
    }
    any
}

/// Reads one block's tokens. Returns whether any token came before the end of block.
fn read_block(
    reader: &mut BoolDecoder<'_>,
    probs: &CoeffProbs,
    kind: usize,
    first: usize,
    initial_ctx: usize,
    factors: [i32; 2],
    out: &mut [i16],
) -> bool {
    let mut c = first;
    let mut ctx = initial_ctx;
    // After a zero token the end-of-block branch is skipped: a zero is never the last token.
    let mut after_zero = false;
    while c < 16 {
        let node_probs = &probs[kind][usize::from(COEFF_BANDS[c])][ctx];
        if !after_zero && !reader.get(node_probs[0]) {
            break;
        }
        if !reader.get(node_probs[1]) {
            after_zero = true;
            ctx = 0;
            c += 1;
            continue;
        }
        after_zero = false;
        let token = read_token(reader, node_probs);
        let mut value = match token {
            1..=4 => i32::from(token.low_u8()),
            _ => extra_value(reader, token),
        };
        if reader.flag() {
            value = -value;
        }
        let factor = if c == 0 { factors[0] } else { factors[1] };
        out[usize::from(ZIGZAG[c])] = (value * factor).low_i16();
        ctx = if value.abs() == 1 { 1 } else { 2 };
        c += 1;
    }
    c != first
}

/// The token a tree walk from the node after "not zero" names: 1 to 4 for the small values,
/// 5 to 10 for the categories.
fn read_token(reader: &mut BoolDecoder<'_>, node_probs: &[u8; 11]) -> usize {
    let mut index: i32 = 4;
    loop {
        // a branch index is never negative, and a leaf's value is `-index`
        let at = index.unsigned_abs() as usize;
        let bit = usize::from(reader.get(node_probs[at >> 1]));
        index = i32::from(COEFF_TREE[at + bit]);
        if index <= 0 {
            return index.unsigned_abs() as usize;
        }
    }
}

/// The magnitude of a category token: its base value plus extra bits, most significant first,
/// each at its own probability.
fn extra_value(reader: &mut BoolDecoder<'_>, token: usize) -> i32 {
    let (base, probs): (i32, &[u8]) = match token {
        5 => (5, PCAT1),
        6 => (7, PCAT2),
        7 => (11, PCAT3),
        8 => (19, PCAT4),
        9 => (35, PCAT5),
        _ => (67, PCAT6),
    };
    let mut extra = 0;
    for &prob in probs {
        extra = (extra << 1) | i32::from(reader.get(prob));
    }
    base + extra
}

#[cfg(test)]
mod tests {
    use super::super::bool::encoder::Encoder;
    use super::*;
    use alloc::boxed::Box;

    /// Every probability one half, so the test can write tokens without a table.
    fn even_probs() -> Box<CoeffProbs> {
        Box::new([[[[128u8; 11]; 3]; 8]; 4])
    }

    fn factors_of(dc: i32, ac: i32) -> [i32; 2] {
        [dc, ac]
    }

    #[test]
    fn an_immediate_end_of_block_is_no_coefficients() {
        let mut encoder = Encoder::new();
        encoder.put(128, false);
        let data = encoder.finish();
        let mut reader = BoolDecoder::new(&data);
        let mut out = [0i16; 16];
        assert!(!read_block(
            &mut reader,
            &even_probs(),
            3,
            0,
            0,
            factors_of(1, 1),
            &mut out
        ));
        assert_eq!(out, [0i16; 16]);
    }

    #[test]
    fn a_one_is_dequantized_by_the_dc_factor_at_position_zero() {
        let mut encoder = Encoder::new();
        encoder.put(128, true); // not end of block
        encoder.put(128, true); // not zero
        encoder.put(128, false); // ONE
        encoder.put(128, false); // positive
        encoder.put(128, false); // end of block at position 1
        let data = encoder.finish();
        let mut reader = BoolDecoder::new(&data);
        let mut out = [0i16; 16];
        assert!(read_block(
            &mut reader,
            &even_probs(),
            3,
            0,
            0,
            factors_of(7, 3),
            &mut out
        ));
        assert_eq!(out[0], 7);
        assert!(out[1..].iter().all(|&v| v == 0));
    }

    #[test]
    fn a_category_one_token_reads_its_extra_bit_and_sign() {
        let mut encoder = Encoder::new();
        encoder.put(128, true); // not end of block
        encoder.put(128, true); // not zero
        encoder.put(128, true); // not ONE
        encoder.put(128, true); // node 6: not TWO..FOUR
        encoder.put(128, false); // node 12: category one or two
        encoder.put(128, false); // node 14: category one
        encoder.put(PCAT1[0], true); // extra bit: 5 + 1 = 6
        encoder.put(128, true); // negative
        encoder.put(128, false); // end of block
        let data = encoder.finish();
        let mut reader = BoolDecoder::new(&data);
        let mut out = [0i16; 16];
        read_block(
            &mut reader,
            &even_probs(),
            3,
            0,
            0,
            factors_of(2, 2),
            &mut out,
        );
        assert_eq!(out[0], -12);
    }
}
