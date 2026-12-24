//! What coefficients stand for (7.12.2 and 7.12.3 of the specification).

use alloc::boxed::Box;

use super::frame::Settings;
use super::header::Segment;
use super::mode::{Class, Kernels};
use super::sizes::Transform;
use super::tables::{AC, DC, MATRICES};

/// The steps of a plane's coefficients in a block.
#[derive(Clone, Copy)]
pub(super) struct Steps<'a> {
    /// Of the first, then the others.
    steps: [u32; 2],
    weights: Option<&'a Weights>,
    /// Bits of the largest value.
    range: u32,
}

/// [`Steps`] for one size of transform.
pub(super) struct Sized<'a> {
    steps: [u32; 2],
    /// Of each place.
    weights: Option<&'a [u8]>,
    most: i32,
    shift: u32,
}

impl<'a> Steps<'a> {
    pub(super) fn new(
        settings: &'a Settings,
        plane: usize,
        quantizer: u8,
        segment: &Segment,
    ) -> Self {
        let depth = settings.sequence.depth;
        let table = usize::from(depth - 8) / 2;
        let [dc, ac] = settings.header.quantizer.deltas[plane]
            .map(|delta| (i16::from(quantizer) + delta).clamp(0, 255) as usize);
        let weights = settings.weights[plane].as_deref();
        Self {
            steps: [DC[table][dc].into(), AC[table][ac].into()],
            weights: weights.filter(|_| !segment.lossless),
            range: u32::from(depth) + 7,
        }
    }

    pub(super) fn of(self, transform: Transform, kernels: Kernels) -> Sized<'a> {
        let area = transform.width() * transform.height();
        // matrices are for the kernels that go both ways
        let plain = kernels.class() != Class::Both || kernels.is_none();
        let weights = self.weights.filter(|_| !plain);
        Sized {
            steps: self.steps,
            weights: weights.map(|weights| weights.of(transform.coded())),
            most: 1 << self.range,
            shift: u32::from(area > 256) + u32::from(area > 1024),
        }
    }
}

impl Sized<'_> {
    /// What the coefficient at `spot` stands for when its size is `level`.
    #[inline(always)]
    pub(super) fn value(&self, spot: usize, level: u32, negative: bool) -> i32 {
        let mut step = self.steps[usize::from(spot > 0)];
        if let Some(weights) = self.weights {
            step = (step * u32::from(weights[spot]) + 16) >> 5;
        }
        let value = ((level.wrapping_mul(step) & 0xFF_FFFF) >> self.shift) as i32;
        if negative {
            -value.min(self.most)
        } else {
            value.min(self.most - 1)
        }
    }
}

/// Bytes of the matrices of one level and kind: the triangle, then the oblong one.
const TRIANGLE: usize = 32 * 33 / 2;
const BOTH: usize = TRIANGLE + 16 * 32;
/// Samples along the sides that coefficients have.
const SIDES: [usize; 4] = [4, 8, 16, 32];
/// The sum of them.
const ALL: usize = 4 + 8 + 16 + 32;

/// The matrix of each transform for a plane, in rows.
#[derive(Debug)]
pub(super) struct Weights([u8; ALL * ALL]);

impl Weights {
    /// None when all are alike.
    pub(super) fn new(level: u8, plane: usize) -> Option<Box<Self>> {
        if level >= 15 {
            return None;
        }
        let at = usize::from(level) * 2 + usize::from(plane > 0);
        let matrix = &MATRICES[at * BOTH..][..BOTH];
        let mut weights = Box::new(Self([0; ALL * ALL]));
        for across in 0..4_u8 {
            for down in 0..4_u8 {
                // none is longer than four times its other side
                if across.abs_diff(down) > 2 {
                    continue;
                }
                let transform = Transform::new(across, down);
                let own = &mut weights.0[Self::first(transform)..];
                let rows = own.chunks_exact_mut(transform.width());
                for (row, out) in rows.take(transform.height()).enumerate() {
                    for (column, out) in out.iter_mut().enumerate() {
                        *out = matrix[place(transform, row, column)];
                    }
                }
            }
        }
        Some(weights)
    }

    fn first(transform: Transform) -> usize {
        let before = |side: u8| SIDES[..usize::from(side)].iter().sum::<usize>();
        before(transform.down) * ALL + before(transform.across) * transform.height()
    }

    fn of(&self, transform: Transform) -> &[u8] {
        &self.0[Self::first(transform)..][..transform.width() * transform.height()]
    }
}

/// Where the weight of a row and column is. All transforms but two have parts of larger ones.
fn place(transform: Transform, row: usize, column: usize) -> usize {
    let Transform { across, down } = transform;
    if across == down {
        let (step, first) = [(8, 3), (4, 1), (2, 0), (1, 0)][usize::from(across)];
        let (row, column) = (row * step + first, column * step + first);
        let (high, low) = (row.max(column), row.min(column));
        return high * (high + 1) / 2 + low;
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
    TRIANGLE + row * 16 + column
}
