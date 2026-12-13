//! VP8: WebP's lossy bitstream, a key frame of intra-predicted macroblocks with DCT residuals
//! and a loop filter (RFC 6386).

mod bool;
mod filter;
mod header;
mod modes;
mod predict;
mod recon;
mod tokens;
mod transform;
mod yuv;

use crate::webp::wrap::Low;
use alloc::vec;
use alloc::vec::Vec;

use self::bool::BoolDecoder;
use self::modes::{B_PRED, MbInfo};
use self::tokens::Coeffs;
use crate::{Error, Limits, filled};

/// Decodes a VP8 key frame into straight RGBA8 in `pixels`, returning its size.
pub(crate) fn decode(
    frame: &[u8],
    limits: &Limits,
    pixels: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    let (header, mut modes_reader) = header::parse(frame)?;
    let (width, height) = (header.width.low_u32(), header.height.low_u32());
    limits.rgba_len(width, height)?;
    let mb_cols = header.width.div_ceil(16);
    let mb_rows = header.height.div_ceil(16);
    let factors = tokens::factors(&header.quant, &header.segmentation);
    let mut planes = recon::Planes::new(mb_cols, mb_rows)?;
    let mut mbs = filled(mb_cols * mb_rows, MbInfo::default())?;
    let mut above_context = vec![[0u8; 9]; mb_cols];
    // One decoder per token partition, carried across the rows that share it.
    let mut token_readers: Vec<BoolDecoder<'_>> = header
        .partitions
        .iter()
        .map(|p| BoolDecoder::new(p))
        .collect();
    let partitions = token_readers.len();
    for row in 0..mb_rows {
        let token_reader = &mut token_readers[row % partitions];
        let mut left_context = [0u8; 9];
        for col in 0..mb_cols {
            let info = modes::read_mb(
                &mut modes_reader,
                &header.segmentation,
                header.skip_enabled,
                header.skip_prob,
                &mbs,
                mb_cols,
                col,
                row,
            );
            mbs[row * mb_cols + col] = info;
            let mut coeffs: Coeffs = [0; 25 * 16];
            let has_y2 = info.y_mode != B_PRED;
            let above = &mut above_context[col];
            if info.skip {
                // A skipped macroblock has no tokens; the Y2 context is kept when it has no Y2.
                for k in 0..8 {
                    left_context[k] = 0;
                    above[k] = 0;
                }
                if has_y2 {
                    left_context[8] = 0;
                    above[8] = 0;
                }
            } else {
                mbs[row * mb_cols + col].has_coeffs = tokens::read_mb(
                    token_reader,
                    &header.coeff_probs,
                    &factors[usize::from(info.segment)],
                    has_y2,
                    &mut left_context,
                    above,
                    &mut coeffs,
                );
            }
            recon::macroblock(&mut planes, mb_cols, col, row, &info, &mut coeffs);
        }
    }
    filter::apply(
        &mut planes,
        &mbs,
        mb_cols,
        mb_rows,
        &header.filter,
        &header.segmentation,
    );
    yuv::to_rgba(&planes, header.width, header.height, pixels)?;
    Ok((header.width.low_u32(), header.height.low_u32()))
}
