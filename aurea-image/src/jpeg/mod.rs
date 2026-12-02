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
mod scan;

use crate::{Error, Limits};
use alloc::vec::Vec;
use core::array;
use huffman::{Bits, Huffman};
use idct::{idct, to_byte};
use scan::{ScanParams, Tables};

/// Natural order index of each zigzag position.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

struct Component {
    id: u8,
    h: usize,
    v: usize,
    quant: usize,
    /// Blocks per line and per column, padded to whole MCUs.
    blocks_w: usize,
    blocks_h: usize,
    coefficients: Vec<i32>,
    dc_table: usize,
    ac_table: usize,
    predictor: i32,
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
    let frame = frame.ok_or(Error::Damaged)?;
    output(&frame, &quant, adobe_transform, limits, rgba)
}

/// Reads a start-of-frame segment and reserves the coefficient storage it implies.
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
        component
            .coefficients
            .try_reserve_exact(size)
            .map_err(|_| Error::TooLarge)?;
        component.coefficients.resize(size, 0);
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

#[allow(clippy::cognitive_complexity)]
fn output(
    frame: &Frame,
    quant: &[[u16; 64]; 4],
    adobe: Option<u8>,
    limits: &Limits,
    rgba: &mut Vec<u8>,
) -> Result<(u32, u32), Error> {
    let (width, height) = (frame.width, frame.height);
    let count = limits.rgba_len(width as u32, height as u32)?;
    let mut planes: Vec<(Vec<u8>, usize)> = Vec::new();
    for component in &frame.components {
        let stride = component.blocks_w * 8;
        let mut plane = Vec::new();
        plane
            .try_reserve_exact(stride * component.blocks_h * 8)
            .map_err(|_| Error::TooLarge)?;
        plane.resize(stride * component.blocks_h * 8, 0);
        let mut block = [0u8; 64];
        let q = &quant[component.quant];
        for by in 0..component.blocks_h {
            for bx in 0..component.blocks_w {
                let at = (by * component.blocks_w + bx) * 64;
                idct(&component.coefficients[at..at + 64], q, &mut block);
                for y in 0..8 {
                    let row = (by * 8 + y) * stride + bx * 8;
                    plane[row..row + 8].copy_from_slice(&block[y * 8..y * 8 + 8]);
                }
            }
        }
        planes.push((plane, stride));
    }
    rgba.clear();
    rgba.try_reserve_exact(count).map_err(|_| Error::TooLarge)?;
    rgba.resize(count, 255);
    let sample = |c: usize, x: usize, y: usize| -> f32 {
        let component = &frame.components[c];
        let (plane, stride) = &planes[c];
        if component.h == frame.h_max && component.v == frame.v_max {
            return f32::from(plane[y * stride + x]);
        }
        let rows = plane.len() / stride;
        let at = |px: f32, scale: f32, limit: usize| -> (usize, usize, f32) {
            let p = ((px + 0.5) * scale - 0.5).max(0.0);
            let lo = (p as usize).min(limit - 1);
            let hi = (lo + 1).min(limit - 1);
            (lo, hi, p - lo as f32)
        };
        let real_w = (frame.width * component.h)
            .div_ceil(frame.h_max)
            .max(1)
            .min(*stride);
        let real_h = (frame.height * component.v)
            .div_ceil(frame.v_max)
            .max(1)
            .min(rows);
        let (x0, x1, fx) = at(x as f32, component.h as f32 / frame.h_max as f32, real_w);
        let (y0, y1, fy) = at(y as f32, component.v as f32 / frame.v_max as f32, real_h);
        let get = |sx: usize, sy: usize| f32::from(plane[sy * stride + sx]);
        let top = get(x0, y0) * (1.0 - fx) + get(x1, y0) * fx;
        let bottom = get(x0, y1) * (1.0 - fx) + get(x1, y1) * fx;
        top * (1.0 - fy) + bottom * fy
    };
    let components = frame.components.len();
    let transform = adobe.unwrap_or(if components == 3 { 1 } else { 0 });
    for y in 0..height {
        for x in 0..width {
            let (r, g, b) = match components {
                1 | 2 => {
                    let v = sample(0, x, y);
                    (v, v, v)
                }
                3 if transform == 0 => (sample(0, x, y), sample(1, x, y), sample(2, x, y)),
                3 => ycc(sample(0, x, y), sample(1, x, y), sample(2, x, y)),
                _ => {
                    let (c, m, ye) = if transform == 2 {
                        ycc(sample(0, x, y), sample(1, x, y), sample(2, x, y))
                    } else {
                        (sample(0, x, y), sample(1, x, y), sample(2, x, y))
                    };
                    let k = sample(3, x, y);
                    (c * k / 255.0, m * k / 255.0, ye * k / 255.0)
                }
            };
            let at = (y * width + x) * 4;
            rgba[at] = to_byte(r);
            rgba[at + 1] = to_byte(g);
            rgba[at + 2] = to_byte(b);
        }
    }
    Ok((width as u32, height as u32))
}

fn ycc(y: f32, cb: f32, cr: f32) -> (f32, f32, f32) {
    let (cb, cr) = (cb - 128.0, cr - 128.0);
    (
        y + 1.402 * cr,
        y - 0.344_136 * cb - 0.714_136 * cr,
        y + 1.772 * cb,
    )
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
