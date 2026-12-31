//! DCT coefficient tokens: the probability-coded residuals of one macroblock, dequantized and
//! placed in zigzag order (RFC 6386 sections 13 and 14.1).

use super::header::{CoeffProbs, Quant, Segmentation};
use super::tables::{AC_QUANT, COEFF_BANDS, DC_QUANT, EXTRA_BITS, ZIGZAG};
use crate::common::bool::BoolDecoder;

/// Index of the Y2 block, which holds the luma DC values.
pub(super) const Y2_BLOCK: usize = 24;

/// Block types, the first index of the coefficient probabilities.
const Y_AFTER_Y2: usize = 0;
const Y2: usize = 1;
const CHROMA: usize = 2;
const Y_WITH_DC: usize = 3;

/// Which left and above context entry each block after the luma ones reads and writes. Entries 0
/// to 3 are luma, 4 and 5 U, 6 and 7 V, and 8 is Y2.
const CHROMA_CONTEXT: [(usize, usize); 8] = [
    (4, 4),
    (4, 5),
    (5, 4),
    (5, 5),
    (6, 6),
    (6, 7),
    (7, 6),
    (7, 7),
];

/// Whether the blocks beside had tokens.
pub(super) type Context = [u8; 9];

/// The coefficients of one macroblock: the sixteen luma blocks, the four U, the four V, then Y2.
pub(super) struct Coeffs {
    pub blocks: [[i16; 16]; 25],
    /// Where the tokens of each block end: 0 for a block of zeros, 1 for one with a DC only.
    pub ends: [u8; 25],
}

impl Coeffs {
    pub const EMPTY: Self = Self {
        blocks: [[0; 16]; 25],
        ends: [0; 25],
    };

    /// Clears the blocks that were written.
    pub fn clear(&mut self) {
        for (block, end) in self.blocks.iter_mut().zip(&mut self.ends) {
            if *end > 0 {
                *block = [0; 16];
                *end = 0;
            }
        }
    }
}

/// Dequantization factors for one segment: `[dc, ac]` for each block kind.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Factors {
    y1: [i32; 2],
    y2: [i32; 2],
    uv: [i32; 2],
}

/// The factors of every segment, from the frame's quantizer and the segment adjustments
/// (section 14.1).
pub(super) fn factors(quant: &Quant, segmentation: &Segmentation) -> [Factors; 4] {
    [0, 1, 2, 3].map(|segment| {
        let index = segmentation.quant(segment, quant.index);
        let dc = |delta: i32| i32::from(DC_QUANT[clamp_index(index + delta)]);
        let ac = |delta: i32| i32::from(AC_QUANT[clamp_index(index + delta)]);
        Factors {
            y1: [dc(quant.y1_dc), ac(0)],
            y2: [dc(quant.y2_dc) * 2, (ac(quant.y2_ac) * 155 / 100).max(8)],
            uv: [dc(quant.uv_dc).min(132), ac(quant.uv_ac)],
        }
    })
}

fn clamp_index(index: i32) -> usize {
    index.clamp(0, 127).unsigned_abs() as usize
}

/// Reads the tokens of one macroblock into `coeffs`, which must be clear. Returns whether any
/// block had a token.
pub(super) fn read(
    reader: &mut BoolDecoder<'_>,
    probs: &CoeffProbs,
    factors: &Factors,
    has_y2: bool,
    (left, above): (&mut Context, &mut Context),
    coeffs: &mut Coeffs,
) -> bool {
    let mut any = false;
    let mut block = |index: usize, kind: usize, factors: [i32; 2], (l, a): (usize, usize)| {
        let first = usize::from(kind == Y_AFTER_Y2);
        let context = usize::from(left[l] + above[a]);
        let out = &mut coeffs.blocks[index];
        let end = read_block(reader, &probs[kind], (first, context), factors, out);
        let had = usize::from(end) > first;
        left[l] = u8::from(had);
        above[a] = u8::from(had);
        coeffs.ends[index] = if had { end } else { 0 };
        any |= had;
    };
    let mut luma = Y_WITH_DC;
    if has_y2 {
        block(Y2_BLOCK, Y2, factors.y2, (8, 8));
        luma = Y_AFTER_Y2;
    }
    for index in 0..16 {
        block(index, luma, factors.y1, (index / 4, index % 4));
    }
    for (index, contexts) in CHROMA_CONTEXT.into_iter().enumerate() {
        block(16 + index, CHROMA, factors.uv, contexts);
    }
    any
}

/// Reads one block's tokens from position `first`, and gives the position after the last.
fn read_block(
    from: &mut BoolDecoder<'_>,
    probs: &[[[u8; 11]; 3]; 8],
    (first, context): (usize, usize),
    factors: [i32; 2],
    out: &mut [i16; 16],
) -> u8 {
    // its state stays out of memory
    let mut reader = *from;
    let end = read_all(&mut reader, probs, (first, context), factors, out);
    *from = reader;
    end
}

#[inline(always)]
fn read_all(
    reader: &mut BoolDecoder<'_>,
    probs: &[[[u8; 11]; 3]; 8],
    (first, context): (usize, usize),
    factors: [i32; 2],
    out: &mut [i16; 16],
) -> u8 {
    let mut at = first;
    let mut node = &probs[usize::from(COEFF_BANDS[at])][context];
    while reader.get(node[0]) {
        // a zero is never the last token, so the end is not asked for after one
        while !reader.get(node[1]) {
            at += 1;
            if at == 16 {
                return 16;
            }
            node = &probs[usize::from(COEFF_BANDS[at])][0];
        }
        let (value, context) = if reader.get(node[2]) {
            (read_large(reader, node), 2)
        } else {
            (1, 1)
        };
        let value = reader.with_sign(value);
        // wraps as the reference decoder's 16 bits do
        #[allow(clippy::cast_possible_truncation)]
        let coeff = (value * factors[usize::from(at > 0)]) as i16;
        out[usize::from(ZIGZAG[at])] = coeff;
        at += 1;
        if at == 16 {
            return 16;
        }
        node = &probs[usize::from(COEFF_BANDS[at])][context];
    }
    u8::try_from(at).unwrap_or(16)
}

/// The value of a token of 2 or more.
#[inline(always)]
fn read_large(reader: &mut BoolDecoder<'_>, node: &[u8; 11]) -> i32 {
    let bit = |reader: &mut BoolDecoder<'_>, prob: u8| i32::from(reader.get(prob));
    if !reader.get(node[3]) {
        return if reader.get(node[4]) {
            3 + bit(reader, node[5])
        } else {
            2
        };
    }
    if !reader.get(node[6]) {
        return if reader.get(node[7]) {
            7 + 2 * bit(reader, 165) + bit(reader, 145)
        } else {
            5 + bit(reader, 159)
        };
    }
    let high = usize::from(reader.get(node[8]));
    let category = 2 * high + usize::from(reader.get(node[9 + high]));
    let mut extra = 0;
    for prob in EXTRA_BITS[category] {
        extra = extra << 1 | bit(reader, *prob);
    }
    3 + (8 << category) + extra
}
