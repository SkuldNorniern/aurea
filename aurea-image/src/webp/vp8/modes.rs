//! Key-frame macroblock headers: segment, skip flag, luma and chroma modes, and the 4x4 subblock
//! modes with their neighbour contexts (RFC 6386 sections 10, 11 and 19.3).

use super::super::vp8_tables::{
    BMODE_TREE, KF_BMODE_PROBS, KF_UV_MODE_PROBS, KF_YMODE_PROBS, KF_YMODE_TREE, MB_SEGMENT_TREE,
    UV_MODE_TREE,
};
use super::bool::BoolDecoder;
use super::header::Segmentation;
use crate::webp::wrap::Low;

/// Whole-macroblock luma modes. `B_PRED` splits the macroblock into sixteen subblocks.
pub(crate) const DC_PRED: u8 = 0;
pub(crate) const V_PRED: u8 = 1;
pub(crate) const H_PRED: u8 = 2;
pub(crate) const TM_PRED: u8 = 3;
pub(crate) const B_PRED: u8 = 4;

/// Subblock modes, in the order the bitstream numbers them.
pub(crate) const B_DC_PRED: u8 = 0;
pub(crate) const B_TM_PRED: u8 = 1;
pub(crate) const B_VE_PRED: u8 = 2;
pub(crate) const B_HE_PRED: u8 = 3;

/// What one macroblock's header says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MbInfo {
    pub y_mode: u8,
    pub uv_mode: u8,
    /// The subblock modes: the coded ones for `B_PRED`, otherwise the modes a whole-block mode
    /// implies, which is what the neighbours' contexts read.
    pub b_modes: [u8; 16],
    pub segment: u8,
    pub skip: bool,
    /// Whether any of the macroblock's blocks had a token: the loop filter treats the inner
    /// edges of such macroblocks.
    pub has_coeffs: bool,
}

/// The subblock mode a whole-macroblock luma mode stands for in neighbours' contexts.
fn implied_b_mode(y_mode: u8) -> u8 {
    match y_mode {
        V_PRED => B_VE_PRED,
        H_PRED => B_HE_PRED,
        TM_PRED => B_TM_PRED,
        _ => B_DC_PRED,
    }
}

/// Reads the header of the macroblock at `(col, row)`. `frame` is the macroblock row-major
/// array read so far; neighbours outside the frame count as DC predicted.
#[allow(clippy::too_many_arguments)] // the macroblock's neighbours, as RFC 6386 passes them
pub(crate) fn read_mb(
    reader: &mut BoolDecoder<'_>,
    segmentation: &Segmentation,
    skip_enabled: bool,
    skip_prob: u8,
    frame: &[MbInfo],
    mb_cols: usize,
    col: usize,
    row: usize,
) -> MbInfo {
    let mut info = MbInfo::default();
    if segmentation.update_map {
        info.segment = reader
            .tree(&MB_SEGMENT_TREE, &segmentation.tree_probs)
            .low_u8();
    }
    if skip_enabled {
        info.skip = reader.get(skip_prob);
    }
    info.y_mode = reader.tree(&KF_YMODE_TREE, &KF_YMODE_PROBS).low_u8();
    if info.y_mode == B_PRED {
        let above = (row > 0).then(|| frame[(row - 1) * mb_cols + col].b_modes);
        let left = (col > 0).then(|| frame[row * mb_cols + col - 1].b_modes);
        for i in 0..16 {
            let a = if i >= 4 {
                info.b_modes[i - 4]
            } else {
                above.map_or(B_DC_PRED, |modes| modes[i + 12])
            };
            let l = if i & 3 != 0 {
                info.b_modes[i - 1]
            } else {
                left.map_or(B_DC_PRED, |modes| modes[i + 3])
            };
            info.b_modes[i] = reader
                .tree(&BMODE_TREE, &KF_BMODE_PROBS[usize::from(a)][usize::from(l)])
                .low_u8();
        }
    } else {
        info.b_modes = [implied_b_mode(info.y_mode); 16];
    }
    info.uv_mode = reader.tree(&UV_MODE_TREE, &KF_UV_MODE_PROBS).low_u8();
    info
}
