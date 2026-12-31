//! Paints what was read of a frame, in rows of superblocks that follow each other on threads.
//!
//! Blocks from other frames wait for nobody. The others need the samples at the left and above, up
//! to the next superblock, so each row hands its last samples on.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::ops::Range;

use super::canvas::Canvas;
use super::frame::Settings;
use super::inter;
use super::mode::{Kernels, Mode};
use super::predict::{Area, Direction, Predictor, signed_round};
use super::queue::{Part, Read, Strip, Work, split};
use super::transform::{Room, Target, add, add_flat, add_lossless};
use crate::Error;
use crate::common::crew::{Giver, Taker, pipe};
use crate::common::lane::{Long, Short};
use crate::common::picture::Plane;

/// Columns of units that a row paints before it hands them on.
const COLUMNS: usize = 32;
/// Coefficients of the largest transform.
const COEFFICIENTS: usize = 32 * 32;

/// The last samples of some columns of a row, in each plane.
pub(super) struct Last {
    /// In units of 4 samples of luma.
    columns: Range<usize>,
    planes: Vec<Vec<u16>>,
}

/// A row of superblocks.
pub(super) struct Row<'a> {
    settings: &'a Settings,
    planes: Vec<Canvas<'a>>,
    /// What each tile across has of it.
    strips: Vec<Taker<Strip>>,
    before: Option<Taker<Last>>,
    after: Option<Giver<Last>>,
}

/// The rows of a frame. Each takes what is read from as many `strips` as there are tiles across.
pub(super) fn rows<'a>(
    settings: &'a Settings,
    planes: &'a mut [Plane],
    strips: Vec<Vec<Taker<Strip>>>,
) -> Vec<Row<'a>> {
    let count = strips.len();
    let units = settings.superblock().rows();
    let mut planes: Vec<_> = planes
        .iter_mut()
        .enumerate()
        .map(|(at, plane)| {
            let height = (4 * units) >> settings.shifts(at).1;
            (plane.stride, height, &mut plane.samples[..])
        })
        .collect();
    let mut before = None;
    let mut rows = Vec::with_capacity(count);
    for (number, strips) in strips.into_iter().enumerate() {
        let is_last = number + 1 == count;
        let planes = planes.iter_mut().map(|(stride, height, rest)| {
            let len = if is_last {
                rest.len()
            } else {
                (*height * *stride).min(rest.len())
            };
            let samples = rest.split_off_mut(..len).unwrap_or_default();
            Canvas::new(samples, *stride, number * *height)
        });
        let planes = planes.collect();
        let (after, next) = if is_last {
            (None, None)
        } else {
            let (giver, taker) = pipe();
            (Some(giver), Some(taker))
        };
        rows.push(Row {
            settings,
            planes,
            strips,
            before: before.take(),
            after,
        });
        before = next;
    }
    rows
}

impl Row<'_> {
    pub(super) fn paint(self) -> Result<(), Error> {
        let Row {
            settings,
            planes,
            strips,
            before,
            after,
        } = self;
        let strips: Option<Vec<_>> = strips.iter().map(Taker::take).collect();
        let strips = strips.ok_or(Error::Damaged)?;
        let mut painter = Painter::new(settings, planes)?;
        // a frame that copies from itself is a single row, whose blocks have to stay in order
        let is_free = |work: &Work| !settings.header.block_copy && work.current.is_free();
        let all = strips
            .iter()
            .flat_map(|strip| strip.blocks.iter().map(move |work| (strip, work)));
        for (strip, work) in all.clone().filter(|(_, work)| is_free(work)) {
            painter.paint(strip, work);
        }
        let mut rest = all.filter(|(_, work)| !is_free(work)).peekable();
        if settings.header.block_copy {
            rest.for_each(|(strip, work)| painter.paint(strip, work));
            return Ok(());
        }
        let columns = settings.columns;
        let side = settings.superblock().columns();
        let mut there = if before.is_some() { 0 } else { columns };
        for first in (0..columns).step_by(COLUMNS) {
            let end = (first + COLUMNS).min(columns);
            // those above to the right are needed too
            while there < (end + side).min(columns) {
                let last = before.as_ref().and_then(Taker::take);
                let last = last.ok_or(Error::Damaged)?;
                there = last.columns.end;
                for (at, samples) in last.planes.iter().enumerate() {
                    let start = (4 * last.columns.start) >> settings.shifts(at).0;
                    painter.planes[at].put_above(start, samples);
                }
            }
            while let Some((strip, work)) = rest.next_if(|(_, work)| work.current.column < end) {
                painter.paint(strip, work);
            }
            if let Some(after) = &after {
                let planes = painter.planes.iter().enumerate().map(|(at, plane)| {
                    let shift = settings.shifts(at).0;
                    plane
                        .last((4 * first) >> shift, (4 * end) >> shift)
                        .to_vec()
                });
                after.give(Last {
                    columns: first..end,
                    planes: planes.collect(),
                });
            }
        }
        Ok(())
    }
}

/// Paints blocks.
pub(super) struct Painter<'a> {
    pub(super) settings: &'a Settings,
    pub(super) planes: Vec<Canvas<'a>>,
    pub(super) room: inter::Room,
    /// The coefficients of a transform, in rows of its width.
    values: Box<[i32; COEFFICIENTS]>,
    /// For samples of 8 bits, and for others.
    short: Box<Room<Short>>,
    long: Box<Room<Long>>,
}

/// Where luma ends, for chroma that follows it.
type End = (usize, usize);

impl<'a> Painter<'a> {
    fn new(settings: &'a Settings, planes: Vec<Canvas<'a>>) -> Result<Self, Error> {
        Ok(Self {
            settings,
            planes,
            room: if settings.header.is_intra() {
                inter::Room::default()
            } else {
                inter::Room::new()?
            },
            values: Box::new([0; COEFFICIENTS]),
            short: Box::new(Room::new()),
            long: Box::new(Room::new()),
        })
    }

    fn paint(&mut self, strip: &Strip, work: &Work) {
        let current = &work.current;
        if current.inter.references[0] > 0 {
            let others = &strip.others[work.others..][..work.other_count];
            self.predict_inter(current, others, work.shares);
        } else if current.copied {
            self.copy(current, [strip.columns, strip.rows]);
        }
        let mut words = &strip.words[work.words..];
        let mut end = (0, 0);
        for part in &strip.parts[work.parts..][..work.part_count] {
            if !current.copied {
                self.predict(strip, work, part, end);
                if part.plane == 0 {
                    end = (
                        4 * part.column + part.transform.width(),
                        4 * part.row + part.transform.height(),
                    );
                }
            }
            if part.read.count > 0 {
                let own;
                (own, words) = words.split_at(part.read.count);
                self.add(current.lossless, part, own);
            }
        }
    }

    /// Predicts a part from the samples around it.
    fn predict(&mut self, strip: &Strip, work: &Work, part: &Part, end: End) {
        let current = &work.current;
        let chroma = usize::from(part.plane > 0);
        let (x, y) = (4 * part.column, 4 * part.row);
        let shifts = self.settings.shifts(part.plane);
        let first = (current.column >> shifts.0, current.row >> shifts.1);
        let plane = &mut self.planes[part.plane];
        if current.palettes[chroma] > 0 {
            let palette = &strip.palettes[work.palette];
            let inside = (x - 4 * first.0, y - 4 * first.1);
            for row in 0..part.transform.height() {
                let out = plane.row_mut(x, y + row, part.transform.width());
                palette.row(part.plane, (inside.0, inside.1 + row), out);
            }
            return;
        }
        let (columns, rows) = self.settings.units(part.plane);
        let area = Area {
            x,
            y,
            transform: part.transform,
            above: current.above[chroma] || part.row > first.1,
            left: current.left[chroma] || part.column > first.0,
            above_right: part.above_right,
            below_left: part.below_left,
            width: 4 * columns,
            height: 4 * rows,
            depth: self.settings.sequence.depth,
        };
        let mode = current.modes[chroma];
        let angle = mode
            .angle()
            .map(|angle| angle + 3 * i32::from(current.angles[chroma]));
        let mut predictor = Predictor::new(plane, &area, angle);
        if let Some(filter) = current.recursive.filter(|_| chroma == 0) {
            predictor.recursive(plane, filter);
        } else if let Some(angle) = angle {
            let filtered = self.settings.sequence.edge_filter;
            let filter = filtered.then_some(work.smooth[chroma]);
            predictor.directional(plane, Direction { angle, filter });
        } else {
            predictor.predict(plane, mode);
        }
        if mode == Mode::FromLuma {
            let strength = i32::from(current.from_luma[part.plane - 1]);
            self.follow_luma(strength, part, end);
        }
    }

    /// Adds the detail of luma to chroma.
    fn follow_luma(&mut self, strength: i32, part: &Part, end: End) {
        let (across, down) = self.settings.shifts(part.plane);
        let (width, height) = (part.transform.width(), part.transform.height());
        let (x, y) = (4 * part.column, 4 * part.row);
        let [luma, chroma @ ..] = &mut self.planes[..] else {
            return;
        };
        let mut detail = [[0_i32; 32]; 32];
        let last = (end.0 - (1 << across), end.1 - (1 << down));
        for (at, line) in detail[..height].iter_mut().enumerate() {
            let top = ((y + at) << down).min(last.1);
            for (at, out) in line[..width].iter_mut().enumerate() {
                let left = ((x + at) << across).min(last.0);
                let mut sum = 0;
                for row in top..=top + usize::from(down) {
                    for &sample in luma.row(left, row, 1 << across) {
                        sum += i32::from(sample);
                    }
                }
                *out = sum << (3 - across - down);
            }
        }
        let rows = detail[..height].iter();
        let sum: i32 = rows.map(|line| line[..width].iter().sum::<i32>()).sum();
        let bits = part.transform.across + part.transform.down + 4;
        let average = (sum + (1 << (bits - 1))) >> bits;
        let most = self.settings.most();
        for (at, line) in detail[..height].iter().enumerate() {
            let out = chroma[part.plane - 1].row_mut(x, y + at, width);
            for (out, &luma) in out.iter_mut().zip(line) {
                let more = signed_round(strength * (luma - average), 6);
                *out = (i32::from(*out) + more).clamp(0, most) as u16;
            }
        }
    }

    fn add(&mut self, lossless: bool, part: &Part, words: &[i32]) {
        let Read { rows, kernels, .. } = part.read;
        let target = Target {
            x: 4 * part.column,
            y: 4 * part.row,
            transform: part.transform,
            depth: self.settings.sequence.depth,
        };
        let plane = &mut self.planes[part.plane];
        for &word in words {
            let (place, value) = split(word);
            self.values[place] = value;
        }
        // all of them without loss
        let rows = if lossless { 4 } else { rows };
        let values = &mut self.values[..rows * part.transform.coded().width()];
        if lossless {
            add_lossless(plane, target, values);
        } else if part.read.is_first && kernels == Kernels::default() {
            add_flat(plane, target, values[0]);
        } else if target.depth == 8 {
            add(plane, target, kernels, values, &mut self.short);
        } else {
            add(plane, target, kernels, values, &mut self.long);
        }
        values.fill(0);
    }
}
