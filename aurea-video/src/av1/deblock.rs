//! Smooths the edges of transforms (7.14 of the specification).

use super::frame::{Cell, Frame, Grid, Settings};
use super::picture::Plane;
use super::sizes::Transform;

/// The direction edges are crossed in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Across,
    Down,
}

/// Filters every plane, all vertical edges before the horizontal ones.
pub(super) fn deblock(settings: &Settings, frame: &mut Frame) {
    let levels = settings.header.filter.levels;
    if levels[..2] == [0; 2] {
        return;
    }
    for (at, plane) in frame.planes.iter_mut().enumerate() {
        if at > 0 && levels[at + 1] == 0 {
            continue;
        }
        let edges = Edges {
            settings,
            cells: &frame.cells,
            transforms: &frame.transforms[usize::from(at > 0)],
            plane: at,
            shifts: settings.shifts(at),
        };
        edges.filter(plane, Way::Across);
        edges.filter(plane, Way::Down);
    }
}

struct Edges<'a> {
    settings: &'a Settings,
    cells: &'a Grid<Cell>,
    transforms: &'a Grid<Transform>,
    plane: usize,
    shifts: (u8, u8),
}

impl Edges<'_> {
    fn filter(&self, plane: &mut Plane, way: Way) {
        // units that start in the picture
        let size = self.settings.header.size;
        let units = |side: u32, shift: u8| side.div_ceil(4 << shift) as usize;
        let columns = units(size.coded_width, self.shifts.0);
        let rows = units(size.height, self.shifts.1);
        for row in 0..rows {
            let mut column = 0;
            while column < columns {
                let transform = *self.transforms.at(column, row);
                self.filter_edge(plane, way, (column, row), transform);
                column += match way {
                    Way::Across => transform.columns(),
                    Way::Down => 1,
                };
            }
        }
    }

    fn filter_edge(
        &self,
        plane: &mut Plane,
        way: Way,
        (column, row): (usize, usize),
        transform: Transform,
    ) {
        // the unit before, if this one is at an edge
        let before = match way {
            Way::Across => column.checked_sub(1).map(|column| (column, row)),
            Way::Down if !row.is_multiple_of(transform.rows()) => None,
            Way::Down => row.checked_sub(1).map(|row| (column, row)),
        };
        let Some(before) = before else {
            return;
        };
        let mut level = self.level((column, row), way);
        if level == 0 {
            level = self.level(before, way);
        }
        if level == 0 {
            return;
        }
        let other = self.transforms.at(before.0, before.1);
        let size = match way {
            Way::Across => transform.across.min(other.across),
            Way::Down => transform.down.min(other.down),
        };
        let depth = self.settings.sequence.depth;
        let limits = Limits::new(level, self.settings.header.filter.sharpness, depth);
        let at = 4 * row * plane.stride + 4 * column;
        let (step, along) = match way {
            Way::Across => (1, plane.stride),
            Way::Down => (plane.stride, 1),
        };
        let samples = &mut plane.samples[..];
        for line in 0..4 {
            let mut line = Line {
                samples,
                at: at + line * along,
                step,
            };
            match (size, self.plane) {
                (0, _) => line.filter_4(&limits),
                (_, 1..) => line.filter_6(&limits),
                (1, _) => line.filter_8(&limits),
                _ => line.filter_14(&limits),
            }
        }
    }

    /// How strongly the edges of a unit are filtered.
    fn level(&self, (column, row): (usize, usize), way: Way) -> u8 {
        let last = |at: usize, shift: u8| at << shift | usize::from(shift);
        let cell = self
            .cells
            .at(last(column, self.shifts.0), last(row, self.shifts.1));
        let header = &self.settings.header;
        let filter = &header.filter;
        let at = match (self.plane, way) {
            (0, Way::Across) => 0,
            (0, Way::Down) => 1,
            (plane, _) => plane + 1,
        };
        let own = if header.deltas.filter_multi { at } else { 0 };
        let clip = |level: i16| level.clamp(0, 63);
        let level = clip(i16::from(filter.levels[at]) + i16::from(cell.filter[own]));
        let level = clip(level + header.segments.all[usize::from(cell.segment)].filter[at]);
        clip(level + (filter.delta << (level >> 5))) as u8
    }
}

/// How much samples may differ.
struct Limits {
    /// Beside each other.
    near: i32,
    /// Across the edge.
    edge: i32,
    /// Where they are not smoothed further.
    high: i32,
    /// Where they are flat.
    flat: i32,
    depth: u8,
}

impl Limits {
    fn new(level: u8, sharpness: u8, depth: u8) -> Self {
        let shift = match sharpness {
            0 => 0,
            1..=4 => 1,
            _ => 2,
        };
        let level = i32::from(level);
        let most = if sharpness > 0 {
            9 - i32::from(sharpness)
        } else {
            63
        };
        let near = (level >> shift).clamp(1, most);
        let more = depth - 8;
        Self {
            near: near << more,
            edge: (2 * (level + 2) + near) << more,
            high: (level >> 4) << more,
            flat: 1 << more,
            depth,
        }
    }
}

/// Samples in a line across an edge, `at` the first after it.
struct Line<'a> {
    samples: &'a mut [u16],
    at: usize,
    step: usize,
}

impl Line<'_> {
    /// `N` samples, half of them before the edge.
    #[inline(always)]
    fn read<const N: usize>(&self) -> [i32; N] {
        let first = self.at - N / 2 * self.step;
        let mut read = [0; N];
        for (at, out) in read.iter_mut().enumerate() {
            *out = self.samples[first + at * self.step].into();
        }
        read
    }

    #[inline(always)]
    fn write<const N: usize>(&mut self, values: [i32; N]) {
        let first = self.at - N / 2 * self.step;
        for (at, value) in values.into_iter().enumerate() {
            self.samples[first + at * self.step] = value as u16;
        }
    }

    #[inline(always)]
    fn filter_4(&mut self, limits: &Limits) {
        let near = self.read::<4>();
        if is_filtered(&near, limits) {
            self.narrow(near, limits);
        }
    }

    #[inline(always)]
    fn filter_6(&mut self, limits: &Limits) {
        let near = self.read::<6>();
        if !is_filtered(&near, limits) {
            return;
        }
        if is_flat(&near, limits) {
            let [c, b, a, x, y, z] = near;
            self.write([
                (3 * c + 2 * b + 2 * a + x + 4) >> 3,
                (c + 2 * b + 2 * a + 2 * x + y + 4) >> 3,
                (b + 2 * a + 2 * x + 2 * y + z + 4) >> 3,
                (a + 2 * x + 2 * y + 3 * z + 4) >> 3,
            ]);
        } else {
            self.narrow([near[1], near[2], near[3], near[4]], limits);
        }
    }

    #[inline(always)]
    fn filter_8(&mut self, limits: &Limits) {
        let near = self.read::<8>();
        if !is_filtered(&near, limits) {
            return;
        }
        if is_flat(&near, limits) {
            self.write(widened(&near));
        } else {
            self.narrow([near[2], near[3], near[4], near[5]], limits);
        }
    }

    #[inline(always)]
    fn filter_14(&mut self, limits: &Limits) {
        let near = self.read::<8>();
        if !is_filtered(&near, limits) {
            return;
        }
        if !is_flat(&near, limits) {
            self.narrow([near[2], near[3], near[4], near[5]], limits);
            return;
        }
        let far = self.read::<14>();
        if is_flat(&far, limits) {
            self.write(smoothed(&far));
        } else {
            self.write(widened(&near));
        }
    }

    /// Moves the two samples beside the edge together, and the next ones where all are alike.
    #[inline(always)]
    fn narrow(&mut self, [b, a, x, y]: [i32; 4], limits: &Limits) {
        let half = 1 << (limits.depth - 1);
        let clip = |value: i32| value.clamp(-half, half - 1);
        let uneven = (b - a).abs() > limits.high || (y - x).abs() > limits.high;
        let outer = if uneven { clip(b - y) } else { 0 };
        let by = clip(outer + 3 * (x - a));
        let (after, before) = (clip(by + 4) >> 3, clip(by + 3) >> 3);
        let most = 2 * half - 1;
        let a = (a + before).clamp(0, most);
        let x = (x - after).clamp(0, most);
        if uneven {
            self.write([a, x]);
        } else {
            let by = (after + 1) >> 1;
            self.write([(b + by).clamp(0, most), a, x, (y - by).clamp(0, most)]);
        }
    }
}

/// Whether samples differ so little that the edge is not from the picture.
#[inline(always)]
fn is_filtered(near: &[i32], limits: &Limits) -> bool {
    let half = near.len() / 2;
    let (before, after) = near.split_at(half);
    let alike = |side: &[i32]| {
        side.windows(2)
            .all(|pair| (pair[0] - pair[1]).abs() <= limits.near)
    };
    let (a, x) = (before[half - 1], after[0]);
    let (b, y) = (before[half - 2], after[1]);
    (a - x).abs() * 2 + (b - y).abs() / 2 <= limits.edge && alike(before) && alike(after)
}

#[inline(always)]
fn is_flat(near: &[i32], limits: &Limits) -> bool {
    let half = near.len() / 2;
    let (before, after) = near.split_at(half);
    let flat =
        |side: &[i32], from: i32| side.iter().all(|value| (value - from).abs() <= limits.flat);
    flat(before, before[half - 1]) && flat(after, after[0])
}

/// The means of seven samples around each of the inner six, itself twice.
#[inline(always)]
fn widened(near: &[i32; 8]) -> [i32; 6] {
    let mut out = [0; 6];
    for (at, out) in out.iter_mut().enumerate() {
        let sum: i32 = (at..at + 7)
            .map(|place| near[(place.max(2) - 2).min(7)])
            .sum();
        *out = (sum + near[at + 1] + 4) >> 3;
    }
    out
}

/// The means of 13 samples around each of the inner twelve, itself and those beside it twice.
#[inline(always)]
fn smoothed(near: &[i32; 14]) -> [i32; 12] {
    let mut out = [0; 12];
    for (at, out) in out.iter_mut().enumerate() {
        let sum: i32 = (at..at + 13)
            .map(|place| near[(place.max(5) - 5).min(13)])
            .sum();
        *out = (sum + near[at] + near[at + 1] + near[at + 2] + 8) >> 4;
    }
    out
}
