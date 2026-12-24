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
use super::{Frame, ZIGZAG};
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

#[allow(clippy::cognitive_complexity)]
pub(super) fn decode_scan(
    frame: &mut Frame,
    scan: &[usize],
    params: &ScanParams,
    tables: &Tables<'_>,
    bits: &mut Bits<'_>,
    restart_interval: usize,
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
                        if !params.progressive {
                            let mut block = [0; 64];
                            let quant = &tables.quant[component.quant];
                            let tables = [dc, ac];
                            let flat = decode_baseline(&mut block, tables, quant, bits, predictor)?;
                            component.put((block_x, block_y), &block, flat);
                            continue;
                        }
                        let blocks = component.coefficients.as_chunks_mut().0;
                        let block = blocks.get_mut(at).ok_or(Error::Damaged)?;
                        if params.start == 0 {
                            decode_dc(block, dc, bits, predictor, params)?;
                        } else if params.high == 0 {
                            decode_ac_first(block, ac, bits, params, &mut eob_run)?;
                        } else {
                            decode_ac_refine(block, ac, bits, params, &mut eob_run)?;
                        }
                    }
                }
            }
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

fn decode_dc(
    block: &mut [i16; 64],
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

fn decode_ac_first(
    block: &mut [i16; 64],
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
            block[ZIGZAG[k]] = next.value << params.low;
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
        block[ZIGZAG[k]] = (bits.receive(size) << params.low) as i16;
        k += 1;
    }
    Ok(())
}

#[allow(clippy::cognitive_complexity)]
fn decode_ac_refine(
    block: &mut [i16; 64],
    ac: &Huffman,
    bits: &mut Bits<'_>,
    params: &ScanParams,
    eob_run: &mut u32,
) -> Result<(), Error> {
    let bit = (1_i32 << params.low) as i16;
    let refine = |block: &mut [i16; 64], z: usize, bits: &mut Bits<'_>| {
        if block[z] != 0 && bits.bit() == 1 && block[z] & bit == 0 {
            let by = if block[z] >= 0 {
                bit
            } else {
                bit.wrapping_neg()
            };
            block[z] = block[z].wrapping_add(by);
        }
    };
    let mut k = params.start;
    if *eob_run == 0 {
        while k <= params.end {
            let rs = bits.decode(ac)?;
            let (mut run, size) = (i32::from(rs >> 4), u32::from(rs & 15));
            let mut value = 0;
            if size == 0 {
                if run < 15 {
                    *eob_run = (1 << run) + bits.bits(run as u32);
                    break;
                }
            } else {
                value = if bits.bit() == 1 {
                    bit
                } else {
                    bit.wrapping_neg()
                };
            }
            while k <= params.end {
                let z = ZIGZAG[k];
                if block[z] != 0 {
                    refine(block, z, bits);
                } else {
                    if run == 0 {
                        if value != 0 {
                            block[z] = value;
                        }
                        k += 1;
                        break;
                    }
                    run -= 1;
                }
                k += 1;
            }
        }
    }
    if *eob_run > 0 {
        while k <= params.end {
            refine(block, ZIGZAG[k], bits);
            k += 1;
        }
        *eob_run -= 1;
    }
    Ok(())
}
