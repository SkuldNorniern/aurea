//! Turns coefficients into what is added to samples (8.5 of the specification).

use core::array;

use super::levels::parts;
use crate::common::lane::{Lane, Samples, Short};
use crate::common::sample::{Sample, by_eight};

/// Where samples are in a plane.
#[derive(Clone, Copy, Debug)]
pub(super) struct Spot {
    pub(super) at: usize,
    /// From one row to the next.
    pub(super) stride: usize,
}

impl Spot {
    /// Where a macroblock is, whose rows take turns when it is of a field.
    pub(super) const fn of(
        (column, row): (usize, usize),
        is_field: bool,
        (width, height): (usize, usize),
        stride: usize,
    ) -> Self {
        let (row, step) = if is_field {
            ((row & !1) * height + row % 2, 2)
        } else {
            (row * height, 1)
        };
        Self {
            at: row * stride + column * width,
            stride: step * stride,
        }
    }

    pub(super) const fn moved(self, x: usize, y: usize) -> Self {
        Self {
            at: self.at + y * self.stride + x,
            stride: self.stride,
        }
    }
}

/// Adds a block of `N` by `N` samples, 4 or 8. `AREA` is the square of that.
#[inline(always)]
pub(super) fn add<S: Sample, const N: usize, const AREA: usize>(
    plane: &mut [S],
    spot: Spot,
    words: &[u32],
    depth: u8,
) {
    let window = &mut plane[spot.at..];
    if let [word] = words
        && let (0, value) = parts(*word)
    {
        let value = Short::new([value.wrapping_add(32) >> 6; 8]);
        add_lines::<S, N>(window, spot.stride, [value; N], depth);
        return;
    }
    let mut block = [0; AREA];
    for &word in words {
        let (at, value) = parts(word);
        block[at % AREA] = value;
    }
    let rows = block.as_chunks::<N>().0;
    let mut lines = [Short::zero(); N];
    if N == 8 && depth == 8 {
        // values of streams that are whole fit in 16 bits
        let mut lanes = [Short::zero(); 8];
        for (lane, row) in lanes.iter_mut().zip(rows) {
            *lane = Short::new(array::from_fn(|at| row[at]));
        }
        for _ in 0..2 {
            lanes = eight(Lane::turned(lanes));
        }
        for (line, lane) in lines.iter_mut().zip(lanes) {
            *line = lane.round(6, 0);
        }
    } else {
        let mut whole = [[0; N]; N];
        for (line, row) in whole.iter_mut().zip(rows) {
            *line = *row;
        }
        // columns, then rows as columns
        for _ in 0..2 {
            turn(&mut whole);
            whole = across(whole);
        }
        for (line, values) in lines.iter_mut().zip(whole) {
            let value = |at: usize| values[at % N].wrapping_add(32) >> 6;
            *line = Short::new(array::from_fn(value));
        }
    }
    add_lines::<S, N>(window, spot.stride, lines, depth);
}

/// Adds the first `N` values of each line to a row of samples.
#[inline(always)]
fn add_lines<S: Sample, const N: usize>(
    samples: &mut [S],
    stride: usize,
    lines: [Short; N],
    depth: u8,
) {
    let most = Short::all(S::most(depth).cast_signed());
    let samples = &mut samples[..(N - 1) * stride + N];
    for (at, line) in lines.into_iter().enumerate() {
        by_eight(&mut samples[at * stride..][..N], |row| {
            let sum = S::load(row).sum(line, i16::MAX.into());
            S::store(sum.within(Short::zero(), most), row);
        });
    }
}

#[inline(always)]
fn turn<const N: usize>(lines: &mut [[i32; N]; N]) {
    let before = *lines;
    for (row, line) in lines.iter_mut().enumerate() {
        for (column, value) in line.iter_mut().enumerate() {
            *value = before[column][row];
        }
    }
}

/// Values that go through the transform together, one of each line.
trait Values: Copy {
    fn plus(self, other: Self) -> Self;

    fn minus(self, other: Self) -> Self;

    /// Without the lowest `N` bits, rounded down.
    fn right<const N: i32>(self) -> Self;
}

impl<const COUNT: usize> Values for [i32; COUNT] {
    #[inline(always)]
    fn plus(mut self, other: Self) -> Self {
        for (value, other) in self.iter_mut().zip(other) {
            *value = value.wrapping_add(other);
        }
        self
    }

    #[inline(always)]
    fn minus(mut self, other: Self) -> Self {
        for (value, other) in self.iter_mut().zip(other) {
            *value = value.wrapping_sub(other);
        }
        self
    }

    #[inline(always)]
    fn right<const N: i32>(mut self) -> Self {
        for value in &mut self {
            *value >>= N;
        }
        self
    }
}

impl Values for Short {
    #[inline(always)]
    fn plus(self, other: Self) -> Self {
        Samples::plus(self, other)
    }

    #[inline(always)]
    fn minus(self, other: Self) -> Self {
        Samples::minus(self, other)
    }

    #[inline(always)]
    fn right<const N: i32>(self) -> Self {
        Samples::right::<N>(self)
    }
}

/// The transform over lines.
#[inline(always)]
fn across<const N: usize>(lines: [[i32; N]; N]) -> [[i32; N]; N] {
    let mut out = lines;
    if let Some(lines) = lines.first_chunk().filter(|_| N == 4) {
        out.copy_from_slice(&four(*lines));
    } else if let Some(lines) = lines.first_chunk() {
        out.copy_from_slice(&eight(*lines));
    }
    out
}

#[inline(always)]
fn four<V: Values>([a, b, c, d]: [V; 4]) -> [V; 4] {
    let even = [a.plus(c), a.minus(c)];
    let (low, high) = (b.right::<1>().minus(d), b.plus(d.right::<1>()));
    [
        even[0].plus(high),
        even[1].plus(low),
        even[1].minus(low),
        even[0].minus(high),
    ]
}

#[inline(always)]
fn eight<V: Values>(lines: [V; 8]) -> [V; 8] {
    let even = four([lines[0], lines[2], lines[4], lines[6]]);
    let half = |lane: V| lane.plus(lane.right::<1>());
    let a = lines[5].minus(lines[3]).minus(half(lines[7]));
    let b = lines[1].plus(lines[7]).minus(half(lines[3]));
    let c = lines[7].minus(lines[1]).plus(half(lines[5]));
    let d = lines[3].plus(lines[5]).plus(half(lines[1]));
    let odd = [
        d.minus(a.right::<2>()),
        b.right::<2>().minus(c),
        b.plus(c.right::<2>()),
        a.plus(d.right::<2>()),
    ];
    [
        even[0].plus(odd[0]),
        even[1].plus(odd[1]),
        even[2].plus(odd[2]),
        even[3].plus(odd[3]),
        even[3].minus(odd[3]),
        even[2].minus(odd[2]),
        even[1].minus(odd[1]),
        even[0].minus(odd[0]),
    ]
}
