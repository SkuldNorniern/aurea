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
    transform: Transform,
    shift: u32,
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
            transform: transform.coded(),
            shift: u32::from(area > 256) + u32::from(area > 1024),
        }
    }
}

impl Sized {
    /// What the coefficient at `spot` stands for when its size is `level`.
    #[inline(always)]
    pub(super) fn value(&self, spot: usize, level: u32, negative: bool) -> i32 {
        let mut step = self.steps.steps[usize::from(spot > 0)];
        if let Some(matrix) = self.steps.matrix {
            step = (step * weight(matrix, self.transform, spot) + 16) >> 5;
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

/// The matrix of `transform` at `spot`. All but two are parts of larger ones.
fn weight(matrix: &[u8], transform: Transform, spot: usize) -> u32 {
    let (row, column) = (spot / transform.width(), spot % transform.width());
    let Transform { across, down } = transform;
    if across == down {
        let (step, first) = [(8, 3), (4, 1), (2, 0), (1, 0)][usize::from(across)];
        let (row, column) = (row * step + first, column * step + first);
        let (high, low) = (row.max(column), row.min(column));
        return matrix[high * (high + 1) / 2 + low].into();
    }
    // the wide ones are the tall ones on their side
    let (long, short) = if across < down {
        (row, column)
    } else {
        (column, row)
    };
    let (row, column) = match (across.min(down), across.max(down)) {
        (0, 1) => (4 * long + 1, 4 * short + 1),
        (0, _) => (2 * long, 4 * short + 1),
        (1, 2) => (2 * long, 2 * short),
        (1, _) => (long, 2 * short),
        _ => (long, short),
    };
    matrix[TRIANGLE + row * 16 + column].into()
}
