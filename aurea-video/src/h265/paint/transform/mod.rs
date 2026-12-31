//! Turns coefficients into differences (8.6.4 of the specification).

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
#[allow(unsafe_code)]
pub(super) mod x86;

use crate::common::lane::{Short, Sums, Total};

/// Factors by coefficient, for the first 16 values of 32.
#[rustfmt::skip]
const FACTORS: [[i16; 16]; 32] = [
    [64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64],
    [90, 90, 88, 85, 82, 78, 73, 67, 61, 54, 46, 38, 31, 22, 13, 4],
    [90, 87, 80, 70, 57, 43, 25, 9, -9, -25, -43, -57, -70, -80, -87, -90],
    [90, 82, 67, 46, 22, -4, -31, -54, -73, -85, -90, -88, -78, -61, -38, -13],
    [89, 75, 50, 18, -18, -50, -75, -89, -89, -75, -50, -18, 18, 50, 75, 89],
    [88, 67, 31, -13, -54, -82, -90, -78, -46, -4, 38, 73, 90, 85, 61, 22],
    [87, 57, 9, -43, -80, -90, -70, -25, 25, 70, 90, 80, 43, -9, -57, -87],
    [85, 46, -13, -67, -90, -73, -22, 38, 82, 88, 54, -4, -61, -90, -78, -31],
    [83, 36, -36, -83, -83, -36, 36, 83, 83, 36, -36, -83, -83, -36, 36, 83],
    [82, 22, -54, -90, -61, 13, 78, 85, 31, -46, -90, -67, 4, 73, 88, 38],
    [80, 9, -70, -87, -25, 57, 90, 43, -43, -90, -57, 25, 87, 70, -9, -80],
    [78, -4, -82, -73, 13, 85, 67, -22, -88, -61, 31, 90, 54, -38, -90, -46],
    [75, -18, -89, -50, 50, 89, 18, -75, -75, 18, 89, 50, -50, -89, -18, 75],
    [73, -31, -90, -22, 78, 67, -38, -90, -13, 82, 61, -46, -88, -4, 85, 54],
    [70, -43, -87, 9, 90, 25, -80, -57, 57, 80, -25, -90, -9, 87, 43, -70],
    [67, -54, -78, 38, 85, -22, -90, 4, 90, 13, -88, -31, 82, 46, -73, -61],
    [64, -64, -64, 64, 64, -64, -64, 64, 64, -64, -64, 64, 64, -64, -64, 64],
    [61, -73, -46, 82, 31, -88, -13, 90, -4, -90, 22, 85, -38, -78, 54, 67],
    [57, -80, -25, 90, -9, -87, 43, 70, -70, -43, 87, 9, -90, 25, 80, -57],
    [54, -85, -4, 88, -46, -61, 82, 13, -90, 38, 67, -78, -22, 90, -31, -73],
    [50, -89, 18, 75, -75, -18, 89, -50, -50, 89, -18, -75, 75, 18, -89, 50],
    [46, -90, 38, 54, -90, 31, 61, -88, 22, 67, -85, 13, 73, -82, 4, 78],
    [43, -90, 57, 25, -87, 70, 9, -80, 80, -9, -70, 87, -25, -57, 90, -43],
    [38, -88, 73, -4, -67, 90, -46, -31, 85, -78, 13, 61, -90, 54, 22, -82],
    [36, -83, 83, -36, -36, 83, -83, 36, 36, -83, 83, -36, -36, 83, -83, 36],
    [31, -78, 90, -61, 4, 54, -88, 82, -38, -22, 73, -90, 67, -13, -46, 85],
    [25, -70, 90, -80, 43, 9, -57, 87, -87, 57, -9, -43, 80, -90, 70, -25],
    [22, -61, 85, -90, 73, -38, -4, 46, -78, 90, -82, 54, -13, -31, 67, -88],
    [18, -50, 75, -89, 89, -75, 50, -18, -18, 50, -75, 89, -89, 75, -50, 18],
    [13, -38, 61, -78, 88, -90, 85, -73, 54, -31, 4, 22, -46, 67, -82, 90],
    [9, -25, 43, -57, 70, -80, 87, -90, 90, -87, 80, -70, 57, -43, 25, -9],
    [4, -13, 22, -31, 38, -46, 54, -61, 67, -73, 78, -82, 85, -88, 90, -90],
];

/// The steps of a transform.
#[derive(Clone, Copy)]
pub(super) struct Pass {
    /// How many of the first coefficients there are.
    pub(super) used: usize,
    /// Bits that are taken away at the end.
    pub(super) shift: u32,
}

/// The transform of `N` lanes, 4, 8, 16 or 32, in place.
#[inline(always)]
pub(super) fn cosine<T: Total, const N: usize>(lanes: &mut [T::Lane; N], pass: Pass) {
    let none = T::of([lanes[0]; 2], [0; 2]);
    let first = T::of([lanes[0], lanes[N / 2]], [64, 64]).more(1 << pass.shift >> 1);
    let second = T::of([lanes[0], lanes[N / 2]], [64, -64]).more(1 << pass.shift >> 1);
    let mut sums = [none; N];
    sums[0] = first;
    sums[1] = second;
    let mut size = 4;
    while size <= N {
        let (half, step) = (size / 2, N / size);
        let mut odds = [none; 16];
        for (at, odd) in odds[..half].iter_mut().enumerate() {
            let mut from = step;
            while from < pass.used {
                let factor = |from: usize| FACTORS[from * 32 / N][at];
                let next = from + 2 * step;
                let pair = [lanes[from], lanes[next]];
                *odd = odd.plus(T::of(pair, [factor(from), factor(next)]));
                from += 4 * step;
            }
        }
        for at in 0..half {
            let (even, odd) = (sums[at], odds[at]);
            sums[at] = even.plus(odd);
            sums[size - 1 - at] = even.minus(odd);
        }
        size *= 2;
    }
    for (lane, sum) in lanes.iter_mut().zip(sums) {
        *lane = sum.right(pass.shift);
    }
}

/// The transform of small intra blocks of luma.
#[inline(always)]
pub(super) fn sine([a, b, c, d]: &mut [Short; 4], shift: u32) {
    let of = |by: [i16; 4]| {
        let sum = Sums::of([*a, *b], [by[0], by[1]]).plus(Sums::of([*c, *d], [by[2], by[3]]));
        sum.more(1 << shift >> 1).right(shift)
    };
    let done = [
        of([29, 74, 84, 55]),
        of([55, 74, -29, -84]),
        of([74, 0, -74, 74]),
        of([84, -74, 55, -29]),
    ];
    [*a, *b, *c, *d] = done;
}
