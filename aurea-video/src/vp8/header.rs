//! The frame tag, the first partition's header fields, and the token partition layout (RFC 6386
//! sections 9 and 19.2). Fields a frame omits keep their last value.

use alloc::vec::Vec;

use super::tables::{
    COEFF_UPDATE_PROBS, DEFAULT_COEFF_PROBS, MV_PROBS, MV_UPDATE_PROBS, UV_MODE_PROBS, YMODE_PROBS,
};
use crate::Error;
use crate::common::bool::BoolDecoder;

const START_CODE: [u8; 3] = [0x9D, 0x01, 0x2A];

/// The first bytes of a frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct Tag {
    pub key: bool,
    /// 0 to 3: the reconstruction filters.
    pub version: u8,
    pub shown: bool,
    first_len: usize,
    /// Width and height, in a key frame.
    pub size: Option<(u32, u32)>,
}

impl Tag {
    /// Reads the tag, and gives what follows it.
    pub fn read(data: &[u8]) -> Result<(Self, &[u8]), Error> {
        let (&[a, b, c], mut rest) = data.split_first_chunk().ok_or(Error::Damaged)?;
        let bits = u32::from_le_bytes([a, b, c, 0]);
        let key = a & 1 == 0;
        let mut size = None;
        if key {
            let (start, after) = rest.split_first_chunk::<7>().ok_or(Error::Damaged)?;
            // the two bits above each side only advise how to scale
            let width = u32::from(u16::from_le_bytes([start[3], start[4]]) & 0x3FFF);
            let height = u32::from(u16::from_le_bytes([start[5], start[6]]) & 0x3FFF);
            if start[..3] != START_CODE || width == 0 || height == 0 {
                return Err(Error::Damaged);
            }
            size = Some((width, height));
            rest = after;
        }
        let tag = Self {
            key,
            version: a >> 1 & 7,
            shown: a & 0x10 != 0,
            first_len: (bits >> 5) as usize,
            size,
        };
        Ok((tag, rest))
    }
}

/// Segment-based adjustments (section 9.3).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Segmentation {
    pub enabled: bool,
    pub update_map: bool,
    /// Segment values replace the frame's values instead of adding to them.
    absolute: bool,
    quant: [i32; 4],
    filter_level: [i32; 4],
    pub tree_probs: [u8; 3],
}

impl Segmentation {
    fn read(&mut self, reader: &mut BoolDecoder<'_>) {
        self.enabled = reader.flag();
        self.update_map = self.enabled && reader.flag();
        if !self.enabled {
            return;
        }
        if reader.flag() {
            self.absolute = reader.flag();
            self.quant = [(); 4].map(|()| reader.optional_signed(7));
            self.filter_level = [(); 4].map(|()| reader.optional_signed(6));
        }
        if self.update_map {
            self.tree_probs = [(); 3].map(|()| if reader.flag() { reader.byte(8) } else { 255 });
        }
    }

    fn adjusted(&self, value: i32, by: i32) -> i32 {
        match (self.enabled, self.absolute) {
            (false, _) => value,
            (true, true) => by,
            (true, false) => value + by,
        }
    }

    /// The quantizer index of `segment` in a frame of `index`.
    pub fn quant(&self, segment: usize, index: i32) -> i32 {
        self.adjusted(index, self.quant[segment])
    }

    /// The loop filter level of `segment` in a frame of `level`.
    pub fn filter_level(&self, segment: usize, level: i32) -> i32 {
        self.adjusted(level, self.filter_level[segment])
    }
}

/// The loop filter (section 9.4).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Filter {
    pub simple: bool,
    pub level: i32,
    pub sharpness: i32,
    pub deltas_enabled: bool,
    /// Adjustments by reference frame: intra, last, golden, altref.
    pub ref_delta: [i32; 4],
    /// Adjustments by mode: `B_PRED`, no motion, other motion, split.
    pub mode_delta: [i32; 4],
}

impl Filter {
    fn read(&mut self, reader: &mut BoolDecoder<'_>) {
        self.simple = reader.flag();
        self.level = i32::from(reader.byte(6));
        self.sharpness = i32::from(reader.byte(3));
        self.deltas_enabled = reader.flag();
        if self.deltas_enabled && reader.flag() {
            for delta in self.ref_delta.iter_mut().chain(&mut self.mode_delta) {
                if reader.flag() {
                    *delta = reader.signed(6);
                }
            }
        }
    }
}

/// The dequantization indices (section 9.6).
#[derive(Clone, Copy, Debug)]
pub(super) struct Quant {
    pub index: i32,
    pub y1_dc: i32,
    pub y2_dc: i32,
    pub y2_ac: i32,
    pub uv_dc: i32,
    pub uv_ac: i32,
}

impl Quant {
    fn read(reader: &mut BoolDecoder<'_>) -> Self {
        Self {
            index: i32::from(reader.byte(7)),
            y1_dc: reader.optional_signed(4),
            y2_dc: reader.optional_signed(4),
            y2_ac: reader.optional_signed(4),
            uv_dc: reader.optional_signed(4),
            uv_ac: reader.optional_signed(4),
        }
    }
}

/// Coefficient probabilities: `[block type][band][context][node]`.
pub(super) type CoeffProbs = [[[[u8; 11]; 3]; 8]; 4];

/// The probabilities a frame may keep for the ones after it.
#[derive(Clone, Debug)]
pub(super) struct Probs {
    pub coeff: CoeffProbs,
    pub mv: [[u8; 19]; 2],
    pub y_mode: [u8; 4],
    pub uv_mode: [u8; 3],
}

impl Probs {
    pub const DEFAULT: Self = Self {
        coeff: DEFAULT_COEFF_PROBS,
        mv: MV_PROBS,
        y_mode: YMODE_PROBS,
        uv_mode: UV_MODE_PROBS,
    };

    fn read_coeff(&mut self, reader: &mut BoolDecoder<'_>) {
        let probs = self.coeff.as_flattened_mut().as_flattened_mut();
        let updates = COEFF_UPDATE_PROBS.as_flattened().as_flattened();
        for (prob, update) in probs
            .as_flattened_mut()
            .iter_mut()
            .zip(updates.as_flattened())
        {
            if reader.get(*update) {
                *prob = reader.byte(8);
            }
        }
    }

    fn read_modes(&mut self, reader: &mut BoolDecoder<'_>) {
        if reader.flag() {
            self.y_mode = [(); 4].map(|()| reader.byte(8));
        }
        if reader.flag() {
            self.uv_mode = [(); 3].map(|()| reader.byte(8));
        }
        let probs = self.mv.as_flattened_mut().iter_mut();
        for (prob, update) in probs.zip(MV_UPDATE_PROBS.as_flattened()) {
            if reader.get(*update) {
                // never zero
                *prob = (reader.byte(7) << 1).max(1);
            }
        }
    }
}

/// Where a reference picture comes from once the frame is decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refresh {
    Keep,
    /// This frame.
    New,
    /// The last frame, as it was before this one.
    Last,
    /// The golden frame for the altref one, the altref frame for the golden one.
    Other,
}

impl Refresh {
    fn read(reader: &mut BoolDecoder<'_>) -> Self {
        match reader.byte(2) {
            1 => Self::Last,
            2 => Self::Other,
            _ => Self::Keep,
        }
    }
}

/// How the frame changes the reference pictures (section 9.7).
#[derive(Clone, Copy, Debug)]
pub(super) struct References {
    pub last: bool,
    pub golden: Refresh,
    pub altref: Refresh,
}

/// The probabilities that pick a macroblock's reference picture.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RefProbs {
    pub inter: u8,
    pub not_last: u8,
    pub altref: u8,
}

/// What the headers carry from one frame to the next.
#[derive(Clone, Debug)]
pub(super) struct Carried {
    pub segmentation: Segmentation,
    pub filter: Filter,
    pub probs: Probs,
    /// The probabilities to restore after this frame, when its own are for it alone.
    saved: Option<Probs>,
    /// Whether vectors into the reference picture point the other way: intra, last, golden, altref.
    pub sign_bias: [bool; 4],
}

impl Carried {
    pub const NEW: Self = Self {
        segmentation: Segmentation {
            enabled: false,
            update_map: false,
            absolute: false,
            quant: [0; 4],
            filter_level: [0; 4],
            tree_probs: [255; 3],
        },
        filter: Filter {
            simple: false,
            level: 0,
            sharpness: 0,
            deltas_enabled: false,
            ref_delta: [0; 4],
            mode_delta: [0; 4],
        },
        probs: Probs::DEFAULT,
        saved: None,
        sign_bias: [false; 4],
    };

    /// Restores the probabilities that were changed for one frame only.
    pub fn end_frame(&mut self) {
        if let Some(saved) = self.saved.take() {
            self.probs = saved;
        }
    }
}

/// The header fields that apply to this frame alone.
pub(super) struct Header<'a> {
    pub quant: Quant,
    pub references: References,
    /// The probability that a macroblock has tokens, when macroblocks carry that flag.
    pub skip_prob: Option<u8>,
    /// In an inter frame.
    pub ref_probs: Option<RefProbs>,
    /// The first partition, at the first macroblock's header.
    pub modes: BoolDecoder<'a>,
    /// The token partitions: macroblock row `r` reads partition `r % len`.
    pub tokens: Vec<BoolDecoder<'a>>,
}

impl<'a> Header<'a> {
    /// Reads what follows the tag, and updates `carried`.
    pub fn read(tag: Tag, data: &'a [u8], carried: &mut Carried) -> Result<Self, Error> {
        let (first, rest) = data.split_at_checked(tag.first_len).ok_or(Error::Damaged)?;
        let mut reader = BoolDecoder::new(first);
        if tag.key {
            // the colour space, and whether the samples need clamping, which is always done here
            reader.byte(2);
            *carried = Carried::NEW;
        }
        carried.segmentation.read(&mut reader);
        carried.filter.read(&mut reader);
        let tokens = partitions(1 << reader.byte(2), rest)?;
        let quant = Quant::read(&mut reader);
        let mut references = References {
            last: true,
            golden: Refresh::New,
            altref: Refresh::New,
        };
        if !tag.key {
            read_golden(&mut references, &mut carried.sign_bias, &mut reader);
        }
        carried.saved = (!reader.flag()).then(|| carried.probs.clone());
        if !tag.key {
            references.last = reader.flag();
        }
        carried.probs.read_coeff(&mut reader);
        let skip_prob = reader.flag().then(|| reader.byte(8));
        let ref_probs = (!tag.key).then(|| {
            let probs = RefProbs {
                inter: reader.byte(8),
                not_last: reader.byte(8),
                altref: reader.byte(8),
            };
            carried.probs.read_modes(&mut reader);
            probs
        });
        Ok(Self {
            quant,
            references,
            skip_prob,
            ref_probs,
            modes: reader,
            tokens,
        })
    }
}

fn read_golden(
    references: &mut References,
    sign_bias: &mut [bool; 4],
    reader: &mut BoolDecoder<'_>,
) {
    let (golden, altref) = (reader.flag(), reader.flag());
    if !golden {
        references.golden = Refresh::read(reader);
    }
    if !altref {
        references.altref = Refresh::read(reader);
    }
    sign_bias[2] = reader.flag();
    sign_bias[3] = reader.flag();
}

/// The token partitions. The sizes of all but the last are three bytes each, right after the
/// first partition.
fn partitions(count: usize, data: &[u8]) -> Result<Vec<BoolDecoder<'_>>, Error> {
    let (sizes, mut data) = data
        .split_at_checked(3 * (count - 1))
        .ok_or(Error::Damaged)?;
    let mut out = Vec::with_capacity(count);
    for size in sizes.as_chunks::<3>().0 {
        let size = u32::from_le_bytes([size[0], size[1], size[2], 0]) as usize;
        let (partition, rest) = data.split_at_checked(size).ok_or(Error::Damaged)?;
        out.push(BoolDecoder::new(partition));
        data = rest;
    }
    out.push(BoolDecoder::new(data));
    Ok(out)
}
