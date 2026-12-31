//! Reads how a block is predicted from other frames (5.11.18 to 5.11.29 of the specification).

pub(super) mod blend;
mod choice;
pub(super) mod field;
mod predict;
mod sample;
mod stack;
mod vector;
mod warp;

use self::blend::Blend;
use self::choice::{Beside, NONE};
use self::stack::Stack;
use self::warp::Matrix;
use super::block::Current;
use super::frame::Cell;
use super::header::{Interpolation, Motion};
use super::sizes::Block;
use super::tile::Tile;

pub(super) use predict::Room;
pub(super) use sample::{Scale, Source};
pub(super) use vector::Vector;

/// What a block takes from other frames, or from elsewhere in its own.
#[derive(Clone, Copy, Debug)]
pub(super) struct Inter {
    /// 0 for the frame itself. The second is -1 for none.
    pub(super) references: [i8; 2],
    pub(super) vectors: [Vector; 2],
    /// Whether it moves with the whole frame.
    pub(super) global: bool,
    /// Whether it has a vector that is not one of those around it.
    pub(super) new: bool,
    /// The filters down and across, in the order of [`Interpolation`].
    pub(super) filters: [u8; 2],
    shape: Shape,
    blend: Blend,
    /// Whether nothing more is told of it.
    pub(super) silent: bool,
    /// Whether its two predictions are blended by a mask, and if not, whether evenly.
    pub(super) masked: bool,
    pub(super) even: bool,
}

impl Default for Inter {
    fn default() -> Self {
        Self {
            references: NONE,
            vectors: [Vector::default(); 2],
            global: false,
            new: false,
            filters: [0; 2],
            shape: Shape::Whole,
            blend: Blend::Even,
            silent: false,
            masked: false,
            even: true,
        }
    }
}

impl Inter {
    pub(super) fn has_two(&self) -> bool {
        self.references[1] > 0
    }

    /// Whether samples around the block are used too.
    pub(super) fn is_blended_with_intra(&self) -> bool {
        matches!(self.blend, Blend::Intra { .. })
    }
}

/// How the samples of a block move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Whole,
    /// Those near its edges with the neighbours too.
    Overlapped,
    /// Along the blocks around it, `None` when they do not tell how.
    Warped(Option<Matrix>),
}

/// How a vector is told.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Nearest,
    Near,
    Global,
    New,
}

impl Tile<'_> {
    fn beside(&self, current: &Current) -> Beside {
        Beside(
            self.neighbours(current)
                .map(|cell| cell.map(|cell| cell.references)),
        )
    }

    /// Reads whether nothing more is told of a block.
    pub(super) fn read_silent(&mut self, current: &mut Current) {
        let header = &self.settings.header;
        let segment = &header.segments.all[usize::from(current.segment)];
        let small = current.block.across == 0 || current.block.down == 0;
        if header.motion.skip_pair.is_none() || segment.is_early() || small {
            return;
        }
        let near = self.neighbours(current);
        let context = near.iter().flatten().filter(|cell| cell.silent).count();
        current.inter.silent = self.symbols.flag(&mut self.moves.skip_mode[context]);
    }

    /// Reads whether a block is predicted from other frames.
    pub(super) fn read_is_copied(&mut self, current: &Current) -> bool {
        let segment = &self.settings.header.segments.all[usize::from(current.segment)];
        if current.inter.silent {
            true
        } else if let Some(reference) = segment.reference {
            reference > 0
        } else if segment.global {
            true
        } else {
            let context = self.beside(current).copied_context();
            self.symbols.flag(&mut self.moves.is_copied[context])
        }
    }

    /// Reads all that tells how a block is predicted from other frames.
    pub(super) fn read_inter(&mut self, current: &mut Current) {
        let header = &self.settings.header;
        let block = current.block;
        let segment = &header.segments.all[usize::from(current.segment)];
        current.inter.references = match header.motion.skip_pair {
            Some(pair) if current.inter.silent => pair,
            _ => {
                let two = header.motion.compound && block.across > 0 && block.down > 0;
                self.beside(current)
                    .read(&mut self.symbols, &mut self.moves, segment, two)
            }
        };
        let stack = self.likely_vectors(current);
        let ways = if current.inter.silent {
            [Way::Nearest; 2]
        } else if segment.skip || segment.global {
            [Way::Global; 2]
        } else if current.inter.has_two() {
            self.read_ways(&stack)
        } else {
            [self.read_way(&stack); 2]
        };
        let count = 1 + usize::from(current.inter.has_two());
        current.inter.global = ways[..count] == [Way::Global; 2][..count];
        current.inter.new = ways.contains(&Way::New);
        self.read_vectors(current, &stack, ways, count);
        if !current.inter.silent {
            self.read_blended_intra(current);
            self.read_shape(current);
            self.read_blend(current);
        }
        self.read_filters(current);
    }

    fn read_way(&mut self, stack: &Stack) -> Way {
        let (moves, symbols) = (&mut self.moves, &mut self.symbols);
        let contexts = stack.contexts;
        if !symbols.flag(&mut moves.new[contexts.new]) {
            Way::New
        } else if !symbols.flag(&mut moves.global[contexts.global]) {
            Way::Global
        } else if !symbols.flag(&mut moves.near[contexts.near]) {
            Way::Nearest
        } else {
            Way::Near
        }
    }

    fn read_ways(&mut self, stack: &Stack) -> [Way; 2] {
        const WAYS: [[Way; 2]; 8] = [
            [Way::Nearest, Way::Nearest],
            [Way::Near, Way::Near],
            [Way::Nearest, Way::New],
            [Way::New, Way::Nearest],
            [Way::Near, Way::New],
            [Way::New, Way::Near],
            [Way::Global, Way::Global],
            [Way::New, Way::New],
        ];
        let cdf = &mut self.moves.modes_two[stack.contexts.both()];
        WAYS[self.symbols.read(cdf)]
    }

    /// Reads which of the likely vectors are used, and how others differ from them.
    fn read_vectors(&mut self, current: &mut Current, stack: &Stack, ways: [Way; 2], count: usize) {
        let first = if ways == [Way::New; 2] {
            Some(0)
        } else {
            ways.contains(&Way::Near).then_some(1)
        };
        let mut place = first.unwrap_or(0);
        if let Some(first) = first {
            for at in first..first + 2 {
                if stack.count <= at + 1 {
                    break;
                }
                let further = &mut self.moves.further[stack.further_context(at)];
                if !self.symbols.flag(further) {
                    break;
                }
                place = at + 1;
            }
        }
        for (at, way) in ways.into_iter().enumerate().take(count) {
            let place = match way {
                Way::Nearest => 0,
                Way::New if stack.count <= 1 => 0,
                _ => place,
            };
            let likely = stack.pair(place)[at];
            current.inter.vectors[at] = match way {
                Way::Global => stack.global[at],
                Way::New => likely.read(
                    &mut self.symbols,
                    &mut self.moves.vectors,
                    &self.settings.header.motion,
                ),
                _ => likely,
            };
        }
    }

    /// Reads how far a block copied from its own frame moved.
    pub(super) fn read_own_vector(&mut self, current: &Current) -> Vector {
        let stack = self.likely_vectors(current);
        let size = self.settings.superblock().rows();
        let mut near = [0, 1].into_iter().map(|at| stack.pair(at)[0]);
        let likely = near.find(|&vector| vector != Vector::default());
        let likely = likely.unwrap_or_else(|| {
            let far = 32 * size as i32;
            if current.row < self.rows[0] + size {
                // samples of the last 256 across may not be ready
                Vector::new(0, -far - 8 * 256)
            } else {
                Vector::new(-far, 0)
            }
        });
        likely.read(
            &mut self.symbols,
            &mut self.modes.vectors,
            &self.settings.header.motion,
        )
    }

    /// Reads whether a block is blended with a prediction from the samples around it.
    fn read_blended_intra(&mut self, current: &mut Current) {
        let block = current.block;
        let is_right_size = (1..=3).contains(&block.across)
            && (1..=3).contains(&block.down)
            && block.across.abs_diff(block.down) < 2;
        if !self.settings.sequence.blended_intra || current.inter.has_two() || !is_right_size {
            return;
        }
        let (moves, symbols) = (&mut self.moves, &mut self.symbols);
        let group = usize::from(block.group()) - 1;
        if !symbols.flag(&mut moves.blend_intra[group]) {
            return;
        }
        let mode = blend::INTRA[symbols.read(&mut moves.blend_intra_mode[group])];
        let number = block.number();
        let wedge = symbols
            .flag(&mut moves.blend_intra_wedge[number])
            .then(|| symbols.read(&mut moves.wedge[number]) as u8);
        current.inter.references[1] = 0;
        current.inter.blend = Blend::Intra { mode, wedge };
    }

    /// Reads how the samples of a block move.
    fn read_shape(&mut self, current: &mut Current) {
        let header = &self.settings.header;
        let motion = &header.motion;
        let block = current.block;
        let inter = &current.inter;
        let reference = inter.references[0];
        let bends = header.global[usize::from(reference.unsigned_abs())].motion;
        if !motion.switchable
            || block.across == 0
            || block.down == 0
            || (!motion.whole && inter.global && bends > Motion::Translation)
            || inter.references[1] >= 0
            || !self.has_moving_neighbour(current)
        {
            return;
        }
        let paths = self.paths_around(current);
        let number = block.number();
        let (moves, symbols) = (&mut self.moves, &mut self.symbols);
        let scaled = self.settings.scale(reference).is_some();
        let kind = if motion.whole || paths.is_empty() || !motion.warped || scaled {
            usize::from(symbols.flag(&mut moves.overlapped[number]))
        } else {
            symbols.read(&mut moves.motion[number])
        };
        current.inter.shape = match kind {
            0 => Shape::Whole,
            1 => Shape::Overlapped,
            _ => Shape::Warped(paths.matrix(current)),
        };
    }

    /// Reads how the predictions from two references are blended.
    fn read_blend(&mut self, current: &mut Current) {
        if !current.inter.has_two() {
            return;
        }
        let sequence = &self.settings.sequence;
        let near = self.neighbours(current);
        // the latest reference counts for those that have one
        let sum = |own: fn(&Cell) -> bool, latest: usize| -> usize {
            let near = near.iter().flatten();
            near.map(|cell| match cell.references {
                [_, second] if second > 0 => own(cell).into(),
                [7, _] => latest,
                _ => 0,
            })
            .sum()
        };
        let masked = sum(|cell| cell.masked, 3).min(5);
        let settings = self.settings;
        let [first, second] = current
            .inter
            .references
            .map(|reference| settings.since(reference).abs());
        let even = sum(|cell| cell.even, 1) + if first == second { 3 } else { 0 };
        let (moves, symbols) = (&mut self.moves, &mut self.symbols);
        let inter = &mut current.inter;
        inter.masked = sequence.masks && symbols.flag(&mut moves.masked[masked]);
        if !inter.masked {
            inter.even = !sequence.distance_weights || symbols.flag(&mut moves.even[even]);
            if !inter.even {
                inter.blend = Blend::Distance;
            }
            return;
        }
        let number = current.block.number();
        inter.blend = if blend::has_wedge(current.block) && !symbols.flag(&mut moves.mask[number]) {
            Blend::Wedge {
                index: symbols.read(&mut moves.wedge[number]) as u8,
                other: symbols.bit(),
            }
        } else {
            Blend::Difference {
                other: symbols.bit(),
            }
        };
    }

    /// Reads how samples between those of the references are made.
    fn read_filters(&mut self, current: &mut Current) {
        let interpolation = self.settings.header.motion.interpolation;
        if interpolation != Interpolation::Switchable {
            current.inter.filters = [interpolation as u8; 2];
            return;
        }
        if !self.needs_filters(current) {
            return;
        }
        let reference = current.inter.references[0];
        let near = self.neighbours(current).map(|cell| {
            cell.filter(|cell| cell.references.contains(&reference))
                .map(|cell| cell.filters)
        });
        let two = usize::from(current.inter.has_two());
        let ways = if self.settings.sequence.dual_filter {
            2
        } else {
            1
        };
        for way in 0..ways {
            const NONE: u8 = 3;
            let near = near.map(|filters| filters.map_or(NONE, |filters| filters[way]));
            let likely = match near {
                [above, left] if above == left => above,
                [NONE, one] | [one, NONE] => one,
                _ => NONE,
            };
            let context = (2 * way + two) * 4 + usize::from(likely);
            let read = self.symbols.read(&mut self.moves.filter[context]) as u8;
            current.inter.filters[way..].fill(read);
        }
    }

    fn needs_filters(&self, current: &Current) -> bool {
        let inter = &current.inter;
        if inter.silent || matches!(inter.shape, Shape::Warped(_)) {
            return false;
        }
        let large = current.block.across > 0 && current.block.down > 0;
        if !large || !inter.global {
            return true;
        }
        let global = &self.settings.header.global;
        let mut references = inter.references.iter().filter(|&&reference| reference > 0);
        references.any(|reference| {
            global[usize::from(reference.unsigned_abs())].motion == Motion::Translation
        })
    }
}

/// The size of the statistics a block uses, from 0 to 3.
impl Block {
    pub(super) fn group(self) -> u8 {
        self.across.min(self.down).min(3)
    }
}
