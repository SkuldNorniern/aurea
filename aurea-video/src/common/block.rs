//! Blocks that come from other pictures.

/// How far a block moves, in quarters of a sample.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(align(4))]
pub(crate) struct Vector {
    pub(crate) x: i16,
    pub(crate) y: i16,
}

/// A plane of a picture, or of one of its fields, to predict from.
#[derive(Clone, Copy)]
pub(crate) struct Source<'a, S> {
    pub(crate) samples: &'a [S],
    pub(crate) stride: usize,
    /// Its columns and rows.
    pub(crate) size: (usize, usize),
    pub(crate) depth: u8,
}

/// Where the samples of a block are: whole ones, and parts of one behind them.
#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) across: usize,
    pub(crate) down: usize,
    pub(crate) width: usize,
    pub(crate) height: usize,
}

impl<'a, S: Copy> Source<'a, S> {
    /// The samples around a block, `before` and `after` it, and how many are from one row to the next.
    /// Beyond the ends of the picture its last ones go on, for which they are put in `edge` with rows of
    /// `stride`.
    #[inline(always)]
    pub(crate) fn around<'b>(
        &self,
        look: Look,
        (before, after): (usize, usize),
        (edge, stride): (&'b mut [S], usize),
    ) -> (&'b [S], usize)
    where
        'a: 'b,
    {
        let (x, y) = (look.x - before as i32, look.y - before as i32);
        // whole lanes are read
        let width = look.width.next_multiple_of(8) + before + after;
        let height = look.height + before + after;
        let fits = |at: i32, len: usize, end: usize| at >= 0 && at as usize + len <= end;
        if fits(x, width, self.size.0) && fits(y, height, self.size.1) {
            return (
                &self.samples[y as usize * self.stride + x as usize..],
                self.stride,
            );
        }
        let clamped = |at: i32, by: usize, end: usize| {
            at.saturating_add(by as i32).clamp(0, end as i32 - 1) as usize
        };
        for (row, out) in edge.chunks_mut(stride).take(height).enumerate() {
            let row = &self.samples[clamped(y, row, self.size.1) * self.stride..];
            for (column, out) in out[..width].iter_mut().enumerate() {
                *out = row[clamped(x, column, self.size.0)];
            }
        }
        (edge, stride)
    }
}
