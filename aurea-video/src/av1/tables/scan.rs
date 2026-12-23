//! The order coefficients are stored in, for each size of up to 32 by 32 (5.11.41).

use super::super::sizes::Transform;

/// The places of a transform `across` by `down`, both as powers of two over 4: along its
/// diagonals. In a square every other one goes the other way.
const fn diagonal<const LEN: usize>(across: usize, down: usize) -> [u16; LEN] {
    let (width, height) = (4 << across, 4 << down);
    let mut places = [0; LEN];
    let (mut at, mut sum) = (0, 0);
    while at < LEN {
        let upwards = if width == height {
            sum % 2 == 0
        } else {
            width > height
        };
        let mut step = 0;
        while step <= sum {
            let row = if upwards { sum - step } else { step };
            let column = sum - row;
            if row < height && column < width {
                places[at] = (row * width + column) as u16;
                at += 1;
            }
            step += 1;
        }
        sum += 1;
    }
    places
}

/// Row after row, or column after column.
const fn straight<const LEN: usize>(across: usize, by_columns: bool) -> [u16; LEN] {
    let width = 4 << across;
    let height = LEN / width;
    let mut places = [0; LEN];
    let mut at = 0;
    while at < LEN {
        places[at] = if by_columns {
            (at % height * width + at / height) as u16
        } else {
            at as u16
        };
        at += 1;
    }
    places
}

/// How the places of a transform follow each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Order {
    Diagonal,
    Rows,
    Columns,
}

static STRAIGHT: [u16; 256] = straight(2, false);

/// The place of each coefficient of `transform`, 32 samples a side at most, as rows of its width.
/// Only 16 samples a side at most go straight.
pub(in super::super) fn scan(transform: Transform, order: Order) -> &'static [u16] {
    match order {
        Order::Diagonal => diagonals(transform),
        Order::Rows => &STRAIGHT[..transform.width() * transform.height()],
        Order::Columns => columns(transform),
    }
}

macro_rules! places {
    ($make:ident, $across:literal, $($rest:expr),+ ; $len:literal) => {{
        static PLACES: [u16; $len] = $make($across, $($rest),+);
        &PLACES
    }};
}

fn diagonals(transform: Transform) -> &'static [u16] {
    match (transform.across, transform.down) {
        (0, 0) => places!(diagonal, 0, 0; 16),
        (0, 1) => places!(diagonal, 0, 1; 32),
        (0, _) => places!(diagonal, 0, 2; 64),
        (1, 0) => places!(diagonal, 1, 0; 32),
        (1, 1) => places!(diagonal, 1, 1; 64),
        (1, 2) => places!(diagonal, 1, 2; 128),
        (1, _) => places!(diagonal, 1, 3; 256),
        (2, 0) => places!(diagonal, 2, 0; 64),
        (2, 1) => places!(diagonal, 2, 1; 128),
        (2, 2) => places!(diagonal, 2, 2; 256),
        (2, _) => places!(diagonal, 2, 3; 512),
        (_, 1) => places!(diagonal, 3, 1; 256),
        (_, 2) => places!(diagonal, 3, 2; 512),
        _ => places!(diagonal, 3, 3; 1024),
    }
}

fn columns(transform: Transform) -> &'static [u16] {
    match (transform.across, transform.down) {
        (0, 0) => places!(straight, 0, true; 16),
        (0, 1) => places!(straight, 0, true; 32),
        (0, _) => places!(straight, 0, true; 64),
        (1, 0) => places!(straight, 1, true; 32),
        (1, 1) => places!(straight, 1, true; 64),
        (1, _) => places!(straight, 1, true; 128),
        (2, 0) => places!(straight, 2, true; 64),
        (2, 1) => places!(straight, 2, true; 128),
        _ => places!(straight, 2, true; 256),
    }
}
