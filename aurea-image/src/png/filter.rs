//! Scanline filters. Each row is a filter type byte and the row's bytes, predicted from the bytes
//! `bpp` before it in the row and the row above. Rows go a pixel at a time for 3 and 4 byte
//! pixels, so the compiler can vectorize them.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless
)]

use crate::Error;
use alloc::vec::Vec;

pub(super) fn unfilter(kind: u8, row: &mut [u8], above: &[u8], bpp: usize) -> Result<(), Error> {
    if above.len() != row.len() {
        return Err(Error::Damaged);
    }
    match (kind, bpp) {
        (0, _) => {}
        (2, _) => {
            for (byte, &up) in row.iter_mut().zip(above) {
                *byte = byte.wrapping_add(up);
            }
        }
        (1, 4) => sub::<4>(row),
        (1, 3) => sub::<3>(row),
        (3, 4) => average::<4>(row, above),
        (3, 3) => average::<3>(row, above),
        (4, 4) => paeth_row::<4>(row, above),
        (4, 3) => paeth_row::<3>(row, above),
        (1 | 3 | 4, _) => any_bpp(kind, row, above, bpp),
        _ => return Err(Error::Damaged),
    }
    Ok(())
}

fn sub<const N: usize>(row: &mut [u8]) {
    let (pixels, _) = row.as_chunks_mut::<N>();
    let mut left = [0u8; N];
    for pixel in pixels {
        for k in 0..N {
            pixel[k] = pixel[k].wrapping_add(left[k]);
        }
        left = *pixel;
    }
}

fn average<const N: usize>(row: &mut [u8], above: &[u8]) {
    let (pixels, _) = row.as_chunks_mut::<N>();
    let (ups, _) = above.as_chunks::<N>();
    let mut left = [0u8; N];
    for (pixel, up) in pixels.iter_mut().zip(ups) {
        for k in 0..N {
            let mean = ((u16::from(left[k]) + u16::from(up[k])) / 2) as u8;
            pixel[k] = pixel[k].wrapping_add(mean);
        }
        left = *pixel;
    }
}

fn paeth_row<const N: usize>(row: &mut [u8], above: &[u8]) {
    let (pixels, _) = row.as_chunks_mut::<N>();
    let (ups, _) = above.as_chunks::<N>();
    let (mut left, mut corner) = ([0u8; N], [0u8; N]);
    for (pixel, up) in pixels.iter_mut().zip(ups) {
        for k in 0..N {
            pixel[k] = pixel[k].wrapping_add(paeth(left[k], up[k], corner[k]));
        }
        left = *pixel;
        corner = *up;
    }
}

/// Sub, average and Paeth for 1, 2, 6 and 8 byte pixels, a byte at a time.
fn any_bpp(kind: u8, row: &mut [u8], above: &[u8], bpp: usize) {
    for index in 0..row.len() {
        let (left, corner) = if index >= bpp {
            (row[index - bpp], above[index - bpp])
        } else {
            (0, 0)
        };
        let up = above[index];
        let predictor = match kind {
            1 => left,
            3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
            _ => paeth(left, up, corner),
        };
        row[index] = row[index].wrapping_add(predictor);
    }
}

/// Appends `row` behind the filter that leaves the smallest bytes, read as signed: the usual
/// guess at what compresses best. Pixels are 4 bytes. `trial` is scratch space.
pub(super) fn filter_rgba(row: &[u8], above: &[u8], trial: &mut [u8], out: &mut Vec<u8>) {
    let len = row.len();
    let mut best = (0u8, u32::MAX);
    for kind in 0..5u8 {
        let into = &mut trial[usize::from(kind) * len..][..len];
        match kind {
            0 => into.copy_from_slice(row),
            1 => predict::<4>(row, above, into, |left, _, _| left),
            2 => predict::<4>(row, above, into, |_, up, _| up),
            3 => predict::<4>(row, above, into, |left, up, _| {
                ((u16::from(left) + u16::from(up)) / 2) as u8
            }),
            _ => predict::<4>(row, above, into, paeth),
        }
        let score = into
            .iter()
            .map(|&b| u32::from((b as i8).unsigned_abs()))
            .sum::<u32>();
        if score < best.1 {
            best = (kind, score);
        }
    }
    out.push(best.0);
    out.extend_from_slice(&trial[usize::from(best.0) * len..][..len]);
}

/// `row` less what `guess` makes of the bytes `N` to the left, above, and above that left. The
/// first pixel has zeros to its left.
fn predict<const N: usize>(
    row: &[u8],
    above: &[u8],
    into: &mut [u8],
    guess: impl Fn(u8, u8, u8) -> u8,
) {
    let first = N.min(row.len());
    for k in 0..first {
        into[k] = row[k].wrapping_sub(guess(0, above[k], 0));
    }
    let rest = row.len() - first;
    let lefts = &row[..rest];
    let corners = &above[..rest];
    let (now, ups, outs) = (&row[first..], &above[first..], &mut into[first..]);
    for i in 0..rest {
        outs[i] = now[i].wrapping_sub(guess(lefts[i], ups[i], corners[i]));
    }
}

/// Picks with masks, no branches: on photos the pick is close to random, and a pixel's channels
/// go side by side in vector lanes.
fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let (a, b, c) = (i16::from(left), i16::from(up), i16::from(corner));
    let from_left = (b - c).abs();
    let from_up = (a - c).abs();
    let from_corner = (a + b - c - c).abs();
    let use_left = u8::from(from_left <= from_up && from_left <= from_corner).wrapping_neg();
    let use_up = u8::from(from_up <= from_corner).wrapping_neg();
    let up_or_corner = (up & use_up) | (corner & !use_up);
    (left & use_left) | (up_or_corner & !use_left)
}

#[cfg(test)]
mod tests {
    use super::unfilter;
    use alloc::vec::Vec;

    /// The plain byte at a time filters, from the PNG spec, to check the fast ones against.
    fn reference(kind: u8, row: &mut [u8], above: &[u8], bpp: usize) {
        for i in 0..row.len() {
            let a = if i >= bpp { row[i - bpp] } else { 0 };
            let c = if i >= bpp { above[i - bpp] } else { 0 };
            let b = above[i];
            let p = i16::from(a) + i16::from(b) - i16::from(c);
            let (pa, pb, pc) = (
                (p - i16::from(a)).abs(),
                (p - i16::from(b)).abs(),
                (p - i16::from(c)).abs(),
            );
            let paeth = if pa <= pb && pa <= pc {
                a
            } else if pb <= pc {
                b
            } else {
                c
            };
            let predictor = match kind {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                _ => paeth,
            };
            row[i] = row[i].wrapping_add(predictor);
        }
    }

    #[test]
    fn every_filter_and_pixel_size_matches_the_spec() {
        let mut seed = 0x2545_f491_u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        };
        for bpp in [1, 2, 3, 4, 6, 8] {
            for kind in 0..5 {
                let len = bpp * 37;
                let row: Vec<u8> = (0..len).map(|_| next()).collect();
                let above: Vec<u8> = (0..len).map(|_| next()).collect();
                let (mut ours, mut theirs) = (row.clone(), row);
                unfilter(kind, &mut ours, &above, bpp).expect("filter");
                reference(kind, &mut theirs, &above, bpp);
                assert_eq!(ours, theirs, "filter {kind}, {bpp} byte pixels");
            }
        }
    }
}
