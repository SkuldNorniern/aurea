//! Blocks copied from elsewhere in the frame (7.11.3 of the specification).

use super::block::Current;
use super::paint::Painter;
use super::planes::Stored;

impl<S: Stored> Painter<'_, S> {
    /// Copies the samples, in a tile between those columns and rows.
    pub(super) fn copy(&mut self, current: &Current, [columns, rows]: [[usize; 2]; 2]) {
        let planes = if current.chroma { 3 } else { 1 };
        // whole samples, told in eighths
        let vector = current.inter.vectors[0];
        for plane in 0..planes {
            let shifts = self.settings.shifts(plane);
            let size = current.block.on_plane(shifts);
            let across = Way {
                at: 4 * (current.column >> shifts.0),
                len: 4 * size.columns(),
                tile: columns.map(|at| (4 * at) >> shifts.0),
                by: i32::from(vector.across) >> 3,
                shift: shifts.0,
            };
            let down = Way {
                at: 4 * (current.row >> shifts.1),
                len: 4 * size.rows(),
                tile: rows.map(|at| (4 * at) >> shifts.1),
                by: i32::from(vector.down) >> 3,
                shift: shifts.1,
            };
            let plane = &mut self.planes[plane];
            for y in 0..down.len {
                let [first, second] = down.samples(y);
                let mut line = [S::default(); 128];
                for (x, out) in line[..across.len].iter_mut().enumerate() {
                    let [left, right] = across.samples(x);
                    let sum = plane.at(left, first).value()
                        + plane.at(right, first).value()
                        + plane.at(left, second).value()
                        + plane.at(right, second).value();
                    *out = S::of((sum + 2) >> 2);
                }
                plane
                    .row_mut(across.at, down.at + y, across.len)
                    .copy_from_slice(&line[..across.len]);
            }
        }
    }
}

/// One direction of a copied block.
struct Way {
    at: usize,
    len: usize,
    /// Where the tile starts and ends. Nothing is copied from out of it.
    tile: [usize; 2],
    /// How far it moved, in samples of luma.
    by: i32,
    shift: u8,
}

impl Way {
    /// The two samples between which the one `at` is, or the same one twice.
    fn samples(&self, at: usize) -> [usize; 2] {
        let place = (self.at + at) as i32 + (self.by >> self.shift);
        let between = self.shift > 0 && self.by & 1 == 1;
        let [first, end] = self.tile.map(|at| at as i32);
        [place, place + i32::from(between)].map(|at| at.clamp(first, end - 1) as usize)
    }
}
