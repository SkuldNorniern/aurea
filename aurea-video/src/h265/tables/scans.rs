//! The orders of coefficients (6.5.3 to 6.5.5 of the specification).

/// Places from the first corner on, a diagonal after the other, as `side * y + x`.
const fn diagonal<const N: usize>(side: usize) -> [u8; N] {
    let mut out = [0; N];
    let (mut at, mut sum) = (0, 0);
    while at < side * side {
        let mut x = 0;
        while x <= sum {
            let y = sum - x;
            if x < side && y < side {
                out[at] = (side * y + x) as u8;
                at += 1;
            }
            x += 1;
        }
        sum += 1;
    }
    out
}

/// When each place comes.
const fn places<const N: usize>(scan: [u8; N]) -> [u8; N] {
    let mut out = [0; N];
    let mut at = 0;
    while at < N {
        out[scan[at] as usize] = at as u8;
        at += 1;
    }
    out
}

const fn straight(is_down: bool) -> [u8; 16] {
    let mut out = [0; 16];
    let mut at = 0;
    while at < 16 {
        out[at] = (if is_down { 4 * (at % 4) + at / 4 } else { at }) as u8;
        at += 1;
    }
    out
}

/// Diagonal, row by row, and column by column.
pub(in crate::h265) const SCANS: [[u8; 16]; 3] = [diagonal(4), straight(false), straight(true)];

pub(in crate::h265) const PLACE_4: [u8; 16] = places(diagonal(4));
pub(in crate::h265) const PLACE_8: [u8; 64] = places(diagonal(8));

/// The places of the 4 by 4 parts of blocks, `8 * y + x`, by scan and by the size of the block.
pub(in crate::h265) const PARTS: [[[u8; 64]; 4]; 3] = {
    let mut out = [[[0; 64]; 4]; 3];
    let mut size = 0;
    while size < 4 {
        let side = 1 << size;
        let scan: [u8; 64] = diagonal(side);
        let mut at = 0;
        while at < side * side {
            let place = scan[at] as usize;
            out[0][size][at] = (8 * (place / side) + place % side) as u8;
            // only blocks of two parts or one have the others
            out[1][size][at] = (8 * (at / side) + at % side) as u8;
            out[2][size][at] = (8 * (at % side) + at / side) as u8;
            at += 1;
        }
        size += 1;
    }
    out
};
