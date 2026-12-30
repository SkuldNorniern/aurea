//! Reads the coefficients of a block and puts its samples together (5.11.34 to 5.11.48 and 7.12 of
//! the specification).

use alloc::boxed::Box;
use core::mem::take;

use super::block::Current;
use super::mode::{Class, Kernels, Mode, Set};
use super::predict::{Area, Direction, Predictor, signed_round};
use super::quantize::Steps;
use super::sizes::{Block, Transform};
use super::symbols::Symbols;
use super::tables::{Order, scan};
use super::tile::Tile;
use super::transform::{Room, Target, add, add_flat, add_lossless};
use crate::Error;
use crate::common::lane::{Long, Short};

/// Cells from one row of sizes to the next: the longest one and 4 more, which are read past its end.
const STRIDE: usize = 32 + 4;
/// Cells that are read from one on.
const REACH: usize = 4 * STRIDE + 1;

/// The coefficients of a transform.
pub(super) struct Levels {
    /// How large each is, 15 at most, and 256 times that, 3 at most.
    sizes: [u16; STRIDE * STRIDE],
    /// The places of those that are not zero, the last one first.
    used: [u16; 32 * 32],
    /// What they stand for, in rows of the width.
    values: [i32; 32 * 32],
    /// For samples of 8 bits, and for others.
    room: Room<Short>,
    wide_room: Room<Long>,
}

impl Levels {
    pub(super) fn new() -> Box<Self> {
        Box::new(Self {
            sizes: [0; STRIDE * STRIDE],
            used: [0; 32 * 32],
            values: [0; 32 * 32],
            room: Room::new(),
            wide_room: Room::new(),
        })
    }
}

/// A transform of one plane, `column` and `row` in units of 4 of its samples.
#[derive(Clone, Copy)]
struct Part {
    plane: usize,
    column: usize,
    row: usize,
    transform: Transform,
}

/// Coefficients that were read.
struct Read {
    count: usize,
    /// Rows up to the last one that has any.
    rows: usize,
    kernels: Kernels,
}

/// How the rest of a block's transforms are done.
struct Work<'a> {
    current: &'a Current,
    /// Where luma ends, for chroma that follows it.
    luma_end: (usize, usize),
    steps: [Steps<'a>; 3],
    /// Whether a smooth block is beside this one, in luma, then chroma.
    smooth: [bool; 2],
}

impl Tile<'_> {
    /// Predicts the block's samples and adds what the coefficients stand for.
    pub(super) fn reconstruct(&mut self, current: &Current) -> Result<(), Error> {
        /// Units across the largest part done in one go.
        const CHUNK: usize = 16;
        let block = current.block;
        let planes = if current.chroma { 3 } else { 1 };
        let segment = &self.settings.header.segments.all[usize::from(current.segment)];
        let quantizer = segment.quantizer(self.quantizer);
        let mut work = Work {
            current,
            luma_end: (0, 0),
            steps: [0, 1, 2].map(|plane| Steps::new(self.settings, plane, quantizer, segment)),
            smooth: [
                self.is_beside_smooth(current, 0),
                self.is_beside_smooth(current, 1),
            ],
        };
        let part = Block::new(block.across.min(4), block.down.min(4));
        for down in (0..block.rows()).step_by(CHUNK) {
            for across in (0..block.columns()).step_by(CHUNK) {
                for plane in 0..planes {
                    self.reconstruct_part(&mut work, plane, (across, down), part)?;
                }
            }
        }
        Ok(())
    }

    /// Does the transforms of 64 by 64 samples at most, `across` and `down` in the block.
    fn reconstruct_part(
        &mut self,
        work: &mut Work<'_>,
        plane: usize,
        (across, down): (usize, usize),
        part: Block,
    ) -> Result<(), Error> {
        let current = work.current;
        let shifts = self.settings.shifts(plane);
        let size = part.on_plane(shifts);
        let column = (current.column >> shifts.0) + (across >> shifts.0);
        let row = (current.row >> shifts.1) + (down >> shifts.1);
        if plane == 0 && current.copied && !current.lossless {
            return self.reconstruct_tree(work, (column, row), size);
        }
        let transform = if current.lossless {
            Transform::T4
        } else if plane == 0 {
            current.transform
        } else {
            let largest = current.block.on_plane(shifts).transform();
            largest.coded()
        };
        for y in (row..row + size.rows()).step_by(transform.rows()) {
            for x in (column..column + size.columns()).step_by(transform.columns()) {
                let part = Part {
                    plane,
                    column: x,
                    row: y,
                    transform,
                };
                self.reconstruct_transform(work, part)?;
            }
        }
        Ok(())
    }

    /// Does the luma of a copied block, whose transforms have sizes of their own.
    fn reconstruct_tree(
        &mut self,
        work: &mut Work<'_>,
        (column, row): (usize, usize),
        block: Block,
    ) -> Result<(), Error> {
        if row >= self.settings.rows || column >= self.settings.columns {
            return Ok(());
        }
        let whole = self.frame.cells.at(column, row).transform;
        if block.across <= whole.across && block.down <= whole.down {
            let part = Part {
                plane: 0,
                column,
                row,
                transform: Transform::new(block.across, block.down),
            };
            return self.reconstruct_transform(work, part);
        }
        let smaller = Transform::new(block.across, block.down).split();
        let half = Block::new(smaller.across, smaller.down);
        for y in (row..row + block.rows()).step_by(half.rows()) {
            for x in (column..column + block.columns()).step_by(half.columns()) {
                self.reconstruct_tree(work, (x, y), half)?;
            }
        }
        Ok(())
    }

    fn reconstruct_transform(&mut self, work: &mut Work<'_>, part: Part) -> Result<(), Error> {
        let (columns, rows) = self.settings.units(part.plane);
        if part.column >= columns || part.row >= rows {
            return Ok(());
        }
        let Part {
            plane, transform, ..
        } = part;
        let current = work.current;
        if !current.copied {
            self.predict(work, part);
            if plane == 0 {
                work.luma_end = (
                    4 * part.column + transform.width(),
                    4 * part.row + transform.height(),
                );
            }
        }
        if !current.skip {
            let read = self.read_coefficients(work, part)?;
            if read.count > 0 {
                self.add(work, part, &read);
            }
        }
        self.frame.transforms[usize::from(plane > 0)].fill(
            (part.column, part.row),
            (transform.columns(), transform.rows()),
            transform,
        );
        self.finish(part);
        Ok(())
    }

    /// Where a part is in the superblock.
    fn in_superblock(&self, part: Part) -> (usize, usize) {
        let mask = self.superblock().columns() - 1;
        let (across, down) = self.settings.shifts(part.plane);
        (part.column & (mask >> across), part.row & (mask >> down))
    }

    /// Takes note that the part is done.
    fn finish(&mut self, part: Part) {
        let (x, y) = self.in_superblock(part);
        let bits = ((1_u64 << part.transform.columns()) - 1) << (x + 1);
        for row in &mut self.done[part.plane][y + 1..][..part.transform.rows()] {
            *row |= bits;
        }
    }

    fn predict(&mut self, work: &Work<'_>, part: Part) {
        let current = work.current;
        let chroma = usize::from(part.plane > 0);
        let (x, y) = (4 * part.column, 4 * part.row);
        let shifts = self.settings.shifts(part.plane);
        let first = (current.column >> shifts.0, current.row >> shifts.1);
        if current.palettes[chroma] > 0 {
            let inside = (x - 4 * first.0, y - 4 * first.1);
            for row in 0..part.transform.height() {
                let out = self.frame.planes[part.plane].row_mut(x, y + row, part.transform.width());
                self.palettes
                    .row(part.plane, (inside.0, inside.1 + row), out);
            }
            return;
        }
        let (across, down) = self.in_superblock(part);
        let done = &self.done[part.plane];
        let (columns, rows) = self.settings.units(part.plane);
        let area = Area {
            x,
            y,
            transform: part.transform,
            above: current.above[chroma] || part.row > first.1,
            left: current.left[chroma] || part.column > first.0,
            above_right: done[down] >> (across + part.transform.columns() + 1) & 1 == 1,
            below_left: done[down + part.transform.rows() + 1] >> across & 1 == 1,
            width: 4 * columns,
            height: 4 * rows,
            depth: self.settings.sequence.depth,
        };
        let mode = current.modes[chroma];
        let angle = mode
            .angle()
            .map(|angle| angle + 3 * i32::from(current.angles[chroma]));
        let plane = &mut self.frame.planes[part.plane];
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
            self.follow_luma(work, part);
        }
    }

    /// Adds the detail of luma to chroma.
    fn follow_luma(&mut self, work: &Work<'_>, part: Part) {
        let (across, down) = self.settings.shifts(part.plane);
        let (width, height) = (part.transform.width(), part.transform.height());
        let (x, y) = (4 * part.column, 4 * part.row);
        let [luma, chroma @ ..] = &mut self.frame.planes[..] else {
            return;
        };
        let mut detail = [[0_i32; 32]; 32];
        let last = (
            work.luma_end.0 - (1 << across),
            work.luma_end.1 - (1 << down),
        );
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
        let strength = i32::from(work.current.from_luma[part.plane - 1]);
        let most = self.settings.most();
        for (at, line) in detail[..height].iter().enumerate() {
            let out = chroma[part.plane - 1].row_mut(x, y + at, width);
            for (out, &luma) in out.iter_mut().zip(line) {
                let more = signed_round(strength * (luma - average), 6);
                *out = (i32::from(*out) + more).clamp(0, most) as u16;
            }
        }
    }

    /// Whether the block above or at the left was predicted smoothly.
    fn is_beside_smooth(&self, current: &Current, chroma: usize) -> bool {
        if chroma > 0 && !current.chroma {
            return false;
        }
        let (across, down) = self.settings.shifts(chroma);
        let (column, row) = (current.column, current.row);
        // the ones of its units that have the chroma are the last
        let last = |at: usize, shift: u8| at | usize::from(shift);
        let before = |at: usize, shift: u8| (at >> shift << shift) - 1;
        let is_smooth = |column: usize, row: usize| {
            let cell = self.frame.cells.at(column, row);
            let mode = if chroma > 0 {
                cell.chroma_mode
            } else {
                cell.luma_mode
            };
            mode.is_smooth()
        };
        (current.above[chroma] && is_smooth(last(column, across), before(row, down)))
            || (current.left[chroma] && is_smooth(before(column, across), last(row, down)))
    }

    fn add(&mut self, work: &Work<'_>, part: Part, read: &Read) {
        let target = Target {
            x: 4 * part.column,
            y: 4 * part.row,
            transform: part.transform,
            depth: self.settings.sequence.depth,
        };
        let plane = &mut self.frame.planes[part.plane];
        // all of them without loss
        let rows = if work.current.lossless { 4 } else { read.rows };
        let Levels {
            values,
            room,
            wide_room,
            ..
        } = &mut *self.levels;
        let values = &mut values[..rows * part.transform.coded().width()];
        if work.current.lossless {
            add_lossless(plane, target, values);
        } else if read.count == 1 && read.kernels == Kernels::default() {
            add_flat(plane, target, values[0]);
        } else if target.depth == 8 {
            add(plane, target, read.kernels, values, room);
        } else {
            add(plane, target, read.kernels, values, wide_room);
        }
        values.fill(0);
    }

    fn read_coefficients(&mut self, work: &Work<'_>, part: Part) -> Result<Read, Error> {
        let current = work.current;
        let Part {
            plane, transform, ..
        } = part;
        let chroma = usize::from(plane > 0);
        let context = self.zero_context(current, part);
        let size = usize::from((transform.longest() + transform.shortest()).div_ceil(2));
        if self
            .symbols
            .flag(&mut self.coefficients.all_zero[size][context])
        {
            if plane == 0 {
                self.put_kernels(part, Kernels::default());
            }
            self.put_edges(part, 0);
            return Ok(Read {
                count: 0,
                rows: 0,
                kernels: Kernels::default(),
            });
        }
        let kernels = if plane == 0 {
            let kernels = self.read_kernels(current, transform);
            self.put_kernels(part, kernels);
            kernels
        } else {
            self.chroma_kernels(current, part)
        };
        let coded = transform.coded();
        let class = kernels.class();
        let count = self.read_count(coded, size, chroma, class);
        let order = match class {
            Class::Both => Order::Diagonal,
            Class::Down => Order::Rows,
            Class::Across => Order::Columns,
        };
        let places = &scan(coded, order)[..count];
        let group = Group {
            coded,
            // the shape of the whole one
            transform,
            size,
            chroma,
        };
        let used = match class {
            Class::Both => self.read_sizes::<Both>(places, group),
            Class::Down => self.read_sizes::<Down>(places, group),
            Class::Across => self.read_sizes::<Across>(places, group),
        };
        let (edge, rows) = self.read_values(used, part, group, &work.steps[plane], kernels)?;
        self.put_edges(part, edge);
        Ok(Read {
            count,
            rows,
            kernels,
        })
    }

    /// Reads one more than the place of the last coefficient.
    fn read_count(&mut self, coded: Transform, size: usize, chroma: usize, class: Class) -> usize {
        let one_way = usize::from(class != Class::Both);
        let (cdfs, symbols) = (&mut self.coefficients, &mut self.symbols);
        let group = match coded.across + coded.down {
            0 => symbols.read(&mut cdfs.end_16[chroma][one_way]),
            1 => symbols.read(&mut cdfs.end_32[chroma][one_way]),
            2 => symbols.read(&mut cdfs.end_64[chroma][one_way]),
            3 => symbols.read(&mut cdfs.end_128[chroma][one_way]),
            4 => symbols.read(&mut cdfs.end_256[chroma][one_way]),
            5 => symbols.read(&mut cdfs.end_512[chroma]),
            _ => symbols.read(&mut cdfs.end_1024[chroma]),
        };
        // 1, 2, 3 and 4, 5 to 8, 9 to 16 and so on
        let Some(bits) = group.checked_sub(2) else {
            return group + 1;
        };
        let high = symbols.flag(&mut cdfs.end_extra[size][chroma][bits]);
        let rest = symbols.bits(bits as u32) as usize;
        (1 << (bits + 1)) + 1 + (usize::from(high) << bits) + rest
    }

    /// Reads how large the coefficients are, from the last to the first, up to 15. Gives how many
    /// are not zero.
    #[inline(never)]
    fn read_sizes<N: Near>(&mut self, places: &[u16], group: Group) -> usize {
        let cdfs = &mut self.coefficients;
        // a copy stays in registers
        let symbols = &mut self.symbols.clone();
        let Group {
            coded,
            size,
            chroma,
            ..
        } = group;
        let Levels { sizes, used, .. } = &mut *self.levels;
        let bases = &mut cdfs.base[size][chroma];
        let ranges = &mut cdfs.range[size.min(3)][chroma];
        let shift = coded.across + 2;
        let Some((&last, before)) = places.split_last() else {
            return 0;
        };
        let area = coded.width() * coded.height();
        let context = match before.len() {
            0 => 0,
            at if at <= area / 8 => 1,
            at if at <= area / 4 => 2,
            _ => 3,
        };
        let starts = N::starts(group.transform);
        let mut level = symbols.read(&mut cdfs.last[size][chroma][context]) + 1;
        let (row, column) = place(last, shift);
        if level > 2 {
            // none are after it
            let start = starts[start(row, column)];
            level = more(symbols, &mut ranges[usize::from(start.range)]);
        }
        sizes[row * STRIDE + column] = cell(level);
        used[0] = last;
        let mut count = 1;
        for &spot in before.iter().rev() {
            let (row, column) = place(spot, shift);
            let start = starts[start(row, column)];
            let Some(near) = sizes[row * STRIDE + column..].first_chunk_mut::<REACH>() else {
                break;
            };
            let [a, b, c, d, e] = N::PLACES;
            let nearest = near[a] + near[b] + near[c];
            let mut level = symbols.read_4(&mut bases[start.base(nearest + near[d] + near[e])]);
            if level > 2 {
                level = more(symbols, &mut ranges[start.range(nearest)]);
            }
            near[0] = cell(level);
            used[count] = spot;
            count += usize::from(level > 0);
        }
        self.symbols = symbols.clone();
        count
    }

    /// Reads signs and the rest of large coefficients. Gives what the edges keep, and the rows
    /// that have any.
    #[inline(never)]
    fn read_values(
        &mut self,
        used: usize,
        part: Part,
        group: Group,
        steps: &Steps<'_>,
        kernels: Kernels,
    ) -> Result<(u8, usize), Error> {
        const LARGEST: u32 = 15;
        let context = self.sign_context(part);
        let signs = &mut self.coefficients.dc_sign[group.chroma][context];
        let symbols = &mut self.symbols.clone();
        let coded = group.coded;
        let shift = coded.across + 2;
        let steps = steps.of(part.transform, kernels);
        let Levels {
            sizes,
            values,
            used: places,
            ..
        } = &mut *self.levels;
        let (mut sum, mut sign, mut rows) = (0_u32, 0, 0);
        for &spot in places[..used].iter().rev() {
            let (row, column) = place(spot, shift);
            let level = take(&mut sizes[row * STRIDE + column]) & 0xFF;
            let negative = if spot == 0 {
                let negative = symbols.flag(signs);
                sign = if negative { 1 } else { 2 };
                negative
            } else {
                symbols.bit()
            };
            let mut level = u32::from(level);
            if level == LARGEST {
                level = level.wrapping_add(long(symbols)?) & 0xF_FFFF;
            }
            sum = sum.saturating_add(level);
            values[usize::from(spot)] = steps.value(spot.into(), level, negative);
            rows = rows.max(row + 1);
        }
        self.symbols = symbols.clone();
        Ok((sum.min(63) as u8 | sign << 6, rows))
    }

    /// The edges above and at the left of a part.
    fn edges(&self, part: Part) -> [&[u8]; 2] {
        let row = part.row & (31 >> self.settings.shifts(part.plane).1);
        [
            &self.above[part.plane][part.column..][..part.transform.columns()],
            &self.left[part.plane][row..][..part.transform.rows()],
        ]
    }

    /// Keeps `edge` for the parts after, as far as they are in the frame.
    fn put_edges(&mut self, part: Part, edge: u8) {
        let (columns, rows) = self.settings.units(part.plane);
        let (across, down) = (part.transform.columns(), part.transform.rows());
        let row = part.row & (31 >> self.settings.shifts(part.plane).1);
        let put = |edges: &mut [u8], seen: usize| {
            let seen = seen.min(edges.len());
            edges[..seen].fill(edge);
            edges[seen..].fill(0);
        };
        put(
            &mut self.above[part.plane][part.column..][..across],
            columns - part.column,
        );
        put(&mut self.left[part.plane][row..][..down], rows - part.row);
    }

    /// Which statistics tell whether a part has no coefficients.
    fn zero_context(&self, current: &Current, part: Part) -> usize {
        let edges = self.edges(part);
        let block = current.block.on_plane(self.settings.shifts(part.plane));
        let transform = part.transform;
        if part.plane > 0 {
            let used = edges.map(|edge| usize::from(edge.iter().any(|&edge| edge != 0)));
            let larger = block.across + block.down > transform.across + transform.down;
            return 7 + used[0] + used[1] + if larger { 3 } else { 0 };
        }
        if (block.across, block.down) == (transform.across, transform.down) {
            return 0;
        }
        let [above, left] = edges.map(|edge| edge.iter().map(|&edge| edge & 63).max().unwrap_or(0));
        let (most, least) = (above.max(left), above.min(left));
        match (least, most) {
            (_, 0) => 1,
            (0, _) => 2 + usize::from(most > 3),
            (_, ..=3) => 4,
            (..=3, _) => 5,
            _ => 6,
        }
    }

    /// Which statistics tell the sign of the first coefficient.
    fn sign_context(&self, part: Part) -> usize {
        let edges = self.edges(part);
        let signs = edges.iter().flat_map(|edge| edge.iter());
        let sum: i32 = signs
            .map(|&edge| match edge >> 6 {
                1 => -1,
                2 => 1,
                _ => 0,
            })
            .sum();
        match sum {
            0 => 0,
            ..0 => 1,
            _ => 2,
        }
    }

    fn set(&self, current: &Current, transform: Transform) -> Set {
        let reduced = self.settings.header.reduced_transforms;
        let (longest, shortest) = (transform.longest(), transform.shortest());
        match (current.copied, longest) {
            (_, 4) | (false, 3) => Set::OnlyDct,
            (true, 3) => Set::Copy2,
            (true, _) if reduced => Set::Copy2,
            (true, _) if shortest == 2 => Set::Copy12,
            (true, _) => Set::Copy16,
            (false, _) if reduced || shortest == 2 => Set::Intra5,
            (false, _) => Set::Intra7,
        }
    }

    fn read_kernels(&mut self, current: &Current, transform: Transform) -> Kernels {
        let set = self.set(current, transform);
        let header = &self.settings.header;
        let segment = &header.segments.all[usize::from(current.segment)];
        if set == Set::OnlyDct || segment.quantizer(header.quantizer.base) == 0 {
            return Kernels::default();
        }
        let mode = match current.recursive {
            Some(filter) => {
                const LIKE: [Mode; 5] = [
                    Mode::Dc,
                    Mode::Vertical,
                    Mode::Horizontal,
                    Mode::D157,
                    Mode::Dc,
                ];
                LIKE[usize::from(filter)]
            }
            None => current.modes[0],
        } as usize;
        let size = usize::from(transform.shortest());
        let (modes, symbols) = (&mut self.modes, &mut self.symbols);
        let read = match set {
            Set::Intra7 => symbols.read(&mut modes.intra_type_all[size][mode]),
            Set::Intra5 => symbols.read(&mut modes.intra_type[size][mode]),
            Set::Copy16 => symbols.read(&mut modes.copy_type_all[size]),
            Set::Copy12 => symbols.read(&mut modes.copy_type_16),
            Set::Copy2 => symbols.read(&mut modes.copy_type[size]),
            Set::OnlyDct => 0,
        };
        set.types()[read]
    }

    fn put_kernels(&mut self, part: Part, kernels: Kernels) {
        let (column, row) = (part.column & 31, part.row & 31);
        for line in &mut self.kernels[row..][..part.transform.rows()] {
            line[column..][..part.transform.columns()].fill(kernels);
        }
    }

    /// The transforms of chroma follow those of luma, or the mode.
    fn chroma_kernels(&self, current: &Current, part: Part) -> Kernels {
        if current.lossless {
            return Kernels::default();
        }
        let kernels = if current.copied {
            let (across, down) = self.settings.shifts(part.plane);
            let column = current.column.max(part.column << across);
            let row = current.row.max(part.row << down);
            self.kernels[row & 31][column & 31]
        } else {
            Kernels::of(current.modes[1])
        };
        let set = self.set(current, part.transform);
        if set.types().contains(&kernels) {
            kernels
        } else {
            Kernels::default()
        }
    }
}

/// What the statistics of coefficients depend on.
#[derive(Clone, Copy)]
struct Group {
    coded: Transform,
    transform: Transform,
    /// The mean of the sides, as a power of two over 4.
    size: usize,
    chroma: usize,
}

/// Which statistics tell a coefficient when those after it are zero.
#[derive(Clone, Copy)]
struct Start {
    base: u8,
    range: u8,
}

impl Start {
    /// The statistics of a size up to 3, by the sum of five cells after it.
    #[inline(always)]
    fn base(self, sum: u16) -> usize {
        if self.base == 0 {
            return 0;
        }
        usize::from(self.base) + usize::from((sum >> 8).div_ceil(2).min(4))
    }

    /// The statistics of a larger one, by the sum of the nearest three.
    #[inline(always)]
    fn range(self, sum: u16) -> usize {
        usize::from(self.range) + usize::from((sum & 0xFF).div_ceil(2).min(6))
    }
}

/// [`Start`] for each row, then column, up to 4.
type Starts = [Start; 25];

/// How the coefficients after one tell its statistics, for each [`Class`].
trait Near {
    /// Where they are, from the one they are for. The nearest three are first.
    const PLACES: [usize; 5];

    fn starts(transform: Transform) -> &'static Starts;
}

struct Both;
struct Down;
struct Across;

impl Near for Both {
    const PLACES: [usize; 5] = [1, STRIDE, STRIDE + 1, 2, 2 * STRIDE];

    fn starts(transform: Transform) -> &'static Starts {
        const fn table(tall: bool, wide: bool) -> Starts {
            let mut table = [Start {
                base: 21,
                range: 14,
            }; 25];
            let mut at = 0;
            while at < 25 {
                let (row, column) = (at / 5, at % 5);
                if tall && row < 2 {
                    table[at].base = 11;
                } else if wide && column < 2 {
                    table[at].base = 16;
                } else if row + column < 2 {
                    table[at].base = 1;
                } else if row + column < 4 {
                    table[at].base = 6;
                }
                if row < 2 && column < 2 {
                    table[at].range = 7;
                }
                at += 1;
            }
            table[0] = Start { base: 0, range: 0 };
            table
        }
        static SQUARE: Starts = table(false, false);
        static TALL: Starts = table(true, false);
        static WIDE: Starts = table(false, true);
        let Transform { across, down } = transform;
        if across < down {
            &TALL
        } else if across > down {
            &WIDE
        } else {
            &SQUARE
        }
    }
}

/// Only how far a place is along `down` or across matters.
const fn one_way(down: bool) -> Starts {
    let mut table = [Start {
        base: 36,
        range: 14,
    }; 25];
    let mut at = 0;
    while at < 25 {
        let far = if down { at / 5 } else { at % 5 };
        if far < 2 {
            table[at].base = 26 + 5 * far as u8;
        }
        if far == 0 {
            table[at].range = 7;
        }
        at += 1;
    }
    table[0].range = 0;
    table
}

impl Near for Down {
    const PLACES: [usize; 5] = [1, STRIDE, 2 * STRIDE, 3 * STRIDE, 4 * STRIDE];

    fn starts(_: Transform) -> &'static Starts {
        static STARTS: Starts = one_way(true);
        &STARTS
    }
}

impl Near for Across {
    const PLACES: [usize; 5] = [1, STRIDE, 2, 3, 4];

    fn starts(_: Transform) -> &'static Starts {
        static STARTS: Starts = one_way(false);
        &STARTS
    }
}

/// Where the [`Start`] of a place is.
#[inline(always)]
fn start(row: usize, column: usize) -> usize {
    row.min(4) * 5 + column.min(4)
}

/// How a size is kept in [`Levels`].
#[inline(always)]
fn cell(level: usize) -> u16 {
    (level | level.min(3) << 8) as u16
}

/// The row and column of a place.
#[inline(always)]
fn place(spot: u16, shift: u8) -> (usize, usize) {
    let spot = usize::from(spot);
    (spot >> shift, spot & ((1 << shift) - 1))
}

/// Reads a size above 2, 15 at most.
#[inline(always)]
fn more(symbols: &mut Symbols<'_>, cdf: &mut [u16; 5]) -> usize {
    let mut level = 3;
    for _ in 0..4 {
        let read = symbols.read_4(cdf);
        level += read;
        if read < 3 {
            break;
        }
    }
    level
}

/// Reads what a size is above 15: as many zeros as it has bits after the first, then those.
fn long(symbols: &mut Symbols<'_>) -> Result<u32, Error> {
    let mut bits = 0;
    while !symbols.bit() {
        bits += 1;
        if bits > 31 {
            return Err(Error::Damaged);
        }
    }
    Ok(((1 << bits) | symbols.bits(bits)) - 1)
}
