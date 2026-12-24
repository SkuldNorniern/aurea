//! What coefficients stand for (7.12.2 and 7.12.3 of the specification).

use super::frame::Settings;
use super::header::Segment;
use super::mode::{Class, Kernels};
use super::sizes::Transform;
use super::tables::{AC, DC, MATRICES};

/// The steps of a plane's coefficients in a block.
#[derive(Clone, Copy)]
pub(super) struct Steps {
    /// Of the first, then the others.
    steps: [u32; 2],
    matrix: Option<&'static [u8]>,
    /// Bits of the largest value.
    range: u32,
}

/// [`Steps`] for one size of transform.
pub(super) struct Sized {
    steps: Steps,
    /// Where the matrix is read.
    grid: Grid,
    shift: u32,
}

/// The places of a transform in a matrix. All but two are parts of larger ones.
struct Grid {
    is_square: bool,
    is_wide: bool,
    /// How far places are apart along the long side, then the short one, as powers of two.
    shifts: [u8; 2],
    /// Where the first one is.
    first: [usize; 2],
}

/// Bytes of the matrices of one level and kind: the triangle, then the oblong one.
const TRIANGLE: usize = 32 * 33 / 2;
const BOTH: usize = TRIANGLE + 16 * 32;

impl Steps {
    pub(super) fn new(settings: &Settings, plane: usize, quantizer: u8, segment: &Segment) -> Self {
        let depth = settings.sequence.depth;
        let table = usize::from(depth - 8) / 2;
        let [dc, ac] = settings.header.quantizer.deltas[plane]
            .map(|delta| (i16::from(quantizer) + delta).clamp(0, 255) as usize);
        let level = settings
            .header
            .quantizer
            .matrices
            .map(|levels| levels[plane]);
        let level = level.filter(|&level| level < 15 && !segment.lossless);
        Self {
            steps: [DC[table][dc].into(), AC[table][ac].into()],
            matrix: level.map(|level| {
                let at = usize::from(level) * 2 + usize::from(plane > 0);
                &MATRICES[at * BOTH..][..BOTH]
            }),
            range: u32::from(depth) + 7,
        }
    }

    pub(super) fn of(self, transform: Transform, kernels: Kernels) -> Sized {
        let area = transform.width() * transform.height();
        // matrices are for the kernels that go both ways
        let plain = kernels.class() != Class::Both || kernels.is_none();
        Sized {
            steps: Self {
                matrix: self.matrix.filter(|_| !plain),
                ..self
            },
            grid: Grid::new(transform.coded()),
            shift: u32::from(area > 256) + u32::from(area > 1024),
        }
    }
}

impl Sized {
    /// What the coefficient at a row and column stands for when its size is `level`.
    #[inline(always)]
    pub(super) fn value(&self, place: (usize, usize), level: u32, negative: bool) -> i32 {
        let mut step = self.steps.steps[usize::from(place != (0, 0))];
        if let Some(matrix) = self.steps.matrix {
            step = (step * u32::from(matrix[self.grid.at(place)]) + 16) >> 5;
        }
        let value = ((level.wrapping_mul(step) & 0xFF_FFFF) >> self.shift) as i32;
        let most = 1 << self.steps.range;
        if negative {
            -value.min(most)
        } else {
            value.min(most - 1)
        }
    }
}

impl Grid {
    fn new(transform: Transform) -> Self {
        let Transform { across, down } = transform;
        let (shifts, first) = match (across.min(down), across.max(down)) {
            (0, 0) => ([3, 3], [3, 3]),
            (1, 1) => ([2, 2], [1, 1]),
            (2, 2) => ([1, 1], [0, 0]),
            (0, 1) => ([2, 2], [1, 1]),
            (0, _) => ([1, 2], [0, 1]),
            (1, 2) => ([1, 1], [0, 0]),
            (1, _) => ([0, 1], [0, 0]),
            _ => ([0, 0], [0, 0]),
        };
        Self {
            is_square: across == down,
            is_wide: across > down,
            shifts,
            first,
        }
    }

    #[inline(always)]
    fn at(&self, (row, column): (usize, usize)) -> usize {
        // the wide ones are the tall ones on their side
        let (long, short) = if self.is_wide {
            (column, row)
        } else {
            (row, column)
        };
        let long = (long << self.shifts[0]) + self.first[0];
        let short = (short << self.shifts[1]) + self.first[1];
        if self.is_square {
            let (high, low) = (long.max(short), long.min(short));
            high * (high + 1) / 2 + low
        } else {
            TRIANGLE + long * 16 + short
        }
    }
}
