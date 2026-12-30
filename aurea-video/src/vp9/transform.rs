//! Turns coefficients into what is added to a prediction (8.7 of the specification).

use core::array;

use super::residual::{Extent, Kernel};
use super::sample::Sample;
use crate::common::lane::{Lane, Samples, Short};
use crate::common::window::Window;

/// Cosines and sines of 64ths of half a turn, from the 1st to the 32nd, times 16384.
const COSINES: [i32; 33] = [
    16384, 16364, 16305, 16207, 16069, 15893, 15679, 15426, 15137, 14811, 14449, 14053, 13623,
    13160, 12665, 12140, 11585, 11003, 10394, 9760, 9102, 8423, 7723, 7005, 6270, 5520, 4756, 3981,
    3196, 2404, 1606, 804, 0,
];

/// Bits of what the factors are multiplied by.
const BITS: i32 = 14;

const fn cosine(angle: i32) -> i32 {
    let angle = (angle & 127) as usize;
    match angle {
        0..=32 => COSINES[angle],
        33..=64 => -COSINES[64 - angle],
        65..=96 => -COSINES[angle - 64],
        _ => COSINES[128 - angle],
    }
}

const fn sine(angle: i32) -> i32 {
    cosine(angle - 32)
}

/// Turns two values by an angle.
#[inline(always)]
fn turn<L: Lane>(t: &mut [L], a: usize, b: usize, angle: i32) {
    let (x, y) = (t[a], t[b]);
    let (cosine, sine) = (cosine(angle), sine(angle));
    t[a] = x.mix::<BITS>(cosine, y, -sine);
    t[b] = x.mix::<BITS>(sine, y, cosine);
}

/// [`turn`], with the two swapped after it.
#[inline(always)]
fn turn_over<L: Lane>(t: &mut [L], a: usize, b: usize, angle: i32) {
    turn(t, a, b, angle);
    t.swap(a, b);
}

/// The sum of two values in the first, the difference in the second.
#[inline(always)]
fn split<L: Lane>(t: &mut [L], a: usize, b: usize) {
    let (x, y) = (t[a], t[b]);
    t[a] = x.sum(y, i32::MAX);
    t[b] = x.difference(y, i32::MAX);
}

/// As the last step of each cosine transform: the even half and the odd one, from its end.
#[inline(always)]
fn join<L: Lane, const H: usize, const N: usize>(even: [L; H], odd: [L; H]) -> [L; N] {
    array::from_fn(|at| {
        if at < H {
            even[at].sum(odd[H - 1 - at], i32::MAX)
        } else {
            even[N - 1 - at].difference(odd[at - H], i32::MAX)
        }
    })
}

#[inline(always)]
fn cosine_4<L: Lane>([a, b, c, d]: [L; 4]) -> [L; 4] {
    let mut even = [a, c];
    turn_over(&mut even, 0, 1, 16);
    let mut odd = [b, d];
    turn(&mut odd, 0, 1, 24);
    join(even, odd)
}

#[inline(always)]
fn cosine_8<L: Lane>(t: [L; 8]) -> [L; 8] {
    let even = cosine_4([t[0], t[2], t[4], t[6]]);
    let mut odd = [t[1], t[5], t[3], t[7]];
    turn(&mut odd, 0, 3, 28);
    turn(&mut odd, 1, 2, 12);
    split(&mut odd, 0, 1);
    split(&mut odd, 3, 2);
    turn_over(&mut odd, 2, 1, 16);
    join(even, odd)
}

#[inline(always)]
fn cosine_16<L: Lane>(t: [L; 16]) -> [L; 16] {
    let even = cosine_8(array::from_fn(|at| t[2 * at]));
    let mut odd = [t[1], t[9], t[5], t[13], t[3], t[11], t[7], t[15]];
    turn(&mut odd, 0, 7, 30);
    turn(&mut odd, 1, 6, 14);
    turn(&mut odd, 2, 5, 22);
    turn(&mut odd, 3, 4, 6);
    split(&mut odd, 0, 1);
    split(&mut odd, 3, 2);
    split(&mut odd, 4, 5);
    split(&mut odd, 7, 6);
    turn_over(&mut odd, 6, 1, 24);
    turn_over(&mut odd, 2, 5, 72);
    split(&mut odd, 0, 3);
    split(&mut odd, 1, 2);
    split(&mut odd, 7, 4);
    split(&mut odd, 6, 5);
    turn_over(&mut odd, 5, 2, 16);
    turn_over(&mut odd, 4, 3, 16);
    join(even, odd)
}

#[inline(always)]
fn cosine_32<L: Lane>(t: &[L; 32]) -> [L; 32] {
    /// Coefficients of the odd half, and the angles they are turned by.
    const ORDER: [usize; 16] = [1, 17, 9, 25, 5, 21, 13, 29, 3, 19, 11, 27, 7, 23, 15, 31];
    const ANGLES: [i32; 8] = [31, 15, 23, 7, 27, 11, 19, 3];
    let even = cosine_16(array::from_fn(|at| t[2 * at]));
    let mut odd = ORDER.map(|at| t[at]);
    for (at, angle) in ANGLES.into_iter().enumerate() {
        turn(&mut odd, at, 15 - at, angle);
    }
    for at in [0, 4, 8, 12] {
        split(&mut odd, at, at + 1);
        split(&mut odd, at + 3, at + 2);
    }
    turn_over(&mut odd, 14, 1, 28);
    turn_over(&mut odd, 10, 5, 12);
    turn_over(&mut odd, 6, 9, 84);
    turn_over(&mut odd, 2, 13, 68);
    for at in [0, 8] {
        for at in [at, at + 1] {
            let end = 2 * (at / 8 * 8) + 3 - at;
            split(&mut odd, at, end);
            split(&mut odd, end + 4, at + 4);
        }
    }
    turn_over(&mut odd, 13, 2, 24);
    turn_over(&mut odd, 12, 3, 24);
    turn_over(&mut odd, 5, 10, 72);
    turn_over(&mut odd, 4, 11, 72);
    for at in 0..4 {
        split(&mut odd, at, 7 - at);
        split(&mut odd, 15 - at, 8 + at);
    }
    for at in 0..4 {
        turn_over(&mut odd, 11 - at, 4 + at, 16);
    }
    join(even, odd)
}

#[inline(always)]
fn sine_4<L: Lane>([a, b, c, d]: [L; 4]) -> [L; 4] {
    const SINES: [i32; 4] = [5283, 9929, 13377, 15212];
    let [one, two, three, four] = SINES;
    let of = |by| L::mix_4::<BITS>([a, b, c, d], by);
    [
        of([one, three, four, two]),
        of([two, three, -one, -four]),
        of([three, 0, -three, three]),
        of([four, -three, two, -one]),
    ]
}

/// Turns the pair at `a` and the pair at `b`, and leaves their sum and difference, all in one.
#[inline(always)]
fn turn_both<L: Lane>(t: &mut [L], a: usize, b: usize, angles: [i32; 2]) {
    let four = [t[a], t[a + 1], t[b], t[b + 1]];
    let [first, second] = angles.map(|angle| (cosine(angle), sine(angle)));
    let of = |by| L::mix_4::<BITS>(four, by);
    t[a] = of([first.1, first.0, second.1, second.0]);
    t[a + 1] = of([first.0, -first.1, second.0, -second.1]);
    t[b] = of([first.1, first.0, -second.1, -second.0]);
    t[b + 1] = of([first.0, -first.1, -second.0, second.1]);
}

#[inline(always)]
fn negative<L: Lane>(lane: L) -> L {
    L::zero().difference(lane, i32::MAX)
}

#[inline(always)]
fn sine_8<L: Lane>(t: [L; 8]) -> [L; 8] {
    let mut t = [t[7], t[0], t[5], t[2], t[3], t[4], t[1], t[6]];
    turn_both(&mut t, 0, 4, [30, 14]);
    turn_both(&mut t, 2, 6, [22, 6]);
    turn_both(&mut t, 4, 6, [24, -8]);
    split(&mut t, 0, 2);
    split(&mut t, 1, 3);
    turn_over(&mut t, 2, 3, 16);
    turn_over(&mut t, 6, 7, 16);
    let [a, b, c, d, e, f, g, h] = t;
    [
        a,
        negative(e),
        g,
        negative(c),
        d,
        negative(h),
        f,
        negative(b),
    ]
}

#[inline(always)]
fn sine_16<L: Lane>(t: &[L; 16]) -> [L; 16] {
    let mut t: [L; 16] = array::from_fn(|at| if at % 2 == 0 { t[15 - at] } else { t[at - 1] });
    turn_both(&mut t, 0, 8, [31, 15]);
    turn_both(&mut t, 2, 10, [27, 11]);
    turn_both(&mut t, 4, 12, [23, 7]);
    turn_both(&mut t, 6, 14, [19, 3]);
    turn_both(&mut t, 8, 12, [28, -4]);
    turn_both(&mut t, 10, 14, [12, -20]);
    for at in 0..4 {
        split(&mut t, at, 4 + at);
    }
    turn_both(&mut t, 4, 6, [24, -8]);
    turn_both(&mut t, 12, 14, [24, -8]);
    for at in [0, 1, 8, 9] {
        split(&mut t, at, 2 + at);
    }
    turn(&mut t, 2, 3, 48);
    turn(&mut t, 6, 7, 112);
    turn(&mut t, 10, 11, 112);
    turn(&mut t, 14, 15, 48);
    let not = |at: usize| negative(t[at]);
    [
        t[0],
        not(8),
        t[12],
        not(4),
        t[6],
        t[14],
        t[10],
        t[2],
        t[3],
        t[11],
        t[15],
        t[7],
        t[5],
        not(13),
        t[9],
        not(1),
    ]
}

/// Transforms all of `lanes`, 4 to 32 of them.
#[inline(always)]
fn inverse<L: Lane>(lanes: &mut [L], sines: bool) {
    if let Ok(four) = <&mut [L; 4]>::try_from(&mut *lanes) {
        *four = if sines {
            sine_4(*four)
        } else {
            cosine_4(*four)
        };
    } else if let Ok(eight) = <&mut [L; 8]>::try_from(&mut *lanes) {
        *eight = if sines {
            sine_8(*eight)
        } else {
            cosine_8(*eight)
        };
    } else if let Ok(more) = <&mut [L; 16]>::try_from(&mut *lanes) {
        *more = if sines {
            sine_16(more)
        } else {
            cosine_16(*more)
        };
    } else if let Ok(all) = <&mut [L; 32]>::try_from(lanes) {
        *all = cosine_32(all);
    }
}

/// Where a transform goes.
#[derive(Clone, Copy)]
pub(super) struct Target {
    pub(super) x: usize,
    pub(super) y: usize,
    /// As a power of two of 4 samples.
    pub(super) size: u8,
    pub(super) depth: u8,
}

/// Transforms `values`, by column and then row, and adds them to `plane`. They are 0 after it.
pub(super) fn add<S: Sample>(
    plane: &mut Window<'_, S>,
    target: Target,
    kernel: Kernel,
    extent: Extent,
    values: &mut [i32; 1024],
) {
    let side = 4 << target.size;
    let shift = [4, 5, 6, 6][usize::from(target.size)];
    if extent.places == 0 && kernel == Kernel::default() {
        let flat = |value: i32| ((i64::from(value) * 11585 + (1 << 13)) >> BITS) as i32;
        let value = flat(flat(values[0]));
        values[0] = 0;
        add_flat(plane, target, (value + (1 << shift >> 1)) >> shift);
        return;
    }
    // up to which row and column there are some, which are the low and the high bits
    let bits = |places: usize| (places + 1).next_power_of_two();
    let rows = bits(extent.places & (side - 1));
    let columns = bits(extent.places / side);
    let mut middle = [[S::Lanes::zero(); 32]; 4];
    let mut lanes = [S::Lanes::zero(); 32];
    for top in (0..rows).step_by(8) {
        for (lane, column) in lanes
            .iter_mut()
            .zip(values.chunks_exact_mut(side))
            .take(columns)
        {
            let mut part = [0; 8];
            let len = side.min(8);
            part[..len].copy_from_slice(&column[top..top + len]);
            column[top..top + len].fill(0);
            *lane = S::Lanes::new(part);
        }
        lanes[columns..side].fill(S::Lanes::zero());
        inverse(&mut lanes[..side], kernel.across);
        for (part, lanes) in middle.iter_mut().zip(lanes[..side].chunks(8)) {
            let lane = |at: usize| lanes.get(at).copied().unwrap_or(S::Lanes::zero());
            part[top..top + 8].copy_from_slice(&S::Lanes::turned(array::from_fn(lane)));
        }
    }
    for (part, lanes) in middle.iter_mut().enumerate().take(side.div_ceil(8)) {
        inverse(&mut lanes[..side], kernel.down);
        for (at, lane) in lanes[..side].iter().enumerate() {
            let row = plane.row_mut(target.x + 8 * part, target.y + at, side.min(8));
            let most = S::most(target.depth);
            let add = |samples: &mut [S; 8]| {
                let mut wide = S::widened(samples);
                match target.size {
                    0 => lane.add_to::<4>(&mut wide, most),
                    1 => lane.add_to::<5>(&mut wide, most),
                    _ => lane.add_to::<6>(&mut wide, most),
                }
                S::store(Short::load(&wide), samples);
            };
            by_eight(row, add);
        }
    }
}

/// Does `change` to 8 samples, or to 4 and any others.
#[inline(always)]
pub(super) fn by_eight<S: Sample>(row: &mut [S], change: impl FnOnce(&mut [S; 8])) {
    if let Some(row) = row.first_chunk_mut::<8>() {
        change(row);
    } else if let Some(row) = row.first_chunk_mut::<4>() {
        let mut whole = [S::default(); 8];
        whole[..4].copy_from_slice(row);
        change(&mut whole);
        row.copy_from_slice(&whole[..4]);
    }
}

/// Adds the same to all samples.
fn add_flat<S: Sample>(plane: &mut Window<'_, S>, target: Target, value: i32) {
    let side = 4 << target.size;
    let most = i32::from(S::most(target.depth));
    let value = value.clamp(-most, most) as i16;
    let (by, zero, most) = (Short::all(value), Short::zero(), Short::all(most as i16));
    for row in plane.below_mut(target.x, target.y).take(side) {
        for part in row[..side].chunks_mut(8) {
            by_eight(part, |samples| {
                let sum = S::load(samples).plus(by).within(zero, most);
                S::store(sum, samples);
            });
        }
    }
}

/// The transform of a block without losses.
pub(super) fn add_lossless<S: Sample>(
    plane: &mut Window<'_, S>,
    target: Target,
    values: &mut [i32; 1024],
) {
    let mut block = [[0; 4]; 4];
    for (row, out) in block.iter_mut().enumerate() {
        *out = walsh(array::from_fn(|column| values[4 * column + row]), 2);
    }
    values[..16].fill(0);
    let most = i32::from(S::most(target.depth));
    let columns: [_; 4] = array::from_fn(|column| walsh(block.map(|row| row[column]), 0));
    for (at, row) in plane.below_mut(target.x, target.y).take(4).enumerate() {
        for (sample, column) in row.iter_mut().zip(&columns) {
            let sum = sample.value().wrapping_add(column[at]);
            *sample = S::of(sum.clamp(0, most));
        }
    }
}

fn walsh(t: [i32; 4], shift: u32) -> [i32; 4] {
    let [a, c, d, b] = t.map(|value| value >> shift);
    let a = a.wrapping_add(c);
    let d = d.wrapping_sub(b);
    let half = a.wrapping_sub(d) >> 1;
    let b = half.wrapping_sub(b);
    let c = half.wrapping_sub(c);
    [a.wrapping_sub(b), b, c, d.wrapping_add(c)]
}
