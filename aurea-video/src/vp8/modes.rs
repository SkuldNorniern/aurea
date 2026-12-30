//! Macroblock headers: segment, skip flag, reference picture, prediction modes and motion vectors
//! (RFC 6386 sections 10, 11, 16 and 17).

use alloc::vec;
use alloc::vec::Vec;

use super::header::{Carried, Header, Probs, RefProbs};
use super::tables::{
    BMODE_PROBS, BMODE_TREE, KF_BMODE_PROBS, KF_UV_MODE_PROBS, KF_YMODE_PROBS, KF_YMODE_TREE,
    MB_SEGMENT_TREE, MODE_CONTEXTS, SHORT_MV_TREE, SPLIT_PROBS, SPLIT_TREE, SPLITS, SUB_MV_PROBS,
    UV_MODE_TREE, YMODE_TREE,
};
use crate::common::bool::BoolDecoder;

/// Whole-macroblock luma modes. `B_PRED` splits the macroblock into sixteen subblocks.
pub(super) const DC_PRED: u8 = 0;
pub(super) const V_PRED: u8 = 1;
pub(super) const H_PRED: u8 = 2;
pub(super) const TM_PRED: u8 = 3;
pub(super) const B_PRED: u8 = 4;

/// Subblock modes, in the order the bitstream numbers them.
const B_DC_PRED: u8 = 0;
const B_TM_PRED: u8 = 1;
const B_VE_PRED: u8 = 2;
const B_HE_PRED: u8 = 3;

/// A motion vector in quarter pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Mv {
    pub x: i16,
    pub y: i16,
}

impl Mv {
    fn plus(self, other: Self) -> Self {
        Self {
            x: self.x.saturating_add(other.x),
            y: self.y.saturating_add(other.y),
        }
    }

    fn flipped(self, flip: bool) -> Self {
        if flip {
            Self {
                x: self.x.saturating_neg(),
                y: self.y.saturating_neg(),
            }
        } else {
            self
        }
    }
}

/// How a macroblock is predicted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Motion {
    /// From its own picture, not another.
    #[default]
    Intra,
    /// From the same place in the reference picture.
    Zero,
    Whole,
    /// With a vector for each subblock.
    Split,
}

/// One macroblock's header.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct MbInfo {
    pub motion: Motion,
    /// 0 for intra, 1 last, 2 golden, 3 altref.
    pub reference: u8,
    /// The luma and chroma modes of an intra macroblock.
    pub y_mode: u8,
    pub uv_mode: u8,
    /// The subblock modes: the coded ones for `B_PRED`, otherwise the modes a whole-block mode
    /// implies, which is what the neighbours' contexts read.
    pub b_modes: [u8; 16],
    /// The vector of each subblock, zero in an intra macroblock.
    pub mvs: [Mv; 16],
    pub segment: u8,
    pub skip: bool,
    /// Whether any of the macroblock's blocks had a token: the loop filter treats the inner
    /// edges of such macroblocks.
    pub has_coeffs: bool,
}

impl MbInfo {
    /// Whether the luma DC values are in a block of their own.
    pub fn has_y2(&self) -> bool {
        self.motion != Motion::Split && self.y_mode != B_PRED
    }

    fn mv(&self) -> Mv {
        self.mvs[15]
    }
}

/// The macroblocks of a frame, with a row above and a column to the left that stay blank.
pub(super) struct Modes {
    mbs: Vec<MbInfo>,
    pub cols: usize,
    pub rows: usize,
}

impl Modes {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            mbs: vec![MbInfo::default(); (cols + 1) * (rows + 1)],
            cols,
            rows,
        }
    }

    fn index(&self, col: usize, row: usize) -> usize {
        (row + 1) * (self.cols + 1) + col + 1
    }

    pub fn at(&mut self, col: usize, row: usize) -> &mut MbInfo {
        let index = self.index(col, row);
        &mut self.mbs[index]
    }

    /// The macroblocks of `row`, left to right.
    pub fn row(&self, row: usize) -> &[MbInfo] {
        let start = self.index(0, row);
        &self.mbs[start..start + self.cols]
    }

    /// Reads the header of the macroblock at `(col, row)`.
    pub fn read(&mut self, header: &mut Header<'_>, carried: &Carried, col: usize, row: usize) {
        let index = self.index(col, row);
        let above = index - self.cols - 1;
        let near = Neighbours {
            above: &self.mbs[above],
            left: &self.mbs[index - 1],
            corner: &self.mbs[above - 1],
        };
        let reader = &mut header.modes;
        // a segment stays from frame to frame until the map is sent again
        let mut info = MbInfo {
            segment: self.mbs[index].segment,
            ..MbInfo::default()
        };
        let segmentation = &carried.segmentation;
        if segmentation.update_map {
            info.segment = reader.tree(&MB_SEGMENT_TREE, &segmentation.tree_probs);
        }
        info.skip = header.skip_prob.is_some_and(|prob| reader.get(prob));
        match header.ref_probs {
            None => key_modes(&mut info, reader, &near),
            Some(probs) if reader.get(probs.inter) => {
                info.reference = reference(reader, probs);
                let bounds = Bounds::new((col, row), (self.cols, self.rows));
                near.motion(&mut info, reader, carried, bounds);
            }
            Some(_) => inter_frame_modes(&mut info, reader, &carried.probs),
        }
        self.mbs[index] = info;
    }
}

fn reference(reader: &mut BoolDecoder<'_>, probs: RefProbs) -> u8 {
    if reader.get(probs.not_last) {
        2 + u8::from(reader.get(probs.altref))
    } else {
        1
    }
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

/// The modes of a macroblock in a key frame.
fn key_modes(info: &mut MbInfo, reader: &mut BoolDecoder<'_>, near: &Neighbours<'_>) {
    info.y_mode = reader.tree(&KF_YMODE_TREE, &KF_YMODE_PROBS);
    if info.y_mode == B_PRED {
        for i in 0..16 {
            let above = usize::from(if i < 4 {
                near.above.b_modes[i + 12]
            } else {
                info.b_modes[i - 4]
            });
            let left = usize::from(if i % 4 == 0 {
                near.left.b_modes[i + 3]
            } else {
                info.b_modes[i - 1]
            });
            info.b_modes[i] = reader.tree(&BMODE_TREE, &KF_BMODE_PROBS[above][left]);
        }
    } else {
        info.b_modes = [implied_b_mode(info.y_mode); 16];
    }
    info.uv_mode = reader.tree(&UV_MODE_TREE, &KF_UV_MODE_PROBS);
}

/// The modes of an intra macroblock in an inter frame.
fn inter_frame_modes(info: &mut MbInfo, reader: &mut BoolDecoder<'_>, probs: &Probs) {
    info.y_mode = reader.tree(&YMODE_TREE, &probs.y_mode);
    if info.y_mode == B_PRED {
        info.b_modes = [(); 16].map(|()| reader.tree(&BMODE_TREE, &BMODE_PROBS));
    }
    info.uv_mode = reader.tree(&UV_MODE_TREE, &probs.uv_mode);
}

/// How far a predicted vector may point: a macroblock past each side of the picture.
#[derive(Clone, Copy)]
struct Bounds {
    x: (i16, i16),
    y: (i16, i16),
}

impl Bounds {
    fn new((col, row): (usize, usize), (cols, rows): (usize, usize)) -> Self {
        // 64 quarter pixels a macroblock, 1024 macroblocks at most
        let steps = |mbs: usize| i16::try_from(mbs * 64).unwrap_or(i16::MAX);
        Self {
            x: (-steps(col + 1), steps(cols - col)),
            y: (-steps(row + 1), steps(rows - row)),
        }
    }

    fn clamp(self, mv: Mv) -> Mv {
        Mv {
            x: mv.x.clamp(self.x.0, self.x.1),
            y: mv.y.clamp(self.y.0, self.y.1),
        }
    }
}

struct Neighbours<'a> {
    above: &'a MbInfo,
    left: &'a MbInfo,
    corner: &'a MbInfo,
}

/// The vectors the neighbours suggest, and how much each case weighs.
struct Suggested {
    best: Mv,
    nearest: Mv,
    near: Mv,
    weights: [usize; 4],
}

impl Neighbours<'_> {
    /// Section 16.3.
    fn suggested(&self, reference: u8, sign_bias: &[bool; 4]) -> Suggested {
        let bias = sign_bias[usize::from(reference)];
        // the first is the zero vector
        let mut mvs = [Mv::default(); 4];
        let mut weights = [0; 4];
        let mut last = 0;
        for (mb, weight) in [(self.above, 2), (self.left, 2), (self.corner, 1)] {
            if mb.motion == Motion::Intra {
                continue;
            }
            if mb.mv() == Mv::default() {
                weights[0] += weight;
                continue;
            }
            let mv = mb
                .mv()
                .flipped(sign_bias[usize::from(mb.reference)] != bias);
            if last == 0 || mv != mvs[last] {
                last += 1;
                mvs[last] = mv;
            }
            weights[last] += weight;
        }
        if weights[3] > 0 && mvs[3] == mvs[1] {
            weights[1] += 1;
        }
        let split = |mb: &MbInfo| usize::from(mb.motion == Motion::Split);
        weights[3] = (split(self.above) + split(self.left)) * 2 + split(self.corner);
        if weights[2] > weights[1] {
            weights.swap(1, 2);
            mvs.swap(1, 2);
        }
        Suggested {
            best: mvs[usize::from(weights[1] >= weights[0])],
            nearest: mvs[1],
            near: mvs[2],
            weights,
        }
    }

    fn motion(
        &self,
        info: &mut MbInfo,
        reader: &mut BoolDecoder<'_>,
        carried: &Carried,
        bounds: Bounds,
    ) {
        let suggested = self.suggested(info.reference, &carried.sign_bias);
        let weights = suggested.weights;
        let likely =
            |reader: &mut BoolDecoder<'_>, i: usize| reader.get(MODE_CONTEXTS[weights[i]][i]);
        if !likely(reader, 0) {
            info.motion = Motion::Zero;
            return;
        }
        info.motion = Motion::Whole;
        let best = bounds.clamp(suggested.best);
        let mv = if !likely(reader, 1) {
            bounds.clamp(suggested.nearest)
        } else if !likely(reader, 2) {
            bounds.clamp(suggested.near)
        } else if !likely(reader, 3) {
            best.plus(read_mv(reader, &carried.probs.mv))
        } else {
            info.motion = Motion::Split;
            self.split(info, reader, &carried.probs.mv, best);
            return;
        };
        info.mvs = [mv; 16];
    }

    /// Reads a vector for each part of a split macroblock (section 16.4).
    fn split(
        &self,
        info: &mut MbInfo,
        reader: &mut BoolDecoder<'_>,
        probs: &[[u8; 19]; 2],
        best: Mv,
    ) {
        let parts = &SPLITS[usize::from(reader.tree(&SPLIT_TREE, &SPLIT_PROBS))];
        let mut next = 0;
        for block in 0..16 {
            // each part is read at its first subblock
            if parts[block] != next {
                continue;
            }
            let left = if block % 4 == 0 {
                self.left.mvs[block + 3]
            } else {
                info.mvs[block - 1]
            };
            let above = if block < 4 {
                self.above.mvs[block + 12]
            } else {
                info.mvs[block - 4]
            };
            let mv = read_sub_mv(reader, probs, (left, above), best);
            for (slot, part) in info.mvs.iter_mut().zip(parts) {
                if *part == next {
                    *slot = mv;
                }
            }
            next += 1;
        }
    }
}

fn read_sub_mv(
    reader: &mut BoolDecoder<'_>,
    probs: &[[u8; 19]; 2],
    (left, above): (Mv, Mv),
    best: Mv,
) -> Mv {
    let zero = Mv::default();
    let context = match (left == above, above == zero, left == zero) {
        (true, true, _) => 4,
        (true, false, _) => 3,
        (false, true, _) => 2,
        (false, false, true) => 1,
        (false, false, false) => 0,
    };
    let modes = &SUB_MV_PROBS[context];
    if !reader.get(modes[0]) {
        left
    } else if !reader.get(modes[1]) {
        above
    } else if !reader.get(modes[2]) {
        zero
    } else {
        best.plus(read_mv(reader, probs))
    }
}

fn read_mv(reader: &mut BoolDecoder<'_>, probs: &[[u8; 19]; 2]) -> Mv {
    let y = read_mv_part(reader, &probs[0]);
    let x = read_mv_part(reader, &probs[1]);
    Mv { x, y }
}

/// One component of a vector (section 17.2).
fn read_mv_part(reader: &mut BoolDecoder<'_>, probs: &[u8; 19]) -> i16 {
    let magnitude = if reader.get(probs[0]) {
        let long = &probs[9..];
        let mut value = 0;
        for bit in [0, 1, 2, 9, 8, 7, 6, 5, 4] {
            value |= i16::from(reader.get(long[bit])) << bit;
        }
        // without a higher bit it would have been short, so bit 3 is known to be set
        if value < 16 || reader.get(long[3]) {
            value |= 8;
        }
        value
    } else {
        i16::from(reader.tree(&SHORT_MV_TREE, &probs[2..9]))
    };
    if magnitude != 0 && reader.get(probs[1]) {
        -magnitude
    } else {
        magnitude
    }
}
