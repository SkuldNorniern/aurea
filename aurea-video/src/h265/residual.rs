//! Reads the coefficients of a block (7.3.8.11 of the specification).

use super::queue::{How, Op, Residual, Steps};
use super::reader::Reader;
use super::tables::contexts::{
    ABOVE_1, ABOVE_2, LAST_X, LAST_Y, NO_TRANSFORM, PART, STEPS, STEPS_DOWN, THERE,
};
use super::tables::scans::{PARTS, SCANS};
use crate::Error;

/// A block that has coefficients, or takes them from luma.
#[derive(Clone, Copy)]
pub(super) struct Block {
    pub(super) plane: usize,
    pub(super) x: usize,
    pub(super) y: usize,
    /// The side as a power of two.
    pub(super) size: usize,
    /// How it is predicted from the samples beside it, if it is.
    pub(super) mode: Option<u8>,
    pub(super) is_coded: bool,
    pub(super) cross: i8,
}

/// How levels become coefficients.
#[derive(Clone, Copy)]
struct Scale<'a> {
    /// For each place, `None` where all are 16.
    by: Option<&'a [u8; 1024]>,
    factor: i32,
    shift: u32,
    is_lossless: bool,
}

impl Scale<'_> {
    #[inline(always)]
    fn of(&self, place: usize, level: i32) -> i32 {
        let level = level.clamp(-(1 << 15), (1 << 15) - 1);
        if self.is_lossless {
            return level;
        }
        let by = self.by.map_or(16, |by| i64::from(by[place & 1023]));
        let value = i64::from(level) * by * i64::from(self.factor);
        let value = (value + (1_i64 << self.shift >> 1)) >> self.shift;
        value.clamp(-(1 << 15), (1 << 15) - 1) as i32
    }
}

/// The contexts of coefficients that are there, by the parts at the right and below that have some,
/// by the scan and by the place in it. The last ones are of blocks of 4 by 4.
const NEAR: [[[u8; 16]; 3]; 5] = {
    const SMALL: [u8; 16] = [0, 1, 4, 5, 2, 3, 4, 5, 6, 6, 8, 8, 7, 7, 8, 8];
    let mut near = [[[0; 16]; 3]; 5];
    let mut at = 0;
    while at < 5 * 3 * 16 {
        let (kind, scan, turn) = (at / 48, at / 16 % 3, at % 16);
        let place = SCANS[scan][turn] as usize;
        let (x, y) = (place % 4, place / 4);
        near[kind][scan][turn] = match kind {
            0 => match x + y {
                0 => 2,
                1 | 2 => 1,
                _ => 0,
            },
            1 => [2, 1, 0, 0][y],
            2 => [2, 1, 0, 0][x],
            3 => 2,
            _ => SMALL[place],
        };
        at += 1;
    }
    near
};

/// What the parts of a block have in common.
struct Shape<'a> {
    block: Block,
    scan: usize,
    scale: Scale<'a>,
    /// Whether signs may be told by the sum of levels.
    hides: bool,
    /// Whether there is no transform.
    is_direct: bool,
    /// Whether contexts are those of blocks without one.
    is_plain: bool,
}

impl Shape<'_> {
    /// The first context for whether coefficients of a part are there.
    #[inline(always)]
    fn there(&self, is_later: bool) -> usize {
        let later = if is_later { 3 } else { 0 };
        THERE
            + match (self.block.plane > 0, self.block.size) {
                (false, 2) => 0,
                (false, 3) => (if self.scan == 0 { 9 } else { 15 }) + later,
                (false, _) => 21 + later,
                (true, 2) => 27,
                (true, 3) => 27 + 9,
                (true, _) => 27 + 12,
            }
    }
}

/// Which parts have coefficients, a row of bits for each of theirs.
#[derive(Default)]
struct Coded([u8; 9]);

impl Coded {
    /// A bit for the part at the right, and one for the one below.
    #[inline(always)]
    fn beside(&self, x: usize, y: usize) -> usize {
        (self.0[y] >> x >> 1 & 1 | (self.0[y + 1] >> x & 1) << 1).into()
    }
}

impl<'a> Reader<'a> {
    /// Reads what a block has, and hands it on.
    pub(super) fn residual(&mut self, block: Block) -> Result<(), Error> {
        let from = self.queue.words.len();
        let mut op = Residual {
            plane: block.plane as u8,
            size: block.size as u8,
            how: How::Cosine,
            steps: Steps::None,
            cross: block.cross,
            is_kept: block.plane == 0 && self.slice.settings.crosses,
            x: block.x as u16,
            y: block.y as u16,
            count: 0,
            from: from as u32,
        };
        if block.is_coded {
            self.read_how(block, &mut op);
            self.read_levels(block, &op)?;
            op.count = (self.queue.words.len() - from) as u16;
        }
        let op = Op::Residual(op);
        if block.mode.is_some() {
            self.queue.intra.push(op);
        } else {
            self.queue.inter.push(op);
        }
        Ok(())
    }

    fn read_how(&mut self, block: Block, op: &mut Residual) {
        let extras = self.slice.sequence.extras;
        let is_chroma = usize::from(block.plane > 0);
        let is_plain = if self.cell.is_lossless {
            op.how = How::Lossless;
            true
        } else {
            let most = self.slice.settings.skips;
            let may = most.is_some_and(|most| block.size <= most.into());
            may && self.coder.flag(NO_TRANSFORM + is_chroma)
        };
        if is_plain && op.how != How::Lossless {
            op.how = How::Scaled;
        }
        if !is_plain {
            if block.mode.is_some() && block.size == 2 && block.plane == 0 {
                op.how = How::Sine;
            }
            return;
        }
        op.steps = match block.mode {
            Some(10) if extras.implicit_steps => Steps::Across,
            Some(26) if extras.implicit_steps => Steps::Down,
            None if extras.explicit_steps && self.coder.flag(STEPS + is_chroma) => {
                if self.coder.flag(STEPS_DOWN + is_chroma) {
                    Steps::Down
                } else {
                    Steps::Across
                }
            }
            _ => Steps::None,
        };
    }

    fn scale(&self, block: Block, how: How) -> Scale<'a> {
        let slice = self.slice;
        let depth = i32::from(slice.sequence.depth(block.plane));
        let quantizer = self.quantizers.of(slice, block.plane) as usize;
        let by = slice
            .scales
            .as_ref()
            .filter(|_| how != How::Scaled || block.size == 2);
        let kind = block.plane + if block.mode.is_some() { 0 } else { 3 };
        Scale {
            by: by.map(|by| &by.0[block.size - 2][kind]),
            factor: [40, 45, 51, 57, 64, 72][quantizer % 6] << (quantizer / 6),
            shift: (depth + block.size as i32 - 5) as u32,
            is_lossless: how == How::Lossless,
        }
    }

    /// The place of the last coefficient.
    fn read_last(&mut self, block: Block) -> (usize, usize) {
        let (first, shift) = if block.plane == 0 {
            (
                3 * (block.size - 2) + ((block.size - 1) >> 2),
                (block.size + 1) >> 2,
            )
        } else {
            (15, block.size - 2)
        };
        let most = 2 * block.size - 1;
        let [x, y] = [LAST_X, LAST_Y].map(|context| {
            let mut count = 0;
            while count < most && self.coder.flag(context + first + (count >> shift)) {
                count += 1;
            }
            count
        });
        let [x, y] = [x, y].map(|start| {
            if start < 4 {
                return start;
            }
            let bits = (start >> 1) - 1;
            ((2 + (start & 1)) << bits) + self.coder.evens(bits as u32) as usize
        });
        (x, y)
    }

    fn read_levels(&mut self, block: Block, op: &Residual) -> Result<(), Error> {
        let slice = self.slice;
        let is_whole = slice.sequence.shifts(1) == (0, 0);
        let is_directed = block.size == 2 || block.size == 3 && (block.plane == 0 || is_whole);
        let scan = match block.mode {
            Some(6..=14) if is_directed => 2,
            Some(22..=30) if is_directed => 1,
            _ => 0,
        };
        let (mut x, mut y) = self.read_last(block);
        if scan == 2 {
            (x, y) = (y, x);
        }
        let is_direct = matches!(op.how, How::Scaled | How::Lossless);
        let has_steps = op.steps != Steps::None;
        let shape = Shape {
            block,
            scan,
            scale: self.scale(block, op.how),
            hides: slice.settings.hides_signs && op.how != How::Lossless && !has_steps,
            is_direct,
            is_plain: is_direct && slice.sequence.extras.own_contexts,
        };
        self.read_parts(&shape, (x, y))
    }

    /// Reads the parts of a block from the last coefficient on.
    fn read_parts(&mut self, shape: &Shape<'_>, (x, y): (usize, usize)) -> Result<(), Error> {
        let Shape { block, scan, .. } = *shape;
        let turn = |order: &[u8], place: usize| {
            let turn = order.iter().position(|&at| usize::from(at) == place);
            turn.ok_or(Error::Damaged)
        };
        let parts = &PARTS[scan][block.size - 2][..1 << (2 * (block.size - 2))];
        let last = turn(parts, 8 * (y >> 2) + (x >> 2))?;
        let turn = turn(&SCANS[scan], 4 * (y & 3) + (x & 3))?;
        let mut coded = Coded::default();
        // the levels above 1 so far, for the contexts of the next ones
        let mut was_above = false;
        for number in (0..=last).rev() {
            let part = usize::from(parts[number]);
            let (x, y) = (part % 8, part / 8);
            let beside = coded.beside(x, y);
            let mut found = Found::default();
            let mut from = 16;
            let mut is_told = false;
            if number == last {
                found.add(turn);
                from = turn;
            } else if number > 0 {
                let context = PART + 2 * usize::from(block.plane > 0) + usize::from(beside > 0);
                if !self.coder.flag(context) {
                    continue;
                }
                is_told = true;
            }
            coded.0[y] |= 1 << x;
            self.read_there(shape, (number, beside), (from, is_told), &mut found);
            if found.count > 0 {
                was_above = self.read_part(shape, (number, part), &found, was_above)?;
            }
        }
        Ok(())
    }

    /// Which coefficients of a part are there, before the one at `from`.
    #[inline(always)]
    fn read_there(
        &mut self,
        shape: &Shape<'_>,
        (number, beside): (usize, usize),
        (from, is_told): (usize, bool),
        found: &mut Found,
    ) {
        let is_small = shape.block.size == 2;
        let near = &NEAR[if is_small { 4 } else { beside }][shape.scan];
        let first = shape.there(number > 0);
        let chroma = usize::from(shape.block.plane > 0);
        let plain = THERE + 42 + chroma;
        let window = if shape.is_plain { plain } else { first };
        if let Some(contexts) = self.coder.state.contexts[window..].first_chunk_mut::<16>() {
            // both stay in registers so
            let mut reader = self.coder.reader;
            let mut now = *found;
            for turn in (1..from).rev() {
                let more = if shape.is_plain { 0 } else { near[turn & 15] };
                let is_there = reader.read(&mut contexts[usize::from(more & 15)]);
                now.add_if(turn, is_there);
            }
            self.coder.reader = reader;
            *found = now;
        }
        if from == 0 {
            return;
        }
        // the first one must be there when no other one is
        let is_there = is_told && found.count == 0 || {
            let context = if shape.is_plain {
                plain
            } else if number == 0 || is_small {
                THERE + 27 * chroma
            } else {
                first + usize::from(near[0])
            };
            self.coder.flag(context)
        };
        if is_there {
            found.add(0);
        }
    }

    /// The levels of a part. Gives whether one of them made contexts start higher.
    #[inline(always)]
    fn read_part(
        &mut self,
        shape: &Shape<'_>,
        (number, part): (usize, usize),
        found: &Found,
        was_above: bool,
    ) -> Result<bool, Error> {
        let is_chroma = shape.block.plane > 0;
        let turns = &found.turns[..found.count];
        let set = (if number == 0 || is_chroma { 0 } else { 2 }) + usize::from(was_above);
        let chroma = usize::from(is_chroma);
        let mut levels = [1_i32; 16];
        let mut near = 1;
        // the first one above 1
        let mut first = None;
        let mut has_more = turns.len() > 8;
        for (at, level) in levels[..turns.len().min(8)].iter_mut().enumerate() {
            if self.coder.flag(ABOVE_1 + 16 * chroma + 4 * set + near) {
                *level = 2;
                near = 0;
                if first.is_none() {
                    first = Some(at);
                } else {
                    has_more = true;
                }
            } else if near > 0 {
                near = (near + 1).min(3);
            }
        }
        // for the blocks after it
        let is_above = near == 0;
        if let Some(first) = first
            && self.coder.flag(ABOVE_2 + 4 * chroma + set)
        {
            levels[first] = 3;
            has_more = true;
        }
        if self.slice.sequence.extras.aligned && has_more {
            self.coder.reader.align();
        }
        let levels = &mut levels[..turns.len()];
        let last = turns.len() - 1;
        let hides = shape.hides && turns[0] - turns[last] > 3;
        let signs = turns.len() as u32 - u32::from(hides);
        let signs = self.coder.evens(signs) << (32 - signs);
        if has_more {
            self.read_more(shape, first, levels)?;
        }
        if hides && levels.iter().sum::<i32>() & 1 == 1 {
            levels[last] = -levels[last];
        }
        self.hand_on(shape, part, (levels, turns, signs));
        Ok(is_above)
    }

    /// Queues the coefficients of a part, whose signs are the highest bits.
    #[inline(always)]
    fn hand_on(
        &mut self,
        shape: &Shape<'_>,
        part: usize,
        (levels, turns, signs): (&[i32], &[u8], u32),
    ) {
        let side = shape.block.size;
        let corner = ((part / 8 * 4) << side) + part % 8 * 4;
        for (at, (&level, &turn)) in levels.iter().zip(turns).enumerate() {
            let place = usize::from(SCANS[shape.scan][usize::from(turn)]);
            let place = corner + ((place / 4) << side) + place % 4;
            let level = if signs << at >> 31 == 1 {
                -level
            } else {
                level
            };
            let value = shape.scale.of(place, level);
            self.queue.push(place, value);
        }
    }

    /// What levels have beyond what was told of them.
    #[inline(always)]
    fn read_more(
        &mut self,
        shape: &Shape<'_>,
        first: Option<usize>,
        levels: &mut [i32],
    ) -> Result<(), Error> {
        let adapts = self.slice.sequence.extras.adapts;
        let kind = 2 * usize::from(shape.block.plane == 0) + usize::from(shape.is_direct);
        let mut size = if adapts {
            u32::from(self.coder.state.sizes[kind]) / 4
        } else {
            0
        };
        let mut is_first = adapts;
        for (at, level) in levels.iter_mut().enumerate() {
            let told = match at {
                8.. => 1,
                _ if first == Some(at) => 3,
                _ => 2,
            };
            if *level != told {
                continue;
            }
            let more = self.read_rest(size)?;
            if is_first {
                is_first = false;
                let of = &mut self.coder.state.sizes[kind];
                if more >= 3 << (*of / 4) {
                    *of += 1;
                } else if 2 * more < 1 << (*of / 4) && *of > 0 {
                    *of -= 1;
                }
            }
            *level += more;
            if *level > 3 << size && (adapts || size < 4) {
                size += 1;
            }
        }
        Ok(())
    }

    #[inline(always)]
    fn read_rest(&mut self, size: u32) -> Result<i32, Error> {
        let ones = self.coder.even_count(32) as u32;
        if ones < 4 {
            return Ok((ones << size | self.coder.evens(size)) as i32);
        }
        let bits = ones - 3 + size;
        if bits > 24 {
            return Err(Error::Damaged);
        }
        Ok(((((1 << (ones - 3)) + 2) << size) + self.coder.evens(bits)) as i32)
    }
}

/// The coefficients of a part that are there, by when they come, the last one first.
#[derive(Clone, Copy, Default)]
struct Found {
    turns: [u8; 16],
    count: usize,
}

impl Found {
    #[inline(always)]
    fn add(&mut self, turn: usize) {
        self.add_if(turn, true);
    }

    /// Without a branch, as nobody can tell which are there.
    #[inline(always)]
    fn add_if(&mut self, turn: usize, is_there: bool) {
        self.turns[self.count & 15] = turn as u8;
        self.count += usize::from(is_there);
    }
}
