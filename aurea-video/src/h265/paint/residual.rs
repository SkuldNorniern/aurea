//! Adds what blocks differ from their predictions (8.6.2 to 8.6.7 of the specification).

use alloc::boxed::Box;

use super::super::queue::{How, Residual, Steps, parts};
use super::super::wave::Read;
use super::Rows;
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
use super::transform::x86::whole as whole_x86;
use super::transform::{Pass, cosine, sine};
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
use crate::common::avx2::Here;
use crate::common::lane::{Lane, Samples, Short, Sums};
use crate::common::sample::{Sample, by_eight};

/// Values of a block of up to 32 by 32, in rows of its own side or of 8.
type Values = [u16; 1024];

/// Buffers for the steps of a residual.
pub(super) struct Residuals {
    /// 0 between two blocks.
    values: Box<Values>,
    done: Box<Values>,
    /// Those of the last block of luma that chroma may need.
    luma: Box<Values>,
}

#[inline(always)]
fn load(values: &[u16]) -> Short {
    values.first_chunk().map_or(Short::zero(), Samples::load)
}

#[inline(always)]
fn store(lane: Short, values: &mut [u16]) {
    if let Some(values) = values.first_chunk_mut() {
        lane.store(values);
    }
}

impl Residuals {
    pub(super) fn new() -> Self {
        let values = || Box::new([0; 1024]);
        Self {
            values: values(),
            done: values(),
            luma: values(),
        }
    }

    pub(super) fn add<S: Sample>(
        &mut self,
        read: &Read<'_>,
        rows: &mut Rows<'_, S>,
        block: &Residual,
        is_intra: bool,
    ) {
        let sequence = read.sequence;
        let depth = sequence.depth(block.plane.into());
        let words = &read.queue.words[block.from as usize..][..block.count.into()];
        let is_alone = block.cross == 0 && !block.is_kept;
        let (x, y) = (usize::from(block.x), usize::from(block.y));
        let side = 1 << block.size;
        let most = Short::all(S::most(depth).cast_signed());
        if let (How::Cosine, [word], true) = (block.how, words, is_alone)
            && let (0, value) = parts(*word)
        {
            // all are the same
            let value = Short::all(flat(value, depth));
            for row in rows.from(x, y).take(side) {
                add_row(&mut row[..side], most, |_| value);
            }
            return;
        }
        let turns = is_intra && sequence.extras.turns && block.size == 2;
        self.values(words, block, depth, turns);
        if block.cross != 0 {
            self.cross(block, (sequence.depth, sequence.chroma_depth));
        }
        if block.is_kept {
            self.luma.copy_from_slice(&*self.done);
        }
        let stride = side.max(8);
        for (row, values) in rows.from(x, y).zip(self.done.chunks(stride)).take(side) {
            add_row(&mut row[..side], most, |at| load(&values[at..]));
        }
    }

    /// Puts the differences of a block in `done`.
    fn values(&mut self, words: &[u32], block: &Residual, depth: u8, turns: bool) {
        let stride = (1 << block.size).max(8);
        if words.is_empty() {
            self.done[..stride << block.size].fill(0);
            return;
        }
        if matches!(block.how, How::Cosine | How::Sine) {
            self.transform(words, block, depth);
            return;
        }
        let side = 1 << block.size;
        self.done[..stride * side].fill(0);
        let is_scaled = block.how == How::Scaled;
        let (up, down) = (5 + block.size, 20 - depth);
        for &word in words {
            let (place, value) = parts(word);
            let place = if turns { 15 - (place & 15) } else { place };
            let mut value = i32::from(value);
            if is_scaled {
                value = ((value << up) + (1 << down >> 1)) >> down;
            }
            let at = (place >> block.size) * stride + place % side;
            self.done[at & 1023] = value as u16;
        }
        let back = match block.steps {
            Steps::None => return,
            Steps::Across => 1,
            Steps::Down => stride,
        };
        for at in back..stride * side {
            if back == stride || at % stride != 0 {
                self.done[at] = self.done[at].wrapping_add(self.done[at - back]);
            }
        }
    }

    fn transform(&mut self, words: &[u32], block: &Residual, depth: u8) {
        let size = block.size;
        let side = 1_usize << size;
        let stride = side.max(8);
        let at = |place: usize| ((place >> size) * stride + place % side) & 1023;
        // the columns and rows that have any
        let (mut columns, mut rows) = (0, 0);
        for &word in words {
            let (place, value) = parts(word);
            self.values[at(place)] = value as u16;
            columns = columns.max(place % side);
            rows = rows.max(place >> size);
        }
        let shift = u32::from(20 - depth);
        let used = (columns + 1, rows + 1);
        let (values, done) = (&*self.values, &mut *self.done);
        match (block.how, size) {
            (How::Sine, _) => {
                let mut lanes = [0, 1, 2, 3].map(|row| load(&values[8 * row..]));
                for shift in [7, shift] {
                    sine(&mut lanes, shift);
                    lanes = turned_4(lanes);
                }
                keep(lanes, done);
            }
            (_, 2) => {
                let mut lanes = [0, 1, 2, 3].map(|row| load(&values[8 * row..]));
                for (used, shift) in [(4, 7), (4, shift)] {
                    cosine::<Sums, 4>(&mut lanes, Pass { used, shift });
                    lanes = turned_4(lanes);
                }
                keep(lanes, done);
            }
            (_, 3) => whole::<8>(values, done, used, shift),
            (_, 4) => whole::<16>(values, done, used, shift),
            _ => whole::<32>(values, done, used, shift),
        }
        for &word in words {
            self.values[at(parts(word).0)] = 0;
        }
    }

    /// Adds eighths of the differences of luma.
    fn cross(&mut self, block: &Residual, (depth, chroma_depth): (u8, u8)) {
        let stride = (1 << block.size).max(8);
        let values = self.done.iter_mut().zip(self.luma.iter());
        for (value, &luma) in values.take(stride << block.size) {
            let luma = (i32::from(luma.cast_signed()) << chroma_depth) >> depth;
            let more = (i32::from(block.cross) * luma) >> 3;
            *value = value.wrapping_add(more as u16);
        }
    }
}

/// The difference of all samples of a block that has the first coefficient only.
fn flat(value: i16, depth: u8) -> i16 {
    let shift = 20 - depth;
    let across = (64 * i32::from(value) + 64) >> 7;
    ((64 * across + (1 << shift >> 1)) >> shift) as i16
}

#[inline(always)]
fn keep(lanes: [Short; 4], done: &mut Values) {
    for (lane, row) in lanes.into_iter().zip(done.chunks_mut(8)) {
        store(lane, row);
    }
}

#[inline(always)]
fn turned_4([a, b, c, d]: [Short; 4]) -> [Short; 4] {
    let none = Short::zero();
    let [a, b, c, d, ..] = Lane::turned([a, b, c, d, none, none, none, none]);
    [a, b, c, d]
}

/// Columns, then rows, eight at once.
#[inline]
fn whole<const N: usize>(
    values: &Values,
    done: &mut Values,
    (columns, rows): (usize, usize),
    shift: u32,
) {
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    if N > 8
        && let Some(here) = Here::find()
    {
        // SAFETY: AVX2 is there.
        #[allow(unsafe_code)]
        unsafe {
            whole_x86::<N>(here, values, done, (columns, rows), shift);
        }
        return;
    }
    // the columns after the first step, as rows of the next one
    let mut turned = [[Short::zero(); N]; 4];
    for first in (0..columns).step_by(8) {
        let mut lanes = [Short::zero(); N];
        for (lane, row) in lanes.iter_mut().zip(values.chunks(N)).take(rows) {
            *lane = load(&row[first..]);
        }
        let pass = Pass {
            used: rows,
            shift: 7,
        };
        cosine::<Sums, N>(&mut lanes, pass);
        for (eight, turned) in lanes.as_chunks::<8>().0.iter().zip(&mut turned) {
            turned[first..first + 8].copy_from_slice(&Lane::turned(*eight));
        }
    }
    let pass = Pass {
        used: columns,
        shift,
    };
    for (lanes, done) in turned.iter_mut().zip(done.chunks_mut(8 * N)).take(N / 8) {
        cosine::<Sums, N>(lanes, pass);
        for (at, eight) in lanes.as_chunks::<8>().0.iter().enumerate() {
            for (lane, row) in Lane::turned(*eight).into_iter().zip(done.chunks_mut(N)) {
                store(lane, &mut row[8 * at..]);
            }
        }
    }
}

#[inline(always)]
fn add_row<S: Sample>(row: &mut [S], most: Short, of: impl Fn(usize) -> Short) {
    for (at, row) in row.chunks_mut(8).enumerate() {
        by_eight(row, |row| {
            let sum = S::load(row).sum(of(8 * at), i16::MAX.into());
            S::store(sum.within(Short::zero(), most), row);
        });
    }
}
