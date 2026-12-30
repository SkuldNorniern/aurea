//! Turns coefficients into what is added to samples (8.5 of the specification).

use super::levels::parts;
use crate::common::sample::Sample;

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

/// Adds a block of `N` by `N` samples. `AREA` is the square of that.
#[inline(always)]
pub(super) fn add<S: Sample, const N: usize, const AREA: usize>(
    plane: &mut [S],
    spot: Spot,
    words: &[u32],
    depth: u8,
) {
    let most = i32::from(S::most(depth));
    if let [word] = words
        && let (0, value) = parts(*word)
    {
        let value = value.wrapping_add(32) >> 6;
        for row in rows::<_, N>(plane, spot) {
            for sample in row {
                *sample = S::of((sample.value() + value).clamp(0, most));
            }
        }
        return;
    }
    let mut block = [0; AREA];
    for &word in words {
        let (at, value) = parts(word);
        block[at % AREA] = value;
    }
    let mut lines: [[i32; N]; N] = [[0; N]; N];
    for (line, values) in lines.iter_mut().zip(block.as_chunks().0) {
        *line = *values;
    }
    // columns, then rows as columns
    for _ in 0..2 {
        turn(&mut lines);
        lines = across(lines);
    }
    for (row, line) in rows::<_, N>(plane, spot).zip(lines) {
        for (sample, value) in row.iter_mut().zip(line) {
            let value = value.wrapping_add(32) >> 6;
            *sample = S::of((sample.value().wrapping_add(value)).clamp(0, most));
        }
    }
}

#[inline(always)]
fn rows<S, const N: usize>(plane: &mut [S], spot: Spot) -> impl Iterator<Item = &mut [S; N]> {
    let rows = plane[spot.at..].chunks_mut(spot.stride).take(N);
    rows.filter_map(|row| row.first_chunk_mut())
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

#[inline(always)]
fn each<const N: usize>(a: [i32; N], b: [i32; N], by: impl Fn(i32, i32) -> i32) -> [i32; N] {
    let mut out = a;
    for (out, b) in out.iter_mut().zip(b) {
        *out = by(*out, b);
    }
    out
}

#[inline(always)]
fn plus<const N: usize>(a: [i32; N], b: [i32; N]) -> [i32; N] {
    each(a, b, i32::wrapping_add)
}

#[inline(always)]
fn minus<const N: usize>(a: [i32; N], b: [i32; N]) -> [i32; N] {
    each(a, b, i32::wrapping_sub)
}

/// Both with a part of the other: `a` less that of `b`, and `b` and that of `a`.
#[inline(always)]
fn turned<const N: usize>(a: [i32; N], b: [i32; N], shift: u32) -> [[i32; N]; 2] {
    [
        each(a, b, |a, b| (a >> shift).wrapping_sub(b)),
        each(a, b, |a, b| a.wrapping_add(b >> shift)),
    ]
}

/// The transform over lines, of one value of each at once.
#[inline(always)]
fn across<const N: usize>(lines: [[i32; N]; N]) -> [[i32; N]; N] {
    let mut out = lines;
    if N == 4 {
        let even = [plus(lines[0], lines[2]), minus(lines[0], lines[2])];
        let [low, high] = turned(lines[1], lines[3], 1);
        out[0] = plus(even[0], high);
        out[1] = plus(even[1], low);
        out[2] = minus(even[1], low);
        out[3] = minus(even[0], high);
        return out;
    }
    let first = [plus(lines[0], lines[4]), minus(lines[0], lines[4])];
    let [low, high] = turned(lines[2], lines[6], 1);
    let even = [
        plus(first[0], high),
        plus(first[1], low),
        minus(first[1], low),
        minus(first[0], high),
    ];
    let half = |lane: [i32; N]| lane.map(|value| value.wrapping_add(value >> 1));
    let a = minus(minus(lines[5], lines[3]), half(lines[7]));
    let b = minus(plus(lines[1], lines[7]), half(lines[3]));
    let c = plus(minus(lines[7], lines[1]), half(lines[5]));
    let d = plus(plus(lines[3], lines[5]), half(lines[1]));
    let quarter = |lane: [i32; N]| lane.map(|value| value >> 2);
    let odd = [
        minus(d, quarter(a)),
        minus(quarter(b), c),
        plus(b, quarter(c)),
        plus(a, quarter(d)),
    ];
    for (at, (even, odd)) in even.into_iter().zip(odd).enumerate() {
        out[at] = plus(even, odd);
        out[7 - at] = minus(even, odd);
    }
    out
}
