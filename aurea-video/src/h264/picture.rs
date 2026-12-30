//! Decoded pictures and what later ones take from them.

use alloc::sync::Arc;
use alloc::vec::Vec;

use super::sets::{Chroma, Sequence};
use super::slice::Part;
use crate::common::pack::{self, Packer};
use crate::common::picture::filled;
use crate::common::sample::{Picture, Sample};
use crate::frame::Planes;
use crate::{Error, Frame};

/// How far a block moves, in quarters of a sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(align(4))]
pub(super) struct Vector {
    pub(super) x: i16,
    pub(super) y: i16,
}

/// Where the blocks of a macroblock come from.
#[derive(Clone, Copy, Debug)]
pub(super) struct Motion {
    /// For each list and 4 by 4 samples, row by row.
    pub(super) vectors: [[Vector; 16]; 2],
    /// Numbers of the references of each 8 by 8, below 0 for none.
    pub(super) refs: [[i8; 4]; 2],
    /// [`Reference::id`] of them, 0 for none.
    pub(super) ids: [[u32; 4]; 2],
    /// Whether it is of one field of a frame.
    pub(super) is_field: bool,
}

impl Motion {
    pub(super) const NONE: Self = Self {
        vectors: [[Vector { x: 0, y: 0 }; 16]; 2],
        refs: [[-1; 4]; 2],
        ids: [[0; 4]; 2],
        is_field: false,
    };
}

/// A picture that others may be predicted from.
#[derive(Debug)]
pub(super) struct Kept {
    pub(super) id: u32,
    pub(super) picture: Picture,
    pub(super) motion: Arc<Vec<Motion>>,
    /// Whether it was stored as fields.
    pub(super) is_fields: bool,
    /// When the fields are shown.
    pub(super) orders: [i32; 2],
}

/// A picture in a list of references.
#[derive(Clone, Debug)]
pub(super) struct Reference {
    pub(super) kept: Arc<Kept>,
    pub(super) part: Part,
    pub(super) is_long: bool,
}

impl Reference {
    /// Tells it from others.
    pub(super) fn id(&self) -> u32 {
        self.kept.id << 2 | u32::from(self.part.fields())
    }
}

pub(super) fn order([top, bottom]: [i32; 2], part: Part) -> i32 {
    match part {
        Part::Frame => top.min(bottom),
        Part::Top => top,
        Part::Bottom => bottom,
    }
}

/// Samples for a picture of `sequence`.
pub(super) fn planes<S: Sample>(sequence: &Sequence) -> Result<Planes<S>, Error> {
    let (width, height) = (16 * sequence.columns, 16 * sequence.rows);
    let (across, down) = sequence.chroma.shifts();
    let mut planes = Planes::sized((width, height), (width >> across, height >> down))?;
    if sequence.chroma == Chroma::None {
        let grey = S::of(1 << (sequence.depth - 1));
        planes.u.fill(grey);
        planes.v.fill(grey);
    }
    Ok(planes)
}

/// The picture as players take it.
pub(super) fn show(picture: &Picture, sequence: &Sequence) -> Result<Frame, Error> {
    let frame = match picture {
        Picture::Bytes(planes) => {
            let is_same = sequence.chroma.shifts() == (1, 1) && sequence.depth == 8;
            if is_same && sequence.crop[0] == 0 && sequence.crop[2] == 0 {
                let (width, height) = sequence.size();
                Frame {
                    planes: Arc::clone(planes),
                    width,
                    height,
                    colors: Default::default(),
                }
            } else {
                packed(planes, sequence)?
            }
        }
        Picture::Deep(planes) => packed(planes, sequence)?,
    };
    Ok(frame.with_colors(sequence.colors()?))
}

fn packed<S: Sample>(planes: &Planes<S>, sequence: &Sequence) -> Result<Frame, Error> {
    let size = sequence.size();
    let (width, height) = (size.0 as usize, size.1 as usize);
    let (left, top) = (sequence.crop[0] as usize, sequence.crop[2] as usize);
    let is_deep = sequence.depth.max(sequence.chroma_depth) > 8;
    let packer = Packer::new(sequence.depth, 0, is_deep);
    let (samples, stride) = planes.plane(0);
    let rows = samples.chunks(stride).skip(top).map(|row| &row[left..]);
    let luma = packer.plane(rows, (width, height))?;
    let (across, down) = sequence.chroma.shifts();
    let chroma = |plane: usize| {
        let (samples, stride) = planes.plane(plane);
        let from = (width.div_ceil(1 << across), height.div_ceil(1 << down));
        let row = |y: usize| &samples[(y + (top >> down)) * stride + (left >> across)..][..from.0];
        let to = (width.div_ceil(2), height.div_ceil(2));
        let sums = (1 - across, 1 - down);
        let packer = Packer::new(sequence.chroma_depth, sums.0 + sums.1, is_deep);
        pack::halved(row, from, to, sums, &packer)
    };
    let planes: [Vec<u8>; 3] = [luma, chroma(1)?, chroma(2)?];
    let strides = (width * packer.bytes(), width.div_ceil(2) * packer.bytes());
    if is_deep {
        Frame::from_deep_planes(size, planes, strides)
    } else {
        Frame::from_planes(size, planes, strides)
    }
}

/// Motion for a picture of so many macroblocks.
pub(super) fn motion(count: usize) -> Result<Vec<Motion>, Error> {
    filled(count, Motion::NONE)
}
