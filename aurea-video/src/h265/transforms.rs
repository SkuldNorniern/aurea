//! Reads how units are cut for transforms (7.3.8.8 to 7.3.8.12 of the specification).

use super::queue::{Intra, Op, Sides};
use super::reader::Reader;
use super::residual::Block;
use super::tables::contexts::{CHROMA, CROSS, CROSS_SIGN, LUMA, SPLIT_TRANSFORM};
use super::tree::Cut;
use crate::Error;
use crate::common::layout::Chroma;

/// A part of a unit, with places in samples.
#[derive(Clone, Copy)]
struct Part {
    x: usize,
    y: usize,
    size: u8,
    depth: u8,
    /// Which one of four it is.
    number: usize,
    /// Which halves of both planes of chroma have coefficients.
    chroma: [u8; 2],
}

impl Reader<'_> {
    /// Reads all transforms of a unit.
    pub(super) fn transforms_all(&mut self) -> Result<(), Error> {
        let has_chroma = self.slice.sequence.chroma != Chroma::None;
        self.transforms(Part {
            x: self.cell.x,
            y: self.cell.y,
            size: self.cell.size,
            depth: 0,
            number: 0,
            chroma: [u8::from(has_chroma); 2],
        })
    }

    fn is_split(&mut self, part: Part) -> bool {
        let sequence = &self.slice.sequence;
        let (least, most) = sequence.transforms;
        let is_cut = self.cell.cut != Cut::Whole;
        let splits = sequence.splits[usize::from(self.cell.is_intra)];
        let depth = splits + u8::from(self.cell.is_intra && is_cut);
        let is_first = part.depth == 0;
        let must = is_first && is_cut && (self.cell.is_intra || splits == 0);
        if part.size > most || part.size <= least || must {
            return part.size > least;
        }
        part.depth < depth
            && self
                .coder
                .flag(SPLIT_TRANSFORM + 5 - usize::from(part.size))
    }

    fn transforms(&mut self, mut part: Part) -> Result<(), Error> {
        let chroma = self.slice.sequence.chroma;
        let is_split = self.is_split(part);
        if part.size > 2 && chroma != Chroma::None || chroma == Chroma::Whole {
            let halves = chroma == Chroma::Half && (!is_split || part.size == 3);
            for coded in &mut part.chroma {
                if *coded != 0 {
                    let context = CHROMA + usize::from(part.depth);
                    *coded = u8::from(self.coder.flag(context));
                    if halves {
                        *coded |= u8::from(self.coder.flag(context)) << 1;
                    }
                }
            }
        }
        if !is_split {
            return self.leaf(part);
        }
        let half = 1 << (part.size - 1);
        for number in 0..4 {
            self.transforms(Part {
                x: part.x + number % 2 * half,
                y: part.y + number / 2 * half,
                size: part.size - 1,
                depth: part.depth + 1,
                number,
                chroma: part.chroma,
            })?;
        }
        Ok(())
    }

    fn leaf(&mut self, part: Part) -> Result<(), Error> {
        let has_chroma = part.chroma != [0; 2];
        let has_luma = !self.cell.is_intra && part.depth == 0 && !has_chroma
            || self.coder.flag(LUMA + usize::from(part.depth == 0));
        if has_luma || has_chroma {
            self.read_quantizers(has_chroma)?;
        }
        let Part { x, y, size, .. } = part;
        let place = (x / 4, y / 4);
        let side = 1 << size >> 2;
        if has_luma {
            self.map.mark(place, side);
        }
        self.edges(place, side);
        let quarter = self.cell.quarter(x, y);
        let luma = Block {
            plane: 0,
            x,
            y,
            size: size.into(),
            mode: self.cell.is_intra.then(|| self.cell.modes[quarter]),
            is_coded: has_luma,
            cross: 0,
        };
        self.block(luma)?;
        let chroma = self.slice.sequence.chroma;
        match chroma {
            Chroma::None => Ok(()),
            Chroma::Whole => self.chroma(part, quarter, has_luma),
            _ if size > 2 => self.chroma(part, 0, false),
            // one for four of luma
            _ if part.number == 3 => {
                let whole = Part {
                    x: x - 4,
                    y: y - 4,
                    size: 3,
                    ..part
                };
                self.chroma(whole, 0, false)
            }
            _ => Ok(()),
        }
    }

    /// Both planes of chroma for a part.
    fn chroma(&mut self, part: Part, quarter: usize, has_luma: bool) -> Result<(), Error> {
        let slice = self.slice;
        let (across, down) = slice.sequence.shifts(1);
        let size = usize::from(part.size - across);
        let (mode, is_same) = self.cell.chroma_modes[quarter];
        let crosses = slice.settings.crosses && has_luma && (!self.cell.is_intra || is_same);
        for plane in 1..3 {
            let cross = if crosses {
                self.read_cross(plane - 1)
            } else {
                0
            };
            for half in 0..1 + usize::from(across != down) {
                self.block(Block {
                    plane,
                    x: part.x >> across,
                    y: (part.y >> down) + (half << size),
                    size,
                    mode: self.cell.is_intra.then_some(mode),
                    is_coded: part.chroma[plane - 1] >> half & 1 == 1,
                    cross,
                })?;
            }
        }
        Ok(())
    }

    /// How much of the differences of luma is added to those of chroma.
    fn read_cross(&mut self, plane: usize) -> i8 {
        let size = self.coder.count(CROSS + 4 * plane, 4, 4);
        if size == 0 {
            0
        } else if self.coder.flag(CROSS_SIGN + plane) {
            -(1 << (size - 1))
        } else {
            1 << (size - 1)
        }
    }

    /// Predicts a block if it is of an intra unit, and reads its coefficients.
    fn block(&mut self, block: Block) -> Result<(), Error> {
        if let Some(mode) = block.mode {
            let sides = self.sides(block);
            let is_plain = self.cell.is_lossless && self.slice.sequence.extras.implicit_steps;
            self.queue.intra.push(Op::Intra(Intra {
                plane: block.plane as u8,
                size: block.size as u8,
                mode,
                sides,
                is_plain,
                x: block.x as u16,
                y: block.y as u16,
            }));
        }
        if block.is_coded || block.cross != 0 {
            self.residual(block)?;
        }
        Ok(())
    }

    /// Which samples beside a block are there.
    fn sides(&self, block: Block) -> Sides {
        let sequence = &self.slice.sequence;
        let (across, down) = sequence.shifts(block.plane);
        let side = 1 << block.size;
        // all in units of 4 samples of luma
        let own = ((block.x << across) / 4, (block.y << down) / 4);
        let (x, y) = (own.0 as isize, own.1 as isize);
        let (width, height) = ((side << across) as isize / 4, (side << down) as isize / 4);
        let is_there = |at: (isize, isize)| self.map.is_there(own, at);
        let count = |is_there: bool, all: usize, from: usize| {
            if is_there {
                side.min(all.saturating_sub(from + side)) as u8
            } else {
                0
            }
        };
        let right = is_there((x + width, y - 1));
        let below = is_there((x - 1, y + height));
        Sides {
            left: is_there((x - 1, y)),
            top: is_there((x, y - 1)),
            corner: is_there((x - 1, y - 1)),
            right: count(right, sequence.width >> across, block.x),
            below: count(below, sequence.height >> down, block.y),
        }
    }
}
