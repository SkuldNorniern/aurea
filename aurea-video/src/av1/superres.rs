//! Widens a frame that was coded in less samples across (7.16 of the specification).

use super::frame::Settings;
use crate::Error;
use crate::common::picture::Plane;
use crate::common::sample::Sample;

/// Bits below a sample in places, and those of them no filter is picked by.
const BITS: u32 = 14;
const EXTRA: u32 = 8;

/// Widens the planes, if they need it.
pub(super) fn widen<S: Sample>(settings: &Settings, planes: &mut [Plane<S>]) -> Result<(), Error> {
    let size = settings.header.size;
    if size.coded_width == size.width {
        return Ok(());
    }
    for (at, plane) in planes.iter_mut().enumerate() {
        let (from, height) = settings.coded_size(at);
        let (width, _) = settings.size(at);
        let places = Places::new(from as i32, width as i32);
        let mut out = Plane::new(width.next_multiple_of(16), height)?;
        let units = settings.units(at).0;
        for row in 0..height {
            let samples = plane.row(0, row, 4 * units);
            places.widen(samples, out.row_mut(0, row, width), settings.most());
        }
        *plane = out;
    }
    Ok(())
}

/// Where the samples of a widened row come from.
struct Places {
    first: i32,
    step: i32,
}

impl Places {
    fn new(from: i32, to: i32) -> Self {
        let step = ((from << BITS) + to / 2) / to;
        let error = to * step - (from << BITS);
        let first = (-((to - from) << (BITS - 1)) + to / 2) / to + (1 << (EXTRA - 1)) - error / 2;
        Self {
            first: first & ((1 << BITS) - 1),
            step,
        }
    }

    fn widen<S: Sample>(&self, from: &[S], to: &mut [S], most: i32) {
        let end = from.len() as i32 - 1;
        for (x, out) in to.iter_mut().enumerate() {
            let place = self.first + x as i32 * self.step - (1 << BITS);
            let taps = &TAPS[(place & ((1 << BITS) - 1)) as usize >> EXTRA];
            let first = (place >> BITS) - 3;
            let mut sum = 64;
            for (at, &tap) in taps.iter().enumerate() {
                let sample = from[(first + at as i32).clamp(0, end) as usize];
                sum += i32::from(tap) * sample.value();
            }
            *out = S::of((sum >> 7).clamp(0, most));
        }
    }
}

/// For each 64th of a sample.
#[rustfmt::skip]
static TAPS: [[i16; 8]; 64] = [
    [0, 0, 0, 128, 0, 0, 0, 0],
    [0, 0, -1, 128, 2, -1, 0, 0],
    [0, 1, -3, 127, 4, -2, 1, 0],
    [0, 1, -4, 127, 6, -3, 1, 0],
    [0, 2, -6, 126, 8, -3, 1, 0],
    [0, 2, -7, 125, 11, -4, 1, 0],
    [-1, 2, -8, 125, 13, -5, 2, 0],
    [-1, 3, -9, 124, 15, -6, 2, 0],
    [-1, 3, -10, 123, 18, -6, 2, -1],
    [-1, 3, -11, 122, 20, -7, 3, -1],
    [-1, 4, -12, 121, 22, -8, 3, -1],
    [-1, 4, -13, 120, 25, -9, 3, -1],
    [-1, 4, -14, 118, 28, -9, 3, -1],
    [-1, 4, -15, 117, 30, -10, 4, -1],
    [-1, 5, -16, 116, 32, -11, 4, -1],
    [-1, 5, -16, 114, 35, -12, 4, -1],
    [-1, 5, -17, 112, 38, -12, 4, -1],
    [-1, 5, -18, 111, 40, -13, 5, -1],
    [-1, 5, -18, 109, 43, -14, 5, -1],
    [-1, 6, -19, 107, 45, -14, 5, -1],
    [-1, 6, -19, 105, 48, -15, 5, -1],
    [-1, 6, -19, 103, 51, -16, 5, -1],
    [-1, 6, -20, 101, 53, -16, 6, -1],
    [-1, 6, -20, 99, 56, -17, 6, -1],
    [-1, 6, -20, 97, 58, -17, 6, -1],
    [-1, 6, -20, 95, 61, -18, 6, -1],
    [-2, 7, -20, 93, 64, -18, 6, -2],
    [-2, 7, -20, 91, 66, -19, 6, -1],
    [-2, 7, -20, 88, 69, -19, 6, -1],
    [-2, 7, -20, 86, 71, -19, 6, -1],
    [-2, 7, -20, 84, 74, -20, 7, -2],
    [-2, 7, -20, 81, 76, -20, 7, -1],
    [-2, 7, -20, 79, 79, -20, 7, -2],
    [-1, 7, -20, 76, 81, -20, 7, -2],
    [-2, 7, -20, 74, 84, -20, 7, -2],
    [-1, 6, -19, 71, 86, -20, 7, -2],
    [-1, 6, -19, 69, 88, -20, 7, -2],
    [-1, 6, -19, 66, 91, -20, 7, -2],
    [-2, 6, -18, 64, 93, -20, 7, -2],
    [-1, 6, -18, 61, 95, -20, 6, -1],
    [-1, 6, -17, 58, 97, -20, 6, -1],
    [-1, 6, -17, 56, 99, -20, 6, -1],
    [-1, 6, -16, 53, 101, -20, 6, -1],
    [-1, 5, -16, 51, 103, -19, 6, -1],
    [-1, 5, -15, 48, 105, -19, 6, -1],
    [-1, 5, -14, 45, 107, -19, 6, -1],
    [-1, 5, -14, 43, 109, -18, 5, -1],
    [-1, 5, -13, 40, 111, -18, 5, -1],
    [-1, 4, -12, 38, 112, -17, 5, -1],
    [-1, 4, -12, 35, 114, -16, 5, -1],
    [-1, 4, -11, 32, 116, -16, 5, -1],
    [-1, 4, -10, 30, 117, -15, 4, -1],
    [-1, 3, -9, 28, 118, -14, 4, -1],
    [-1, 3, -9, 25, 120, -13, 4, -1],
    [-1, 3, -8, 22, 121, -12, 4, -1],
    [-1, 3, -7, 20, 122, -11, 3, -1],
    [-1, 2, -6, 18, 123, -10, 3, -1],
    [0, 2, -6, 15, 124, -9, 3, -1],
    [0, 2, -5, 13, 125, -8, 2, -1],
    [0, 1, -4, 11, 125, -7, 2, 0],
    [0, 1, -3, 8, 126, -6, 2, 0],
    [0, 1, -3, 6, 127, -4, 1, 0],
    [0, 1, -2, 4, 127, -3, 1, 0],
    [0, 0, -1, 2, 128, -1, 0, 0],
];
