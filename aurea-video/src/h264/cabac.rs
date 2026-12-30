//! Macroblocks in arithmetic coding (9.3 of the specification).

use super::bits::Payload;
use super::coder::{Beside, Block, Coded, Coder, Of};
use super::levels::Levels;
use super::slice::Kind;
use super::tables::arithmetic::{IS_LAST, IS_THERE, IS_THERE_IN_FIELDS, LESS, PARTS};
use super::tables::contexts::{SAME, START};
use crate::Error;

const CONTEXTS: usize = 1024;

/// The next state of a context, after the less likely value and after the other one.
const NEXT: [[u8; 128]; 2] = {
    let mut next = [[0; 128]; 2];
    let mut state = 0;
    while state < 64 {
        let mut likely = 0;
        while likely < 2 {
            let at = 2 * state + likely;
            let more = if state < 62 { state + 1 } else { state };
            next[0][at] = (2 * more + likely) as u8;
            let turned = if state == 0 { 1 - likely } else { likely };
            next[1][at] = 2 * LESS[state] + turned as u8;
            likely += 1;
        }
        state += 1;
    }
    next
};

/// Reads values that were stored by how likely they are.
#[derive(Clone, Copy)]
struct Arithmetic<'a> {
    bytes: &'a [u8],
    at: usize,
    /// What was read, with `spare` bits more than the range has.
    value: u64,
    spare: i32,
    range: u32,
}

impl<'a> Arithmetic<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        let mut reader = Self {
            bytes,
            at: 0,
            value: 0,
            spare: -9,
            range: 510,
        };
        reader.fill();
        reader
    }

    #[inline(always)]
    fn fill(&mut self) {
        let next = self.bytes.get(self.at..).and_then(<[u8]>::first_chunk);
        self.value =
            self.value << 32 | u64::from(u32::from_be_bytes(next.copied().unwrap_or_default()));
        self.at += 4;
        self.spare += 32;
    }

    #[inline(always)]
    fn read(&mut self, context: &mut u8) -> bool {
        // no value takes more
        if self.spare < 8 {
            self.fill();
        }
        let state = usize::from(*context & 127);
        let part = u32::from(PARTS[state / 2][(self.range >> 6 & 3) as usize]);
        let rest = self.range - part;
        let limit = u64::from(rest) << self.spare;
        let is_less = self.value >= limit;
        self.range = if is_less { part } else { rest };
        self.value -= if is_less { limit } else { 0 };
        *context = NEXT[usize::from(is_less)][state];
        let shift = self.range.leading_zeros() - 23;
        self.range <<= shift;
        self.spare -= shift as i32;
        (state & 1 == 1) != is_less
    }

    /// A value that is as likely as the other.
    #[inline(always)]
    fn even(&mut self) -> bool {
        if self.spare < 8 {
            self.fill();
        }
        self.spare -= 1;
        let limit = u64::from(self.range) << self.spare;
        let is_above = self.value >= limit;
        self.value -= if is_above { limit } else { 0 };
        is_above
    }

    /// A value behind the first ones of a level or a vector, from the lowest of `bits` bits on.
    fn far(&mut self, mut bits: u32) -> Result<i32, Error> {
        let mut value = 0;
        while self.even() {
            value += 1 << bits;
            bits += 1;
            if bits > 24 {
                return Err(Error::Damaged);
            }
        }
        for bit in (0..bits).rev() {
            value += i32::from(self.even()) << bit;
        }
        Ok(value)
    }

    /// Whether the slice, or this part of it, ends.
    fn end(&mut self) -> bool {
        if self.spare < 8 {
            self.fill();
        }
        self.range -= 2;
        let is_end = self.value >= u64::from(self.range) << self.spare;
        if !is_end {
            let shift = self.range.leading_zeros() - 23;
            self.range <<= shift;
            self.spare -= shift as i32;
        }
        is_end
    }

    /// Bytes that were read, the last one maybe in part.
    fn bytes(&self) -> usize {
        (8 * self.at)
            .saturating_sub(self.spare.max(0) as usize)
            .div_ceil(8)
    }
}

pub(super) struct Cabac<'a> {
    payload: &'a Payload,
    from: usize,
    reader: Arithmetic<'a>,
    contexts: [u8; CONTEXTS],
    /// Which contexts tell the coefficients of macroblocks in fields.
    is_field: bool,
}

/// The first contexts of each kind of block. Those of the second and the third plane are behind them.
struct First {
    coded: [usize; 3],
    there: [[usize; 3]; 2],
    last: [[usize; 3]; 2],
    above: [usize; 3],
}

const fn first(of: Of) -> First {
    let (at, step, value) = match of {
        Of::Flat => (0, 0, 0),
        Of::Rest => (4, 15, 10),
        Of::Small => (8, 29, 20),
        Of::ChromaFlat => (12, 44, 30),
        Of::ChromaRest => (16, 47, 39),
        Of::Large => {
            return First {
                coded: [1012, 1016, 1020],
                there: [[402, 660, 718], [436, 675, 733]],
                last: [[417, 690, 748], [451, 699, 757]],
                above: [426, 708, 766],
            };
        }
    };
    First {
        coded: [85 + at, 460 + at, 472 + at],
        there: [
            [105 + step, 484 + step, 528 + step],
            [277 + step, 776 + step, 820 + step],
        ],
        last: [
            [166 + step, 572 + step, 616 + step],
            [338 + step, 864 + step, 908 + step],
        ],
        above: [227 + value, 952 + value, 982 + value],
    }
}

impl<'a> Cabac<'a> {
    /// Reads the macroblocks from a byte of a slice on. `start` tells the first contexts.
    pub(super) fn new(payload: &'a Payload, from: usize, start: usize, quantizer: i32) -> Self {
        let mut contexts = [0; CONTEXTS];
        let quantizer = quantizer.clamp(0, 51);
        let state = |(slope, offset): (i8, i8)| {
            let value = ((i32::from(slope) * quantizer) >> 4) + i32::from(offset);
            let value = value.clamp(1, 126);
            (if value < 64 {
                2 * (63 - value)
            } else {
                2 * (value - 64) + 1
            }) as u8
        };
        let start = &START[start];
        for (context, &pair) in contexts.iter_mut().zip(&start[..460]) {
            *context = state(pair);
        }
        for (at, context) in contexts[1012..].iter_mut().enumerate() {
            *context = state(start[460 + at % 4]);
        }
        for (from, to, count) in SAME {
            contexts.copy_within(from..from + count, to);
        }
        Self {
            payload,
            from,
            reader: Arithmetic::new(payload.from(from)),
            contexts,
            is_field: false,
        }
    }

    #[inline(always)]
    fn read(&mut self, context: usize) -> bool {
        self.reader.read(&mut self.contexts[context % CONTEXTS])
    }

    /// A type of an intra macroblock. `first` for the context, and the ones after it are apart in
    /// slices that have only those.
    fn intra(&mut self, first: usize, apart: usize) -> u32 {
        if self.reader.end() {
            return 25;
        }
        let mut kind = 1;
        if self.read(first + 1) {
            kind += 12;
        }
        if self.read(first + 2) {
            kind += 4 + 4 * u32::from(self.read(first + 2 + apart));
        }
        kind += 2 * u32::from(self.read(first + 3 + apart));
        kind + u32::from(self.read(first + 3 + 2 * apart))
    }

    fn pair_kind(&mut self, beside: Beside) -> u32 {
        const FIRST: usize = 27;
        if !self.read(FIRST + beside) {
            return 0;
        }
        if !self.read(FIRST + 3) {
            return 1 + u32::from(self.read(FIRST + 5));
        }
        let mut bits = u32::from(self.read(FIRST + 4));
        for _ in 0..3 {
            bits = bits << 1 | u32::from(self.read(FIRST + 5));
        }
        match bits {
            0..8 => bits + 3,
            13 => 23 + self.any_intra(32),
            14 => 11,
            15 => 22,
            _ => (bits << 1 | u32::from(self.read(FIRST + 5))) - 4,
        }
    }

    /// A type of an intra macroblock in a slice with others.
    fn any_intra(&mut self, first: usize) -> u32 {
        if self.read(first) {
            self.intra(first, 0)
        } else {
            0
        }
    }
}

/// Which coefficients there are, from the first on.
#[inline(always)]
fn places(
    reader: &mut Arithmetic<'_>,
    contexts: &mut [u8; CONTEXTS],
    is_field: bool,
    (block, first): (Block, &First),
    places: &mut [u8; 64],
) -> usize {
    let field = usize::from(is_field);
    let there = first.there[field][block.plane];
    let last = first.last[field][block.plane];
    let steps = if is_field {
        &IS_THERE_IN_FIELDS
    } else {
        &IS_THERE
    };
    let mut count = 0;
    for at in 0..block.most - 1 {
        let (step, last_step) = match block.of {
            Of::Large => (usize::from(steps[at]), usize::from(IS_LAST[at])),
            Of::ChromaFlat => {
                let step = (at / (block.most / 4)).min(2);
                (step, step)
            }
            _ => (at, at),
        };
        if reader.read(&mut contexts[(there + step) % CONTEXTS]) {
            places[count] = at as u8;
            count += 1;
            if reader.read(&mut contexts[(last + last_step) % CONTEXTS]) {
                return count;
            }
        }
    }
    places[count] = (block.most - 1) as u8;
    count + 1
}

impl Coder for Cabac<'_> {
    const IS_ARITHMETIC: bool = true;

    fn is_skipped(&mut self, kind: Kind, beside: Beside) -> bool {
        let first = if kind == Kind::Two { 24 } else { 11 };
        self.read(first + beside)
    }

    fn is_field(&mut self, beside: Beside) -> bool {
        self.read(70 + beside)
    }

    fn set_field(&mut self, is_field: bool) {
        self.is_field = is_field;
    }

    fn is_end(&mut self) -> Result<bool, Error> {
        // the last bytes may not be there
        if self.reader.bytes() > self.reader.bytes.len() {
            return Err(Error::Damaged);
        }
        Ok(self.reader.end())
    }

    fn kind(&mut self, kind: Kind, beside: Beside) -> Result<u32, Error> {
        Ok(match kind {
            Kind::Intra => {
                if self.read(3 + beside) {
                    self.intra(5, 1)
                } else {
                    0
                }
            }
            Kind::One if self.read(14) => 5 + self.any_intra(17),
            Kind::One if self.read(15) => 2 - u32::from(self.read(17)),
            Kind::One => 3 * u32::from(self.read(16)),
            Kind::Two => self.pair_kind(beside),
        })
    }

    fn part(&mut self, kind: Kind) -> Result<u32, Error> {
        if kind == Kind::One {
            return Ok(if self.read(21) {
                0
            } else if !self.read(22) {
                1
            } else {
                3 - u32::from(self.read(23))
            });
        }
        if !self.read(36) {
            return Ok(0);
        }
        if !self.read(37) {
            return Ok(1 + u32::from(self.read(39)));
        }
        let mut part = 3;
        if self.read(38) {
            if self.read(39) {
                return Ok(11 + u32::from(self.read(39)));
            }
            part += 4;
        }
        part += 2 * u32::from(self.read(39));
        Ok(part + u32::from(self.read(39)))
    }

    fn is_large(&mut self, beside: Beside) -> bool {
        self.read(399 + beside)
    }

    fn mode(&mut self) -> Option<u8> {
        if self.read(68) {
            return None;
        }
        let bits = [(); 3].map(|()| u8::from(self.read(69)));
        Some(bits[0] | bits[1] << 1 | bits[2] << 2)
    }

    fn chroma_mode(&mut self, beside: Beside) -> Result<u8, Error> {
        if !self.read(64 + beside) {
            return Ok(0);
        }
        let mut mode = 1;
        while mode < 3 && self.read(67) {
            mode += 1;
        }
        Ok(mode)
    }

    fn reference(&mut self, count: usize, beside: Beside) -> Result<i8, Error> {
        let mut context = beside;
        let mut number = 0;
        while self.read(54 + context) {
            number += 1;
            context = context / 4 + 4;
            if number as usize >= count {
                return Err(Error::Damaged);
            }
        }
        Ok(number)
    }

    fn step(&mut self, down: bool, beside: usize) -> Result<i32, Error> {
        const MOST: i32 = 9;
        let first = if down { 47 } else { 40 };
        let context = usize::from(beside > 2) + usize::from(beside > 32);
        if !self.read(first + context) {
            return Ok(0);
        }
        let mut value = 1;
        while value < MOST && self.read(first + 2 + value.min(4) as usize) {
            value += 1;
        }
        if value == MOST {
            value += self.reader.far(3)?;
        }
        Ok(if self.reader.even() { -value } else { value })
    }

    fn coded(&mut self, _: bool, has_chroma: bool, beside: Coded) -> Result<u8, Error> {
        let [left, top] = [beside.left, beside.top].map(|side| side.map(|it| usize::from(!it)));
        let first = self.read(73 + left[0] + 2 * top[0]);
        let second = self.read(73 + usize::from(!first) + 2 * top[1]);
        let third = self.read(73 + left[1] + 2 * usize::from(!first));
        let last = self.read(73 + usize::from(!third) + 2 * usize::from(!second));
        let bits = [first, second, third, last].map(u8::from);
        let mut coded = bits[0] | bits[1] << 1 | bits[2] << 2 | bits[3] << 3;
        if has_chroma {
            let context = |least: u8| {
                let [left, top] = beside.chroma.map(|it| usize::from(it >= least));
                77 + left + 2 * top
            };
            if self.read(context(1)) {
                coded |= if self.read(context(2) + 4) { 32 } else { 16 };
            }
        }
        Ok(coded)
    }

    fn quantizer_step(&mut self, has_changed: bool) -> Result<i32, Error> {
        let mut context = 60 + usize::from(has_changed);
        let mut value = 0_i32;
        while self.read(context) {
            context = if value == 0 { 62 } else { 63 };
            value += 1;
            if value > 200 {
                return Err(Error::Damaged);
            }
        }
        let half = (value + 1) / 2;
        Ok(if value % 2 == 1 { half } else { -half })
    }

    fn levels(&mut self, block: Block, out: &mut Levels) -> Result<(), Error> {
        out.clear();
        let first = first(block.of);
        // those of 8 by 8 are told by the macroblock, or by the caller
        if block.beside < 4 && !self.read(first.coded[block.plane] + block.beside) {
            return Ok(());
        }
        // of its own, to stay in registers
        let mut reader = self.reader;
        let contexts = &mut self.contexts;
        let mut found = [0; 64];
        let count = places(
            &mut reader,
            contexts,
            self.is_field,
            (block, &first),
            &mut found,
        );
        let above = first.above[block.plane];
        let most = if block.of == Of::ChromaFlat { 3 } else { 4 };
        let (mut ones, mut larger) = (0, 0);
        for &place in found[..count].iter().rev() {
            let context = if larger > 0 { 0 } else { (1 + ones).min(4) };
            let mut value = 1;
            if reader.read(&mut contexts[(above + context) % CONTEXTS]) {
                value = 2;
                let context = above + 5 + larger.min(most);
                while value < 15 && reader.read(&mut contexts[context % CONTEXTS]) {
                    value += 1;
                }
                if value == 15 {
                    value += reader.far(0)?;
                }
                larger += 1;
            } else {
                ones += 1;
            }
            out.push(place.into(), if reader.even() { -value } else { value });
        }
        self.reader = reader;
        Ok(())
    }

    fn samples(
        &mut self,
        counts: [(usize, u32); 2],
        put: &mut dyn FnMut(u32),
    ) -> Result<(), Error> {
        let mut at = 8 * self.reader.bytes();
        let bytes = self.reader.bytes;
        for (count, bits) in counts {
            for _ in 0..count {
                let next = bytes.get(at / 8..).and_then(<[u8]>::first_chunk);
                let next = u32::from_be_bytes(*next.ok_or(Error::Damaged)?);
                put(next << (at % 8) >> (32 - bits));
                at += bits as usize;
            }
        }
        self.from += at.div_ceil(8);
        self.reader = Arithmetic::new(self.payload.from(self.from));
        Ok(())
    }
}
