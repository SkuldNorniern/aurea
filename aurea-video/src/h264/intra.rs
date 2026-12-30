//! Prediction from the samples beside a block (8.3 of the specification).

use super::cell::beside::{CORNER, LEFT, TOP};
use super::transform::Spot;
use crate::common::sample::Sample;

/// The samples beside a block of 4 by 4 or 8 by 8, and which of them there are.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Has {
    pub(super) left: bool,
    pub(super) top: bool,
    /// Behind the ones above.
    pub(super) right: bool,
    pub(super) corner: bool,
}

/// The samples around a block in a line: from the lowest at the left over the corner to the last one
/// behind those above. As long as those of 8 by 8 need, with the corner in the middle.
type Line = [i32; 25];

/// Where the corner is in a line.
const MIDDLE: usize = 8;

fn line<S: Sample>(plane: &[S], spot: Spot, side: usize, has: Has) -> Line {
    let mut line = [0; 25];
    if has.left {
        for row in 0..side {
            line[MIDDLE - 1 - row] = plane[spot.at + row * spot.stride - 1].value();
        }
    }
    if has.corner {
        line[MIDDLE] = plane[spot.at - spot.stride - 1].value();
    }
    if has.top {
        let count = if has.right { 2 * side } else { side };
        let above = &plane[spot.at - spot.stride..][..count];
        for (out, sample) in line[MIDDLE + 1..].iter_mut().zip(above) {
            *out = sample.value();
        }
        let last = line[MIDDLE + count];
        line[MIDDLE + 1 + count..=MIDDLE + 2 * side].fill(last);
    }
    line
}

const fn soft(a: i32, b: i32, c: i32) -> i32 {
    (a + 2 * b + c + 2) >> 2
}

/// The line of 8 by 8 with its samples mixed (8.3.2.2.1).
fn smoothed(line: &Line, has: Has) -> Line {
    let mut out = *line;
    let end = MIDDLE + 16;
    for at in 1..end {
        out[at] = soft(line[at - 1], line[at], line[at + 1]);
    }
    let ends = |own: i32, next: i32| (3 * own + next + 2) >> 2;
    out[0] = ends(line[0], line[1]);
    out[end] = ends(line[end], line[end - 1]);
    if !has.corner {
        out[MIDDLE - 1] = ends(line[MIDDLE - 1], line[MIDDLE - 2]);
        out[MIDDLE + 1] = ends(line[MIDDLE + 1], line[MIDDLE + 2]);
    }
    out[MIDDLE] = match (has.left, has.top) {
        (true, true) => out[MIDDLE],
        (true, false) => ends(line[MIDDLE], line[MIDDLE - 1]),
        _ => ends(line[MIDDLE], line[MIDDLE + 1]),
    };
    out
}

/// Predicts a block of `N` by `N`.
pub(super) fn block<S: Sample, const N: usize>(
    plane: &mut [S],
    spot: Spot,
    mode: u8,
    has: Has,
    depth: u8,
) {
    let mut line = line(plane, spot, N, has);
    if N == 8 {
        line = smoothed(&line, has);
    }
    let mut out = [[0; N]; N];
    match mode {
        0 => out.fill(row(&line, MIDDLE + 1)),
        1 => {
            for (y, out) in out.iter_mut().enumerate() {
                out.fill(line[MIDDLE - 1 - y]);
            }
        }
        2 => {
            let top = has.top.then(|| line[MIDDLE + 1..].iter().take(N).sum());
            let left = has.left.then(|| line[MIDDLE - N..MIDDLE].iter().sum());
            out.fill([mean(left, top, N as i32, depth); N]);
        }
        _ => slanted(&line, mode, &mut out),
    }
    for (row, out) in plane[spot.at..].chunks_mut(spot.stride).zip(out) {
        for (sample, value) in row.iter_mut().zip(out) {
            *sample = S::of(value);
        }
    }
}

#[inline(always)]
fn row<const N: usize>(line: &[i32; 25], from: usize) -> [i32; N] {
    line[from..].first_chunk().copied().unwrap_or([0; N])
}

/// The mean of sums of `count` samples, or the middle value without any.
fn mean(left: Option<i32>, top: Option<i32>, count: i32, depth: u8) -> i32 {
    match (left, top) {
        (Some(left), Some(top)) => (left + top + count) / (2 * count),
        (Some(one), None) | (None, Some(one)) => (one + count / 2) / count,
        (None, None) => 1 << (depth - 1),
    }
}

/// The modes that go on in some direction.
#[inline(always)]
fn slanted<const N: usize>(line: &Line, mode: u8, out: &mut [[i32; N]; N]) {
    let mut soft_line = [0; 25];
    let mut halves = [0; 25];
    for at in 1..24 {
        soft_line[at] = soft(line[at - 1], line[at], line[at + 1]);
        halves[at] = (line[at] + line[at + 1] + 1) >> 1;
    }
    halves[0] = (line[0] + line[1] + 1) >> 1;
    let last = MIDDLE + 2 * N;
    soft_line[last] = (line[last - 1] + 3 * line[last] + 2) >> 2;
    match mode {
        3 => {
            for (y, out) in out.iter_mut().enumerate() {
                *out = row(&soft_line, MIDDLE + 2 + y);
            }
        }
        4 => {
            for (y, out) in out.iter_mut().enumerate() {
                *out = row(&soft_line, MIDDLE - y);
            }
        }
        7 => {
            for (y, out) in out.iter_mut().enumerate() {
                *out = if y % 2 == 0 {
                    row(&halves, MIDDLE + 1 + y / 2)
                } else {
                    row(&soft_line, MIDDLE + 2 + y / 2)
                };
            }
        }
        _ => steep(line, mode, [&soft_line, &halves], out),
    }
}

/// The modes between the straight ones and those of 45 degrees.
#[inline(always)]
fn steep<const N: usize>(
    line: &Line,
    mode: u8,
    [soft, halves]: [&Line; 2],
    out: &mut [[i32; N]; N],
) {
    for (y, out) in out.iter_mut().enumerate() {
        for (x, out) in out.iter_mut().enumerate() {
            *out = match mode {
                5 if 2 * x + 1 < y => soft[MIDDLE + 1 + 2 * x - y],
                5 if y % 2 == 0 => halves[MIDDLE + x - y / 2],
                5 => soft[MIDDLE + x - y / 2],
                6 if 2 * y + 1 < x => soft[MIDDLE + x - 1 - 2 * y],
                6 if x % 2 == 0 => halves[MIDDLE - 1 + x / 2 - y],
                6 => soft[MIDDLE + x / 2 - y],
                _ => upwards::<N>(line, [soft, halves], x + 2 * y),
            };
        }
    }
}

/// A sample of the mode that goes up from the left, so many steps on.
#[inline(always)]
fn upwards<const N: usize>(line: &Line, [soft, halves]: [&Line; 2], at: usize) -> i32 {
    let first = MIDDLE - N;
    match at {
        _ if at > 2 * N - 3 => line[first],
        _ if at == 2 * N - 3 => (line[first + 1] + 3 * line[first] + 2) >> 2,
        _ if at.is_multiple_of(2) => halves[MIDDLE - 2 - at / 2],
        _ => soft[MIDDLE - 2 - at / 2],
    }
}

/// Predicts luma of a whole macroblock.
pub(super) fn whole<S: Sample>(plane: &mut [S], spot: Spot, mode: u8, has: u8, depth: u8) {
    match mode {
        0 => down::<S, 16>(plane, spot, 16),
        1 => across::<S, 16>(plane, spot, 16),
        2 => {
            let left = (has & LEFT == LEFT).then(|| left_sum(plane, spot, 16));
            let top = (has & TOP != 0).then(|| top_sum(plane, spot, 16));
            let value = S::of(mean(left, top, 16, depth));
            for row in plane[spot.at..].chunks_mut(spot.stride).take(16) {
                row[..16].fill(value);
            }
        }
        _ => slope(plane, spot, (16, 16), depth),
    }
}

/// Predicts a plane of chroma with 8 columns and so many rows.
pub(super) fn chroma<S: Sample>(
    plane: &mut [S],
    spot: Spot,
    rows: usize,
    (mode, has): (u8, u8),
    depth: u8,
) {
    match mode {
        0 => chroma_means(plane, spot, rows, has, depth),
        1 => across::<S, 8>(plane, spot, rows),
        2 => down::<S, 8>(plane, spot, rows),
        _ => slope(plane, spot, (8, rows), depth),
    }
}

/// Whether a mode for a whole macroblock looks at samples that there are.
pub(super) const fn is_possible(needs: u8, has: u8) -> bool {
    needs & !has == 0
}

/// What the modes of whole luma and of chroma need.
pub(super) const WHOLE_NEEDS: [u8; 4] = [TOP, LEFT, 0, TOP | LEFT | CORNER];
pub(super) const CHROMA_NEEDS: [u8; 4] = [0, LEFT, TOP, TOP | LEFT | CORNER];

fn down<S: Sample, const N: usize>(plane: &mut [S], spot: Spot, rows: usize) {
    let (above, plane) = plane.split_at_mut(spot.at);
    let above: [S; N] = above[spot.at - spot.stride..]
        .first_chunk()
        .copied()
        .unwrap_or([S::default(); N]);
    for row in plane.chunks_mut(spot.stride).take(rows) {
        row[..N].copy_from_slice(&above);
    }
}

fn across<S: Sample, const N: usize>(plane: &mut [S], spot: Spot, rows: usize) {
    for row in plane[spot.at - 1..].chunks_mut(spot.stride).take(rows) {
        let value = row[0];
        row[1..=N].fill(value);
    }
}

fn left_sum<S: Sample>(plane: &[S], spot: Spot, rows: usize) -> i32 {
    let rows = plane[spot.at - 1..].chunks(spot.stride).take(rows);
    rows.map(|row| row[0].value()).sum()
}

fn top_sum<S: Sample>(plane: &[S], spot: Spot, columns: usize) -> i32 {
    let above = &plane[spot.at - spot.stride..][..columns];
    above.iter().map(|sample| sample.value()).sum()
}

/// The mean beside each 4 by 4 of chroma.
fn chroma_means<S: Sample>(plane: &mut [S], spot: Spot, rows: usize, has: u8, depth: u8) {
    let mut values = [0; 8];
    for (at, value) in values.iter_mut().enumerate().take(rows / 2) {
        let (column, row) = (at % 2, at / 2);
        // rows of luma beside it
        let bits = if rows == 8 { 3 << (2 * row) } else { 1 << row };
        let left = (has & bits == bits).then(|| left_sum(plane, spot.moved(0, 4 * row), 4));
        let top = (has & TOP != 0).then(|| top_sum(plane, spot.moved(4 * column, 0), 4));
        *value = match (column, row) {
            (1, 0) if top.is_some() => mean(None, top, 4, depth),
            (0, 1..) if left.is_some() => mean(left, None, 4, depth),
            _ => mean(left, top, 4, depth),
        };
    }
    let plane = plane[spot.at..].chunks_mut(spot.stride).take(rows);
    for (y, row) in plane.enumerate() {
        for (x, part) in row[..8].chunks_mut(4).enumerate() {
            part.fill(S::of(values[y / 4 * 2 + x]));
        }
    }
}

/// An even slope through the samples beside a macroblock.
fn slope<S: Sample>(plane: &mut [S], spot: Spot, (width, height): (usize, usize), depth: u8) {
    let above = spot.at - spot.stride;
    let top = |x: usize| plane[above + x - 1].value();
    let left = |y: usize| plane[above + y * spot.stride - 1].value();
    let rise = |side: usize, of: &dyn Fn(usize) -> i32| {
        let half = side / 2;
        let sum: i32 = (1..=half)
            .map(|at| at as i32 * (of(half + at) - of(half - at)))
            .sum();
        let by = if side == 16 { 5 } else { 34 };
        (by * sum + 32) >> 6
    };
    let (across, down) = (rise(width, &top), rise(height, &left));
    let last = 16 * (left(height) + top(width));
    let most = i32::from(S::most(depth));
    let first = last + 16 - across * (width as i32 / 2 - 1) - down * (height as i32 / 2 - 1);
    for (y, row) in plane[spot.at..]
        .chunks_mut(spot.stride)
        .take(height)
        .enumerate()
    {
        let from = first + down * y as i32;
        for (x, sample) in row[..width].iter_mut().enumerate() {
            *sample = S::of(((from + across * x as i32) >> 5).clamp(0, most));
        }
    }
}
