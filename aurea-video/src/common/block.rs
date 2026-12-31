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
        // the columns before the picture, and those up to its end
        let end = |at: i32| at.clamp(0, width as i32) as usize;
        let before = end(x.saturating_neg());
        let inside = end((self.size.0 as i32).saturating_sub(x)).max(before);
        let from = x.max(0) as usize;
        for (row, out) in edge.chunks_mut(stride).take(height).enumerate() {
            let y = y
                .saturating_add(row as i32)
                .clamp(0, self.size.1 as i32 - 1);
            let row = &self.samples[y as usize * self.stride..][..self.size.0];
            out[..before].fill(row[0]);
            if inside > before {
                out[before..inside].copy_from_slice(&row[from..][..inside - before]);
            }
            out[inside..width].fill(row[self.size.0 - 1]);
        }
        (edge, stride)
    }
}
