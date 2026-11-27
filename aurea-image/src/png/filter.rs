//! Scanline filters. Each row is a filter type byte and the row's bytes, predicted from the bytes
//! `bpp` before it in the row and the row above.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless
)]

use crate::Error;

pub(super) fn unfilter(kind: u8, row: &mut [u8], above: &[u8], bpp: usize) -> Result<(), Error> {
    for index in 0..row.len() {
        let (left, corner) = if index >= bpp {
            (row[index - bpp], above[index - bpp])
        } else {
            (0, 0)
        };
        let up = above[index];
        let predictor = match kind {
            0 => 0,
            1 => left,
            2 => up,
            3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
            4 => paeth(left, up, corner),
            _ => return Err(Error::Damaged),
        };
        row[index] = row[index].wrapping_add(predictor);
    }
    Ok(())
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let estimate = i16::from(left) + i16::from(up) - i16::from(corner);
    let from_left = (estimate - i16::from(left)).abs();
    let from_up = (estimate - i16::from(up)).abs();
    let from_corner = (estimate - i16::from(corner)).abs();
    if from_left <= from_up && from_left <= from_corner {
        left
    } else if from_up <= from_corner {
        up
    } else {
        corner
    }
}
