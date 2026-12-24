//! Decoding of one scan: baseline into samples, or the four progressive passes (DC
//! first and refinement, AC first and refinement) with their end-of-band runs into coefficients.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless
)]

use super::huffman::{Bits, Huffman};
use super::idct::scaled;
use super::output::Painter;
use super::{Block, Frame, ZIGZAG};
use crate::Error;

pub(super) struct ScanParams {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) high: u32,
    pub(super) low: u32,
    pub(super) progressive: bool,
}

pub(super) struct Tables<'a> {
    pub(super) dc: &'a [Huffman; 4],
    pub(super) ac: &'a [Huffman; 4],
    pub(super) quant: &'a [[u16; 64]; 4],
}

/// Reads a scan. A `painter` paints the rows of a frame that has no other.
#[allow(clippy::cognitive_complexity)]
pub(super) fn decode_scan(
    frame: &mut Frame,
    scan: &[usize],
    params: &ScanParams,
    tables: &Tables<'_>,
    bits: &mut Bits<'_>,
    restart_interval: usize,
    mut painter: Option<&mut Painter<'_>>,
) -> Result<(), Error> {
    let mut eob_run = 0u32;
    let (units_x, units_y) = if scan.len() == 1 {
        let c = &frame.components[scan[0]];
        let w = (frame.width * c.h).div_ceil(frame.h_max).div_ceil(8);
        let h = (frame.height * c.v).div_ceil(frame.v_max).div_ceil(8);
        (w, h)
    } else {
        (frame.mcus_x, frame.mcus_y)
    };
    let mut done = 0usize;
    for uy in 0..units_y {
        for ux in 0..units_x {
            if restart_interval > 0 && done > 0 && done.is_multiple_of(restart_interval) {
                bits.restart();
                eob_run = 0;
                for &index in scan {
                    frame.components[index].predictor = 0;
                }
            }
            done += 1;
            for &index in scan {
                let component = &mut frame.components[index];
                let (blocks_h, blocks_v) = if scan.len() == 1 {
                    (1, 1)
                } else {
                    (component.h, component.v)
                };
                for by in 0..blocks_v {
                    for bx in 0..blocks_h {
                        let (block_x, block_y) = if scan.len() == 1 {
                            (ux, uy)
                        } else {
                            (ux * component.h + bx, uy * component.v + by)
                        };
                        let at = block_y * component.blocks_w + block_x;
                        let dc = &tables.dc[component.dc_table];
                        let ac = &tables.ac[component.ac_table];
                        let predictor = &mut component.predictor;
                        // a copy stays in registers
                        let mut own = bits.clone();
                        if !params.progressive {
                            let mut block = [0; 64];
                            let quant = &tables.quant[component.quant];
                            let tables = [dc, ac];
                            let flat =
                                decode_baseline(&mut block, tables, quant, &mut own, predictor)?;
                            *bits = own;
                            component.put((block_x, block_y), &block, flat);
                            continue;
                        }
                        let block = component.blocks.get_mut(at).ok_or(Error::Damaged)?;
                        if params.start == 0 {
                            decode_dc(block, dc, &mut own, predictor, params)?;
                        } else if params.high == 0 {
                            decode_ac_first(block, ac, &mut own, params, &mut eob_run)?;
                        } else {
                            decode_ac_refine(block, ac, &mut own, params, &mut eob_run)?;
                        }
                        *bits = own;
                    }
                }
            }
        }
        if let Some(painter) = &mut painter {
            for &index in scan {
                let component = &mut frame.components[index];
                let rows = if scan.len() == 1 { 1 } else { component.v };
                component.done = 8 * (uy + 1) * rows;
            }
            painter.paint(frame);
        }
    }
    Ok(())
}

/// Reads the coefficients and scales them. Gives whether only the first one is there.
#[inline(always)]
fn decode_baseline(
    block: &mut [i16; 64],
    [dc, ac]: [&Huffman; 2],
    quant: &[u16; 64],
    bits: &mut Bits<'_>,
    predictor: &mut i32,
) -> Result<bool, Error> {
    let t = u32::from(bits.decode(dc)?);
    *predictor = predictor.wrapping_add(bits.receive(t));
    block[0] = scaled((*predictor as i16).into(), quant[0]);
    let mut flat = true;
    let mut k = 1;
    while k < 64 {
        if let Some(next) = bits.whole(ac) {
            k += usize::from(next.zeros);
            if k > 63 {
                break;
            }
            let place = ZIGZAG[k];
            block[place] = scaled(next.value.into(), quant[place]);
            flat = false;
            k += 1;
            continue;
        }
        let rs = bits.decode(ac)?;
        let (run, size) = (usize::from(rs >> 4), u32::from(rs & 15));
        if size == 0 {
            if run != 15 {
                break;
            }
            k += 16;
            continue;
        }
        k += run;
        if k > 63 {
            break;
        }
        let place = ZIGZAG[k];
        block[place] = scaled(bits.receive(size), quant[place]);
        flat = false;
        k += 1;
    }
    Ok(flat)
}

#[inline(always)]
fn decode_dc(
    Block { values: block, .. }: &mut Block,
    dc: &Huffman,
    bits: &mut Bits<'_>,
    predictor: &mut i32,
    params: &ScanParams,
) -> Result<(), Error> {
    if params.high == 0 {
        let t = u32::from(bits.decode(dc)?);
        *predictor = predictor.wrapping_add(bits.receive(t));
        block[0] = (*predictor << params.low) as i16;
    } else if bits.bit() == 1 {
        block[0] |= (1 << params.low) as i16;
    }
    Ok(())
}

#[inline(always)]
fn decode_ac_first(
    block: &mut Block,
    ac: &Huffman,
    bits: &mut Bits<'_>,
    params: &ScanParams,
    eob_run: &mut u32,
) -> Result<(), Error> {
    if *eob_run > 0 {
        *eob_run -= 1;
        return Ok(());
    }
    let mut k = params.start;
    while k <= params.end {
        if let Some(next) = bits.whole(ac) {
            k += usize::from(next.zeros);
            if k > 63 {
                break;
            }
            block.put(k, next.value << params.low);
            k += 1;
            continue;
        }
        let rs = bits.decode(ac)?;
        let (run, size) = (u32::from(rs >> 4), u32::from(rs & 15));
        if size == 0 {
            if run < 15 {
                *eob_run = (1 << run) + bits.bits(run) - 1;
                break;
            }
            k += 16;
            continue;
        }
        k += run as usize;
        if k > 63 {
            break;
        }
        block.put(k, (bits.receive(size) << params.low) as i16);
        k += 1;
    }
    Ok(())
}

#[inline(always)]
fn decode_ac_refine(
    block: &mut Block,
    ac: &Huffman,
    bits: &mut Bits<'_>,
    params: &ScanParams,
    eob_run: &mut u32,
) -> Result<(), Error> {
    let bit = (1_i32 << params.low) as i16;
    // the places from `k` up to the end of the scan
    let from =
        |k: usize| u64::MAX.checked_shl(k as u32).unwrap_or(0) & (u64::MAX >> (63 - params.end));
    let mut k = params.start;
    while *eob_run == 0 && k <= params.end {
        let rs = bits.decode(ac)?;
        let (run, size) = (u32::from(rs >> 4), rs & 15);
        if size == 0 && run < 15 {
            *eob_run = (1 << run) + bits.bits(run);
            break;
        }
        let value = match size {
            0 => 0,
            _ if bits.bit() == 1 => bit,
            _ => bit.wrapping_neg(),
        };
        // past `run` places that are zero, to the next one
        let mut free = from(k) & !block.used;
        for _ in 0..run {
            free &= free.wrapping_sub(1);
        }
        let place = free.trailing_zeros() as usize;
        block.refine(from(k) & !from(place), bit, bits);
        if place <= params.end && value != 0 {
            block.put(place, value);
        }
        k = place + 1;
    }
    if *eob_run > 0 {
        block.refine(from(k), bit, bits);
        *eob_run -= 1;
    }
    Ok(())
}

impl Block {
    /// Reads one more bit of each coefficient in `places` that is not zero.
    #[inline(always)]
    fn refine(&mut self, places: u64, bit: i16, bits: &mut Bits<'_>) {
        let mut places = places & self.used;
        while places != 0 {
            let value = &mut self.values[ZIGZAG[places.trailing_zeros() as usize]];
            places &= places - 1;
            if bits.bit() == 1 && *value & bit == 0 {
                *value = value.wrapping_add(if *value >= 0 { bit } else { bit.wrapping_neg() });
            }
        }
    }
}
