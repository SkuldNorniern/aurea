//! The VP8 key-frame header: the frame tag, the first partition's header fields, and the token
//! partition layout (RFC 6386 sections 9 and 19.2, read in the reference decoder's order).

use crate::webp::wrap::Low;
use alloc::boxed::Box;
use alloc::vec::Vec;

use super::super::vp8_tables::{COEFF_UPDATE_PROBS, DEFAULT_COEFF_PROBS};
use super::bool::BoolDecoder;
use crate::Error;

/// Segment-based adjustments (section 9.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Segmentation {
    pub enabled: bool,
    pub update_map: bool,
    /// Segment values replace the frame's values instead of adding to them.
    pub absolute: bool,
    pub quant: [i32; 4],
    pub filter_level: [i32; 4],
    pub tree_probs: [u8; 3],
}

/// The loop filter (section 9.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Filter {
    pub simple: bool,
    pub level: i32,
    pub sharpness: i32,
    pub deltas_enabled: bool,
    /// Adjustments by reference frame: intra, last, golden, altref. Only intra applies here.
    pub ref_delta: [i32; 4],
    /// Adjustments by mode: B_PRED, ZEROMV, other inter, split. Only B_PRED applies here.
    pub mode_delta: [i32; 4],
}

/// The dequantization indices (section 9.6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Quant {
    pub index: i32,
    pub y1_dc: i32,
    pub y2_dc: i32,
    pub y2_ac: i32,
    pub uv_dc: i32,
    pub uv_ac: i32,
}

/// Coefficient probabilities: `[block type][band][context][node]`.
pub(crate) type CoeffProbs = [[[[u8; 11]; 3]; 8]; 4];

/// Everything the first partition's header says, and where the rest of the frame is.
pub(crate) struct Header<'a> {
    pub width: usize,
    pub height: usize,
    pub segmentation: Segmentation,
    pub filter: Filter,
    pub quant: Quant,
    pub coeff_probs: Box<CoeffProbs>,
    pub skip_enabled: bool,
    pub skip_prob: u8,
    /// The token partitions, in order: macroblock row `r` reads partition `r % len`.
    pub partitions: Vec<&'a [u8]>,
}

const FRAME_TAG_SIZE: usize = 3;
const KEYFRAME_HEADER_SIZE: usize = 7;

/// Parses a key frame's headers. `frame` is the VP8 chunk payload. Returns the header, and the
/// first partition's decoder positioned at the first macroblock's header.
pub(crate) fn parse(frame: &[u8]) -> Result<(Header<'_>, BoolDecoder<'_>), Error> {
    if frame.len() < FRAME_TAG_SIZE + KEYFRAME_HEADER_SIZE {
        return Err(Error::Damaged);
    }
    let tag = u32::from(frame[0]) | (u32::from(frame[1]) << 8) | (u32::from(frame[2]) << 16);
    if tag & 1 != 0 {
        // Inter frames carry no still image.
        return Err(Error::Unsupported);
    }
    let first_size = ((tag >> 5) & 0x7FFFF) as usize;
    if frame[3..6] != [0x9D, 0x01, 0x2A] {
        return Err(Error::Damaged);
    }
    let width = usize::from(u16::from_le_bytes([frame[6], frame[7]]) & 0x3FFF);
    let height = usize::from(u16::from_le_bytes([frame[8], frame[9]]) & 0x3FFF);
    if width == 0 || height == 0 {
        return Err(Error::Damaged);
    }

    let body = &frame[FRAME_TAG_SIZE + KEYFRAME_HEADER_SIZE..];
    if body.len() < first_size {
        return Err(Error::Damaged);
    }
    let (first, rest) = body.split_at(first_size);
    let mut reader = BoolDecoder::new(first);

    // Colour space and clamping type: read, and not used by a decoder.
    let _ = reader.uint(2);

    let segmentation = read_segmentation(&mut reader);
    let filter = read_filter(&mut reader);
    let partitions = read_partitions(&mut reader, rest)?;
    let quant = read_quant(&mut reader);

    // A key frame's entropy state is reset to the defaults whatever its refresh flag says.
    let _refresh_entropy = reader.flag();
    let mut coeff_probs: Box<CoeffProbs> = Box::new(DEFAULT_COEFF_PROBS);
    for (i, block) in coeff_probs.iter_mut().enumerate() {
        for (j, band) in block.iter_mut().enumerate() {
            for (k, context) in band.iter_mut().enumerate() {
                for (l, prob) in context.iter_mut().enumerate() {
                    if reader.get(COEFF_UPDATE_PROBS[i][j][k][l]) {
                        *prob = reader.uint(8).low_u8();
                    }
                }
            }
        }
    }
    let skip_enabled = reader.flag();
    let skip_prob = if skip_enabled {
        reader.uint(8).low_u8()
    } else {
        0
    };

    Ok((
        Header {
            width,
            height,
            segmentation,
            filter,
            quant,
            coeff_probs,
            skip_enabled,
            skip_prob,
            partitions,
        },
        reader,
    ))
}

fn read_segmentation(reader: &mut BoolDecoder<'_>) -> Segmentation {
    let mut seg = Segmentation {
        enabled: reader.flag(),
        ..Segmentation::default()
    };
    if !seg.enabled {
        return seg;
    }
    seg.update_map = reader.flag();
    let update_data = reader.flag();
    if update_data {
        seg.absolute = reader.flag();
        for value in seg.quant.iter_mut() {
            *value = reader.optional_signed(7);
        }
        for value in seg.filter_level.iter_mut() {
            *value = reader.optional_signed(6);
        }
    }
    if seg.update_map {
        for prob in seg.tree_probs.iter_mut() {
            *prob = if reader.flag() {
                reader.uint(8).low_u8()
            } else {
                255
            };
        }
    }
    seg
}

fn read_filter(reader: &mut BoolDecoder<'_>) -> Filter {
    let mut filter = Filter {
        simple: reader.flag(),
        level: reader.uint(6) as i32,
        sharpness: reader.uint(3) as i32,
        ..Filter::default()
    };
    filter.deltas_enabled = reader.flag();
    if filter.deltas_enabled && reader.flag() {
        for delta in filter.ref_delta.iter_mut() {
            *delta = reader.optional_signed(6);
        }
        for delta in filter.mode_delta.iter_mut() {
            *delta = reader.optional_signed(6);
        }
    }
    filter
}

/// The partition count, then the partitions' sizes and data. The sizes of all but the last
/// partition are three bytes each, little-endian, right after the first partition.
fn read_partitions<'a>(
    reader: &mut BoolDecoder<'_>,
    data: &'a [u8],
) -> Result<Vec<&'a [u8]>, Error> {
    let count = 1usize << reader.uint(2);
    let table = 3 * (count - 1);
    if data.len() < table {
        return Err(Error::Damaged);
    }
    let (sizes, mut data) = data.split_at(table);
    let mut partitions = Vec::with_capacity(count);
    for index in 0..count {
        let size = if index + 1 < count {
            let s = &sizes[3 * index..3 * index + 3];
            usize::from(s[0]) | (usize::from(s[1]) << 8) | (usize::from(s[2]) << 16)
        } else {
            data.len()
        };
        if size > data.len() {
            return Err(Error::Damaged);
        }
        let (part, rest) = data.split_at(size);
        partitions.push(part);
        data = rest;
    }
    Ok(partitions)
}

fn read_quant(reader: &mut BoolDecoder<'_>) -> Quant {
    Quant {
        index: reader.uint(7) as i32,
        y1_dc: reader.optional_signed(4),
        y2_dc: reader.optional_signed(4),
        y2_ac: reader.optional_signed(4),
        uv_dc: reader.optional_signed(4),
        uv_ac: reader.optional_signed(4),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOSSY: &[u8] = include_bytes!("../../../tests/corpus/webp_lossy.webp");

    /// The VP8 chunk payload of the fixture: it starts after `RIFF....WEBPVP8 ....`.
    fn vp8_payload() -> &'static [u8] {
        &LOSSY[20..]
    }

    #[test]
    fn key_frame_header_gives_the_size_and_one_partition() {
        let (header, _) = parse(vp8_payload()).expect("parses");
        assert_eq!((header.width, header.height), (17, 13));
        assert_eq!(header.partitions.len(), 1);
        assert!(
            header.quant.index > 0 && header.quant.index < 128,
            "{:?}",
            header.quant
        );
    }

    #[test]
    fn inter_frames_are_not_still_images() {
        let mut data = vp8_payload().to_vec();
        data[0] |= 1;
        assert_eq!(parse(&data).err(), Some(Error::Unsupported));
    }

    #[test]
    fn a_truncated_first_partition_is_damaged() {
        let data = &vp8_payload()[..12];
        assert_eq!(parse(data).err(), Some(Error::Damaged));
    }
}
