//! Puts the samples of a block together from its references (7.11.3 of the specification).

use alloc::vec::Vec;
use core::mem::take;

use super::super::block::Current;
use super::super::frame::{Cell, Settings};
use super::super::header::Motion;
use super::super::mode::Mode;
use super::super::paint::Painter;
use super::super::planes::Stored;
use super::super::predict::{Area, Direction, Predictor};
use super::super::queue::Other;
use super::super::sizes::{Block, Transform};
use super::super::tile::Tile;
use super::blend::{self, Blend};
use super::sample::{EDGE, LANE, MIDDLE, Rounding, SIDE, Side, bend, lines, load, sample};
use super::warp::{Matrix, Shear};
use super::{Shape, Vector};
use crate::Error;
use crate::common::lane::{Lane, Samples, Short};
use crate::common::picture::filled;
use crate::common::sample::Sample;

/// Room for the predictions of a block. Rows are [`SIDE`] apart.
#[derive(Default)]
pub(in super::super) struct Room<S> {
    predictions: [Vec<u16>; 2],
    middle: Vec<u16>,
    edge: Vec<S>,
    /// The weight of the first prediction for each sample of luma, of 64.
    mask: Vec<u16>,
}

impl<S: Stored> Room<S> {
    pub(in super::super) fn new() -> Result<Self, Error> {
        const BLOCK: usize = SIDE * SIDE;
        Ok(Self {
            predictions: [filled(BLOCK, 0)?, filled(BLOCK, 0)?],
            middle: filled(MIDDLE, 0)?,
            edge: filled(EDGE, S::default())?,
            mask: filled(BLOCK, 0)?,
        })
    }
}

/// A part of a plane, in its samples.
#[derive(Clone, Copy)]
struct Part {
    plane: usize,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

/// Where the samples of a part come from.
#[derive(Clone, Copy)]
struct Origin {
    reference: i8,
    vector: Vector,
    filters: [u8; 2],
    /// When it does not only move: how.
    matrix: Option<(Matrix, Shear)>,
}

impl Origin {
    fn of(other: &Other) -> Self {
        Self {
            reference: other.reference,
            vector: other.vector,
            filters: other.filters,
            matrix: None,
        }
    }
}

impl Tile<'_> {
    /// Keeps the other blocks whose motion a block is predicted with too. Tells whether they share
    /// its chroma.
    pub(in super::super) fn find_others(&mut self, current: &Current) -> bool {
        if current.inter.references[0] <= 0 {
            return false;
        }
        if current.inter.shape == Shape::Overlapped {
            self.find_around(current);
            return false;
        }
        current.chroma && self.find_shared(current)
    }

    /// The small blocks whose chroma the last of them has, and itself. `false` when that is only
    /// its own.
    fn find_shared(&mut self, current: &Current) -> bool {
        let block = current.block;
        let shifts = self.settings.shifts(1);
        let before = |at: usize, side: u8, shift: u8| {
            // where the first of them starts
            if side < shift { at - 1 } else { at }
        };
        let column = before(current.column, block.across, shifts.0);
        let row = before(current.row, block.down, shifts.1);
        if (column, row) == (current.column, current.row) {
            return false;
        }
        let cells = &self.frame.cells;
        let places = (row..=current.row)
            .flat_map(|row| (column..=current.column).map(move |column| (column, row)));
        let mut all = places.clone().map(|(column, row)| cells.at(column, row));
        if !all.all(|cell| cell.references[0] > 0) {
            return false;
        }
        let others = places.map(|(column, row)| Other::of(cells.at(column, row), false, (0, 0)));
        self.strip.others.extend(others);
        true
    }

    /// The blocks above and at the left whose predictions are mixed in near them.
    fn find_around(&mut self, current: &Current) {
        /// Most units of 4 samples one of the others is used for.
        const LONGEST: usize = 16;
        /// Most of the others.
        const MOST: u8 = 4;
        let block = current.block;
        let cells = &self.frame.cells;
        let others = &mut self.strip.others;
        if current.above[0] {
            let end = (current.column + block.columns()).min(self.settings.columns);
            let mut column = current.column;
            let mut left = block.across.min(MOST);
            while left > 0 && column < end {
                let cell = cells.at(column | 1, current.row - 1);
                let step = cell.block.columns().clamp(2, LONGEST);
                if cell.references[0] > 0 {
                    left -= 1;
                    others.push(Other::of(cell, true, (column, step)));
                }
                column += step;
            }
        }
        if current.left[0] {
            let end = (current.row + block.rows()).min(self.settings.rows);
            let mut row = current.row;
            let mut left = block.down.min(MOST);
            while left > 0 && row < end {
                let cell = cells.at(current.column - 1, row | 1);
                let step = cell.block.rows().clamp(2, LONGEST);
                if cell.references[0] > 0 {
                    left -= 1;
                    others.push(Other::of(cell, false, (row, step)));
                }
                row += step;
            }
        }
    }
}

impl Other {
    fn of(cell: &Cell, above: bool, (at, count): (usize, usize)) -> Self {
        Self {
            reference: cell.references[0],
            vector: cell.vectors[0],
            filters: cell.filters,
            above,
            at,
            count,
        }
    }
}

impl<S: Stored> Painter<'_, S> {
    /// Predicts a block from other frames, with `others` that share its chroma or are around it.
    pub(in super::super) fn predict_inter(
        &mut self,
        current: &Current,
        others: &[Other],
        shares: bool,
    ) {
        let mut room = take(&mut self.room);
        let planes = if current.chroma { 3 } else { 1 };
        for plane in 0..planes {
            if plane > 0 && shares {
                self.predict_shared(&mut room, current, plane, others);
            } else {
                self.predict_plane(&mut room, current, plane, others);
            }
        }
        self.room = room;
    }

    /// Predicts chroma that several small blocks share, each part as its own block.
    fn predict_shared(
        &mut self,
        room: &mut Room<S>,
        current: &Current,
        plane: usize,
        others: &[Other],
    ) {
        let block = current.block;
        let shifts = self.settings.shifts(plane);
        let (width, height) = (
            (4 * block.columns()) >> shifts.0,
            (4 * block.rows()) >> shifts.1,
        );
        let (x, y) = (
            4 * (current.column >> shifts.0),
            4 * (current.row >> shifts.1),
        );
        // two in a row, or one when only its height is shared
        let across = if block.across < shifts.0 { 2 } else { 1 };
        let rounding = self.rounding(false);
        for (at, other) in others.iter().enumerate() {
            let part = Part {
                plane,
                x: x + at % across * width,
                y: y + at / across * height,
                width,
                height,
            };
            let [out, _] = &mut room.predictions;
            let between = (&mut room.middle[..], &mut room.edge[..]);
            self.fetch(between, part, &Origin::of(other), rounding, out);
            self.put(part, out);
        }
    }

    fn rounding(&self, two: bool) -> Rounding {
        Rounding::new(two, self.settings.sequence.depth)
    }

    fn predict_plane(
        &mut self,
        room: &mut Room<S>,
        current: &Current,
        plane: usize,
        others: &[Other],
    ) {
        let shifts = self.settings.shifts(plane);
        let size = current.block.on_plane(shifts);
        let part = Part {
            plane,
            x: 4 * (current.column >> shifts.0),
            y: 4 * (current.row >> shifts.1),
            width: 4 * size.columns(),
            height: 4 * size.rows(),
        };
        let inter = &current.inter;
        let two = inter.has_two();
        let rounding = self.rounding(two);
        for (at, out) in room
            .predictions
            .iter_mut()
            .enumerate()
            .take(1 + usize::from(two))
        {
            let origin = Origin {
                reference: inter.references[at],
                vector: inter.vectors[at],
                filters: inter.filters,
                matrix: self.matrix(current, at, part),
            };
            let between = (&mut room.middle[..], &mut room.edge[..]);
            self.fetch(between, part, &origin, rounding, out);
        }
        if two {
            self.blend(room, current, part, rounding);
        } else if let Blend::Intra { mode, wedge } = inter.blend {
            self.blend_intra(room, current, part, (mode, wedge));
        } else {
            self.put(part, &room.predictions[0]);
        }
        if inter.shape == Shape::Overlapped {
            self.overlap(room, current, part, others);
        }
    }

    /// How the part turns or stretches.
    fn matrix(&self, current: &Current, at: usize, part: Part) -> Option<(Matrix, Shear)> {
        let header = &self.settings.header;
        let inter = &current.inter;
        if part.width < 8 || part.height < 8 || header.motion.whole {
            return None;
        }
        if let Shape::Warped(Some(matrix)) = inter.shape {
            return Some((matrix, Shear::new(&matrix)?));
        }
        let reference = inter.references[at];
        let global = &header.global[usize::from(reference.unsigned_abs())];
        if !inter.global
            || global.motion <= Motion::Translation
            || self.settings.scale(reference).is_some()
        {
            return None;
        }
        Some((global.matrix, Shear::new(&global.matrix)?))
    }

    /// Makes the samples of a part.
    fn fetch(
        &self,
        room: (&mut [u16], &mut [S]),
        part: Part,
        origin: &Origin,
        rounding: Rounding,
        out: &mut [u16],
    ) {
        let settings: &Settings = self.settings;
        let Some(source) = settings.source::<S>(origin.reference, part.plane) else {
            return;
        };
        let shifts = settings.shifts(part.plane);
        let across = Side {
            at: part.x,
            len: part.width,
            by: origin.vector.across,
            shift: shifts.0,
            filter: origin.filters[1],
        };
        let down = Side {
            at: part.y,
            len: part.height,
            by: origin.vector.down,
            shift: shifts.1,
            filter: origin.filters[0],
        };
        if let Some((matrix, shear)) = &origin.matrix {
            bend(source, (across, down), (matrix, *shear), rounding, out);
        } else {
            let scale = settings.scale(origin.reference);
            sample(source, (across, down), scale, rounding, room, out);
        }
    }

    /// Puts whole samples in their place.
    fn put(&mut self, part: Part, from: &[u16]) {
        let most = Short::all(self.settings.most() as i16);
        let rows = self.planes[part.plane].below_mut(part.x, part.y);
        for (row, from) in rows.zip(lines(from)).take(part.height) {
            for (out, from) in row[..part.width].chunks_mut(LANE).zip(from.chunks(LANE)) {
                store_some(load(from, 0).within(Short::zero(), most), out);
            }
        }
    }

    /// Puts two predictions together.
    fn blend(&mut self, room: &mut Room<S>, current: &Current, part: Part, rounding: Rounding) {
        let inter = &current.inter;
        let [first, second] = &room.predictions;
        let (mask, size) = (&mut room.mask, (part.width, part.height));
        match inter.blend {
            Blend::Wedge { index, other } if part.plane == 0 => {
                blend::wedge(mask, current.block, index, other);
            }
            Blend::Difference { other } if part.plane == 0 => {
                let shift = u32::from(self.settings.sequence.depth) - 8 + rounding.rest;
                blend::difference(mask, [first, second], size, shift, other);
            }
            _ => {}
        }
        if matches!(inter.blend, Blend::Wedge { .. } | Blend::Difference { .. }) {
            self.blend_masked(room, part, rounding);
            return;
        }
        let settings = self.settings;
        let [by_first, by_second] = if let Blend::Distance = inter.blend {
            blend::by_distance(inter.references.map(|reference| settings.since(reference)))
        } else {
            [8; 2]
        };
        let most = Short::all(settings.most() as i16);
        let rows = self.planes[part.plane].below_mut(part.x, part.y);
        let from = lines(first).zip(lines(second));
        let by = [by_first, by_second].map(Short::all);
        let bias = i32::from(rounding.bias) << 4;
        for (row, (first, second)) in rows.zip(from).take(part.height) {
            for (at, out) in row[..part.width].chunks_mut(LANE).enumerate() {
                let both = [first, second].map(|row| load(row, at * LANE));
                let sample = Short::blend(both, by, bias, rounding.rest + 4);
                store_some(sample.within(Short::zero(), most), out);
            }
        }
    }

    /// Puts two predictions together, each sample as the mask tells.
    fn blend_masked(&mut self, room: &Room<S>, part: Part, rounding: Rounding) {
        let [first, second] = &room.predictions;
        let most = Short::all(self.settings.most() as i16);
        let shifts = self.settings.shifts(part.plane);
        let rows = self.planes[part.plane].below_mut(part.x, part.y);
        let from = lines(first).zip(lines(second));
        let bias = i32::from(rounding.bias) << 6;
        for (y, (row, (first, second))) in rows.zip(from).take(part.height).enumerate() {
            for (at, out) in row[..part.width].chunks_mut(LANE).enumerate() {
                let both = [first, second].map(|row| load(row, at * LANE));
                let by = parts(blend::weights(&room.mask, shifts, at * LANE, y));
                let sample = Short::blend(both, by, bias, rounding.rest + 6);
                store_some(sample.within(Short::zero(), most), out);
            }
        }
    }

    /// Puts a prediction together with one from the samples around the block.
    fn blend_intra(
        &mut self,
        room: &mut Room<S>,
        current: &Current,
        part: Part,
        (mode, wedge): (Mode, Option<u8>),
    ) {
        let settings = self.settings;
        let shifts = settings.shifts(part.plane);
        let size = current.block.on_plane(shifts);
        let chroma = usize::from(part.plane > 0);
        let (columns, rows) = settings.units(part.plane);
        let area = Area {
            x: part.x,
            y: part.y,
            transform: Transform::new(size.across, size.down),
            above: current.above[chroma],
            left: current.left[chroma],
            above_right: false,
            below_left: false,
            width: 4 * columns,
            height: 4 * rows,
            depth: settings.sequence.depth,
        };
        let plane = &mut self.planes[part.plane];
        let mut predictor = Predictor::new(plane, &area, mode.angle());
        if let Some(angle) = mode.angle() {
            let filter = None;
            predictor.directional(plane, Direction { angle, filter });
        } else {
            predictor.predict(plane, mode);
        }
        if let Some(index) = wedge.filter(|_| part.plane == 0) {
            blend::wedge(&mut room.mask, current.block, index, false);
        }
        let most = Short::all(settings.most() as i16);
        let rows = plane.below_mut(part.x, part.y);
        let from = lines(&room.predictions[0]);
        for (y, (row, from)) in rows.zip(from).take(part.height).enumerate() {
            for (at, out) in row[..part.width].chunks_mut(LANE).enumerate() {
                let x = at * LANE;
                let weights = if wedge.is_some() {
                    blend::weights(&room.mask, shifts, x, y)
                } else {
                    let size = (part.width, part.height);
                    let mut weights = [0; LANE];
                    for (x, weight) in (x..part.width).zip(&mut weights) {
                        *weight = blend::fading(mode, size, x, y);
                    }
                    Short::load(&weights)
                };
                mix_in(out, load(from, x), weights, most);
            }
        }
    }

    /// Mixes what the blocks above and at the left would predict into the samples near them.
    fn overlap(&mut self, room: &mut Room<S>, current: &Current, part: Part, others: &[Other]) {
        /// Most samples of luma that are changed.
        const FARTHEST: usize = 32;
        let shifts = self.settings.shifts(part.plane);
        let on_plane: Block = current.block.on_plane(shifts);
        for other in others {
            let part = if !other.above {
                Part {
                    y: (4 * other.at) >> shifts.1,
                    width: (part.width / 2).min(FARTHEST >> shifts.0),
                    height: part.height.min((4 * other.count) >> shifts.1),
                    ..part
                }
            } else if on_plane.is_large() {
                Part {
                    x: (4 * other.at) >> shifts.0,
                    width: part.width.min((4 * other.count) >> shifts.0),
                    height: (part.height / 2).min(FARTHEST >> shifts.1),
                    ..part
                }
            } else {
                continue;
            };
            self.mix(room, part, other);
        }
    }

    /// Mixes the prediction of a block above, or at the left, into a part.
    fn mix(&mut self, room: &mut Room<S>, part: Part, other: &Other) {
        let [out, _] = &mut room.predictions;
        let rounding = self.rounding(false);
        let between = (&mut room.middle[..], &mut room.edge[..]);
        self.fetch(between, part, &Origin::of(other), rounding, out);
        let most = Short::all(self.settings.most() as i16);
        let weights = keeps(if other.above { part.height } else { part.width });
        let rows = self.planes[part.plane].below_mut(part.x, part.y);
        for (y, (row, from)) in rows.zip(lines(out)).take(part.height).enumerate() {
            for (at, out) in row[..part.width].chunks_mut(LANE).enumerate() {
                let weights = if other.above {
                    Short::all(weights[y] as i16)
                } else {
                    load_some(&weights[at * LANE..])
                };
                mix_in(out, load(from, at * LANE), weights, most);
            }
        }
    }
}

/// Up to eight samples.
#[inline(always)]
fn load_some<S: Sample>(samples: &[S]) -> Short {
    if let Some(samples) = samples.first_chunk() {
        return S::load(samples);
    }
    let mut all = [S::default(); LANE];
    all[..samples.len()].copy_from_slice(samples);
    S::load(&all)
}

/// As many as there is room for in `out`, eight at most.
#[inline(always)]
fn store_some<S: Sample>(lane: Short, out: &mut [S]) {
    if let Some(out) = out.first_chunk_mut() {
        return S::store(lane, out);
    }
    let mut all = [S::default(); LANE];
    S::store(lane, &mut all);
    let len = out.len();
    out.copy_from_slice(&all[..len]);
}

/// The weights of the first of two, and of the other, that make 64 together.
#[inline(always)]
fn parts(weights: Short) -> [Short; 2] {
    [weights, Short::all(64).minus(weights)]
}

/// Mixes up to eight others into samples, whose own `weights` are of 64.
#[inline(always)]
fn mix_in<S: Sample>(samples: &mut [S], others: Short, weights: Short, most: Short) {
    let both = [load_some(samples), others.within(Short::zero(), most)];
    store_some(Short::blend(both, parts(weights), 0, 6), samples);
}

/// How much of a block's own prediction is kept, of 64, from its edge on.
fn keeps(len: usize) -> &'static [u16] {
    match len {
        ..=2 => &[45, 64],
        3..=4 => &[39, 50, 59, 64],
        5..=8 => &[36, 42, 48, 53, 57, 61, 64, 64],
        9..=16 => &[
            34, 37, 40, 43, 46, 49, 52, 54, 56, 58, 60, 61, 64, 64, 64, 64,
        ],
        _ => &[
            33, 35, 36, 38, 40, 41, 43, 44, 45, 47, 48, 50, 51, 52, 53, 55, 56, 57, 58, 59, 60, 60,
            61, 62, 64, 64, 64, 64, 64, 64, 64, 64,
        ],
    }
}
