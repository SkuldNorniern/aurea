//! JPEG: baseline and progressive Huffman-coded frames, any chroma subsampling, restart
//! intervals, greyscale, YCbCr and Adobe CMYK or YCCK, expanded to straight RGBA8. Arithmetic
//! coding and lossless frames are refused as unsupported.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless
)]

mod huffman;
mod idct;
mod lane;
mod output;
mod scan;

use crate::{Error, Limits, filled};
use alloc::vec::Vec;
use core::array;
use core::mem::take;
use huffman::{Bits, Huffman};
use idct::{idct, idct_flat, scaled};
use output::output;
use scan::{ScanParams, Tables};

/// Where the coefficient at each zigzag position is in a block, which has one column after the other.
const ZIGZAG: [usize; 64] = [
    0, 8, 1, 2, 9, 16, 24, 17, 10, 3, 4, 11, 18, 25, 32, 40, 33, 26, 19, 12, 5, 6, 13, 20, 27, 34,
    41, 48, 56, 49, 42, 35, 28, 21, 14, 7, 15, 22, 29, 36, 43, 50, 57, 58, 51, 44, 37, 30, 23, 31,
    38, 45, 52, 59, 60, 53, 46, 39, 47, 54, 61, 62, 55, 63,
];

struct Component {
    id: u8,
    h: usize,
    v: usize,
    quant: usize,
    /// Blocks per line and per column, padded to whole MCUs.
    blocks_w: usize,
    blocks_h: usize,
    /// Of a progressive frame, whose scans add to them. A baseline one has its samples at once.
    coefficients: Vec<i16>,
    /// Samples, a row after the other.
    plane: Vec<u8>,
    dc_table: usize,
    ac_table: usize,
    predictor: i32,
}

impl Component {
    fn stride(&self) -> usize {
        self.blocks_w * 8
    }

    /// Writes the samples of a block, whose coefficients are scaled. `flat` when only its first
    /// one is not 0.
    #[inline(always)]
    fn put(&mut self, (x, y): (usize, usize), block: &[i16; 64], flat: bool) {
        let stride = self.stride();
        let out = &mut self.plane[(y * stride + x) * 8..];
        if flat {
            idct_flat(block[0], out, stride);
        } else {
            idct(block, out, stride);
        }
    }

    /// Writes the samples of all blocks, and drops the coefficients.
    fn finish(&mut self, quant: &[u16; 64]) -> Result<(), Error> {
        self.plane = filled(self.blocks_w * self.blocks_h * 64, 0)?;
        let coefficients = take(&mut self.coefficients);
        for (at, block) in coefficients.as_chunks::<64>().0.iter().enumerate() {
            let flat = block[1..].iter().all(|&value| value == 0);
            let block = array::from_fn(|n| scaled(block[n].into(), quant[n]));
            self.put((at % self.blocks_w, at / self.blocks_w), &block, flat);
        }
        Ok(())
    }
}

struct Frame {
    width: usize,
    height: usize,
    progressive: bool,
    components: Vec<Component>,
    h_max: usize,
    v_max: usize,
    mcus_x: usize,
    mcus_y: usize,
}

/// The EXIF data of a JPEG, which lies before its first scan.
pub(crate) fn exif(bytes: &[u8]) -> Option<&[u8]> {
    let mut rest = bytes.get(2..)?;
    loop {
        rest = match rest {
            [0xFF, 0xFF, ..] => &rest[1..],
            [0xFF, 0xD9 | 0xDA, ..] => return None,
            [0xFF, marker, high, low, ..] => {
                let end = 2 + usize::from(u16::from_be_bytes([*high, *low]));
                let segment = rest.get(4..end)?;
                if *marker == 0xE1 && segment.starts_with(b"Exif\0\0") {
                    return Some(segment);
                }
                &rest[end..]
            }
            _ => return None,
        };
    }
}

#[allow(clippy::cognitive_complexity)]
pub(crate) fn decode(
    bytes: &[u8],
    limits: &Limits,
    rgba: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    if bytes.len() < 4 {
        return Err(Error::Damaged);
    }
    let mut quant = [[1u16; 64]; 4];
    let mut dc_tables: [Huffman; 4] = array::from_fn(|_| Huffman::undefined());
    let mut ac_tables: [Huffman; 4] = array::from_fn(|_| Huffman::undefined());
    let mut frame: Option<Frame> = None;
    let mut restart_interval = 0usize;
    let mut adobe_transform: Option<u8> = None;
    let mut at = 2;
    while at + 4 <= bytes.len() {
        if bytes[at] != 0xFF {
            at += 1;
            continue;
        }
        let marker = bytes[at + 1];
        if marker == 0xFF || marker == 0x00 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            at += if marker == 0xFF { 1 } else { 2 };
            continue;
        }
        if marker == 0xD9 {
            break;
        }
        let length = u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]) as usize;
        let start = at + 4;
        let end = (at + 2 + length).min(bytes.len());
        if length < 2 || start > end {
            return Err(Error::Damaged);
        }
        let segment = &bytes[start..end];
        match marker {
            0xDB => {
                let mut p = 0;
                while p < segment.len() {
                    let precision = segment[p] >> 4;
                    let id = usize::from(segment[p] & 3);
                    p += 1;
                    for &zigzag in &ZIGZAG {
                        let value = if precision == 0 {
                            let v = u16::from(*segment.get(p).ok_or(Error::Damaged)?);
                            p += 1;
                            v
                        } else {
                            let high = *segment.get(p).ok_or(Error::Damaged)?;
                            let low = *segment.get(p + 1).ok_or(Error::Damaged)?;
                            p += 2;
                            u16::from_be_bytes([high, low])
                        };
                        quant[id][zigzag] = value;
                    }
                }
            }
            0xC4 => {
                let mut p = 0;
                while p + 17 <= segment.len() {
                    let class = segment[p] >> 4;
                    let id = usize::from(segment[p] & 3);
                    let mut counts = [0u8; 16];
                    counts.copy_from_slice(&segment[p + 1..p + 17]);
                    let total: usize = counts.iter().map(|&c| usize::from(c)).sum();
                    p += 17;
                    let symbols = segment.get(p..p + total).ok_or(Error::Damaged)?.to_vec();
                    p += total;
                    if class == 0 && symbols.iter().any(|&s| s > 15) {
                        return Err(Error::Damaged);
                    }
                    let table = Huffman::new(&counts, symbols)?;
                    if class == 0 {
                        dc_tables[id] = table;
                    } else {
                        ac_tables[id] = table;
                    }
                }
            }
            0xDD => {
                restart_interval = u16::from_be_bytes([
                    *segment.first().ok_or(Error::Damaged)?,
                    *segment.get(1).ok_or(Error::Damaged)?,
                ]) as usize;
            }
            0xEE => {
                if segment.len() >= 12 && segment.starts_with(b"Adobe") {
                    adobe_transform = Some(segment[11]);
                }
            }
            0xC0..=0xC2 => {
                frame = Some(start_frame(segment, marker == 0xC2, limits)?);
            }
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return Err(Error::Unsupported),
            0xDA => {
                let frame = frame.as_mut().ok_or(Error::Damaged)?;
                let count = usize::from(*segment.first().ok_or(Error::Damaged)?);
                let mut scan = Vec::new();
                for c in 0..count {
                    let id = *segment.get(1 + c * 2).ok_or(Error::Damaged)?;
                    let tables = *segment.get(2 + c * 2).ok_or(Error::Damaged)?;
                    let index = frame
                        .components
                        .iter()
                        .position(|k| k.id == id)
                        .ok_or(Error::Damaged)?;
                    frame.components[index].dc_table = usize::from(tables >> 4) & 3;
                    frame.components[index].ac_table = usize::from(tables & 15) & 3;
                    scan.push(index);
                }
                let p = 1 + count * 2;
                let spectral_start = usize::from(*segment.get(p).ok_or(Error::Damaged)?);
                let spectral_end = usize::from(*segment.get(p + 1).ok_or(Error::Damaged)?).min(63);
                let approx = *segment.get(p + 2).ok_or(Error::Damaged)?;
                let params = ScanParams {
                    start: spectral_start,
                    end: spectral_end,
                    high: u32::from(approx >> 4),
                    low: u32::from(approx & 15),
                    progressive: frame.progressive,
                };
                for &index in &scan {
                    frame.components[index].predictor = 0;
                }
                let tables = Tables {
                    dc: &dc_tables,
                    ac: &ac_tables,
                    quant: &quant,
                };
                let mut bits = Bits::new(bytes, end);
                scan::decode_scan(frame, &scan, &params, &tables, &mut bits, restart_interval)?;
                at = bits.end();
                continue;
            }
            _ => {}
        }
        at = end;
    }
    let mut frame = frame.ok_or(Error::Damaged)?;
    if frame.progressive {
        for component in &mut frame.components {
            component.finish(&quant[component.quant])?;
        }
    }
    let (width, height) = (frame.width as u32, frame.height as u32);
    let len = limits.rgba_len(width, height)?;
    output(&frame, adobe_transform, len, rgba)?;
    Ok((width, height))
}

/// Reads a start-of-frame segment and reserves the storage it implies.
fn start_frame(segment: &[u8], progressive: bool, limits: &Limits) -> Result<Frame, Error> {
    if segment.len() < 6 {
        return Err(Error::Damaged);
    }
    let height = usize::from(u16::from_be_bytes([segment[1], segment[2]]));
    let width = usize::from(u16::from_be_bytes([segment[3], segment[4]]));
    let count = usize::from(segment[5]);
    limits.rgba_len(width as u32, height as u32)?;
    let mut components = Vec::new();
    for c in 0..count {
        let base = 6 + c * 3;
        let info = segment.get(base..base + 3).ok_or(Error::Damaged)?;
        let (h, v) = (usize::from(info[1] >> 4), usize::from(info[1] & 15));
        if h == 0 || v == 0 || h > 4 || v > 4 {
            return Err(Error::Damaged);
        }
        components.push(Component {
            id: info[0],
            h,
            v,
            quant: usize::from(info[2] & 3),
            blocks_w: 0,
            blocks_h: 0,
            coefficients: Vec::new(),
            plane: Vec::new(),
            dc_table: 0,
            ac_table: 0,
            predictor: 0,
        });
    }
    if components.is_empty() || components.len() > 4 {
        return Err(Error::Damaged);
    }
    let h_max = components.iter().map(|c| c.h).max().unwrap_or(1);
    let v_max = components.iter().map(|c| c.v).max().unwrap_or(1);
    let mcus_x = width.div_ceil(8 * h_max);
    let mcus_y = height.div_ceil(8 * v_max);
    // `rgba_len` capped the pixels, and this is at most four components over the MCU-padded
    // area, so it needs no cap of its own. `max_bytes` caps the file, not this.
    for component in &mut components {
        component.blocks_w = mcus_x * component.h;
        component.blocks_h = mcus_y * component.v;
        let size = component.blocks_w * component.blocks_h * 64;
        if progressive {
            component.coefficients = filled(size, 0)?;
        } else {
            // grey where no scan comes
            component.plane = filled(size, 128)?;
        }
    }
    Ok(Frame {
        width,
        height,
        progressive,
        components,
        h_max,
        v_max,
        mcus_x,
        mcus_y,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn a_frame_bigger_than_the_file_cap_still_starts() {
        // 64 x 64, three full-size components: 12288 coefficients against a 1000 byte file cap
        let mut sof = vec![8, 0, 64, 0, 64, 3];
        for id in 1..=3 {
            sof.extend([id, 0x11, 0]);
        }
        let limits = Limits {
            max_bytes: 1000,
            ..Limits::default()
        };
        let frame = start_frame(&sof, false, &limits).expect("frame");
        assert_eq!(frame.components.len(), 3);
    }
}
