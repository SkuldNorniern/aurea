//! Reads where the blocks of a unit come from (7.3.8.6 and 8.5.3 of the specification).

mod collocated;
mod merge;
mod predict;

use super::picture::Motion;
use super::queue::Op;
use super::reader::Reader;
use super::slice::Kind;
use super::tables::contexts::{LISTS, MERGE, MERGE_NUMBER, PREDICTOR, REFERENCE, VECTOR};
use super::tree::Cut;
use crate::Error;
use crate::common::block::Vector;

/// A block that is predicted at once, with places in samples.
#[derive(Clone, Copy)]
struct Part {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    /// Which one of its unit it is.
    number: usize,
}

impl Reader<'_> {
    const fn whole(&self) -> Part {
        Part {
            x: self.cell.x,
            y: self.cell.y,
            width: 1 << self.cell.size,
            height: 1 << self.cell.size,
            number: 0,
        }
    }

    /// A unit without anything but the number of its motion.
    pub(super) fn predict_skipped(&mut self) -> Result<(), Error> {
        let part = self.whole();
        let motion = self.read_merged(part)?;
        self.predict(part, motion);
        Ok(())
    }

    /// All predictions of a unit. Gives whether the last one has the motion of others.
    pub(super) fn predict_all(&mut self) -> Result<bool, Error> {
        let whole = self.whole();
        let Part {
            x,
            y,
            width: side,
            height: _,
            number: _,
        } = whole;
        let count = match self.cell.cut {
            Cut::Whole => 1,
            Cut::Four => 4,
            Cut::Down(_) | Cut::Across(_) => 2,
        };
        let mut is_merged = false;
        for number in 0..count {
            let half = side / 2;
            let part = match self.cell.cut {
                Cut::Whole => whole,
                Cut::Four => Part {
                    x: x + number % 2 * half,
                    y: y + number / 2 * half,
                    width: half,
                    height: half,
                    number,
                },
                Cut::Down(first) => {
                    let first = side * first / 4;
                    Part {
                        y: y + number * first,
                        height: if number == 0 { first } else { side - first },
                        number,
                        ..whole
                    }
                }
                Cut::Across(first) => {
                    let first = side * first / 4;
                    Part {
                        x: x + number * first,
                        width: if number == 0 { first } else { side - first },
                        number,
                        ..whole
                    }
                }
            };
            is_merged = self.coder.flag(MERGE);
            let motion = if is_merged {
                self.read_merged(part)?
            } else {
                self.read_motion(part)?
            };
            self.predict(part, motion);
        }
        Ok(is_merged)
    }

    fn predict(&mut self, part: Part, motion: Motion) {
        let place = (part.x / 4, part.y / 4);
        self.map
            .fill_motion(place, (part.width / 4, part.height / 4), motion);
        let block = [part.x, part.y, part.width, part.height].map(|value| value as u16);
        self.queue.inter.push(Op::Predict(block));
    }

    fn read_merged(&mut self, part: Part) -> Result<Motion, Error> {
        let most = self.slice.header.merges - 1;
        let number = if most > 0 && self.coder.flag(MERGE_NUMBER) {
            1 + self.coder.even_count(most - 1)
        } else {
            0
        };
        self.merged(part, number)
    }

    /// Motion with a reference and a step from what is likely.
    fn read_motion(&mut self, part: Part) -> Result<Motion, Error> {
        let slice = self.slice;
        let used = self.read_lists(part);
        let mut motion = Motion::NONE;
        for list in 0..2 {
            if !used[list] {
                continue;
            }
            let number = self.read_reference(slice.header.counts[list]);
            motion.refs[list] = number as i8;
            motion.slots[list] = slice.lists[list][number];
            let step = if list == 1 && used[0] && slice.header.single_steps {
                (0, 0)
            } else {
                self.read_step()?
            };
            let other = usize::from(self.coder.flag(PREDICTOR));
            let near = self.likely(part, (list, motion.slots[list]), other);
            // they go around at the ends
            motion.vectors[list] = Vector {
                x: near.x.wrapping_add(step.0 as i16),
                y: near.y.wrapping_add(step.1 as i16),
            };
        }
        Ok(motion)
    }

    fn read_lists(&mut self, part: Part) -> [bool; 2] {
        if self.slice.header.kind == Kind::One {
            return [true, false];
        }
        let depth = self.slice.sequence.units.1 - self.cell.size;
        let may_both = part.width + part.height != 12;
        if may_both && self.coder.flag(LISTS + usize::from(depth)) {
            return [true; 2];
        }
        let is_second = self.coder.flag(LISTS + 4);
        [!is_second, is_second]
    }

    fn read_reference(&mut self, count: usize) -> usize {
        let most = count - 1;
        let mut number = self.coder.count(REFERENCE, 2, most.min(2));
        if number == 2 {
            number += self.coder.even_count(most - 2);
        }
        number
    }

    /// The step of a vector across and down.
    fn read_step(&mut self) -> Result<(i32, i32), Error> {
        let is_there = [(); 2].map(|()| self.coder.flag(VECTOR));
        let is_above = is_there.map(|is_there| is_there && self.coder.flag(VECTOR + 1));
        let mut step = [0; 2];
        for ((step, is_there), is_above) in step.iter_mut().zip(is_there).zip(is_above) {
            if is_there {
                *step = 1;
                if is_above {
                    *step = 2 + self.coder.reader.far(1)?;
                }
                if self.coder.even() {
                    *step = -*step;
                }
            }
        }
        Ok((step[0], step[1]))
    }

    /// The motion of a block beside a part, if it may be looked at and has some (6.4.2).
    fn near(&self, part: Part, (x, y): (isize, isize)) -> Option<Motion> {
        let own = (part.x / 4, part.y / 4);
        let place = (x >> 2, y >> 2);
        let side = 1 << self.cell.size;
        let inside =
            |at: isize, first: usize| (first as isize..(first + side) as isize).contains(&at);
        let is_there = if inside(x, self.cell.x) && inside(y, self.cell.y) {
            // the third one of four is not read when the second one is
            let is_early = self.cell.cut == Cut::Four
                && part.number == 1
                && y >= (part.y + part.height) as isize
                && x < part.x as isize;
            !is_early
        } else {
            self.map.is_there(own, place)
        };
        let motion = is_there.then(|| self.map.motion(place.0 as usize, place.1 as usize));
        motion.filter(|motion| motion.refs != [-1; 2]).copied()
    }
}
