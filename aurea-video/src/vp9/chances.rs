//! The chances values are coded with: how a frame changes them, and how they learn from it (6.3 and
//! 8.4 of the specification).

use super::header::{Header, SWITCHABLE};
use super::tables::chances::*;
use crate::Error;
use crate::common::bool::BoolDecoder;

/// The transform size of each block is told.
pub(super) const SELECTED: u8 = 4;

/// The branches after which each value comes, as [`BoolDecoder::tree`] takes them.
pub(super) mod trees {
    pub(in super::super) const PARTITION: [i8; 6] = [0, 2, -1, 4, -2, -3];
    pub(in super::super) const MODE: [i8; 18] = [
        0, 2, -9, 4, -1, 6, 8, 12, -2, 10, -4, -5, -3, 14, -8, 16, -6, -7,
    ];
    pub(in super::super) const SEGMENT: [i8; 14] =
        [2, 4, 6, 8, 10, 12, 0, -1, -2, -3, -4, -5, -6, -7];
    pub(in super::super) const TRANSFORM: [i8; 6] = [0, 2, -1, 4, -2, -3];
    pub(in super::super) const TRANSFORM_16: [i8; 4] = [0, 2, -1, -2];
    pub(in super::super) const PAIR: [i8; 2] = [0, -1];
    pub(in super::super) const INTER_MODE: [i8; 6] = [-2, 2, 0, 4, -1, -3];
    pub(in super::super) const FILTER: [i8; 4] = [0, 2, -1, -2];
    pub(in super::super) const FOUR: [i8; 6] = [0, 2, -1, 4, -2, -3];
    pub(in super::super) const MOVE_CLASS: [i8; 20] = [
        0, 2, -1, 4, 6, 8, -2, -3, 10, 12, -4, -5, -6, 14, 16, 18, -7, -8, -9, -10,
    ];
}

/// Chances of the coefficients in one size of transform, for luma or chroma, intra or inter: by band
/// and context.
pub(super) type Coefficients = [[[u8; 3]; 6]; 6];

/// The chances of one direction of a vector.
#[derive(Clone, Copy, Debug)]
pub(super) struct Move {
    pub(super) sign: u8,
    pub(super) class: [u8; 10],
    pub(super) small: u8,
    pub(super) bits: [u8; 10],
    pub(super) small_quarter: [[u8; 3]; 2],
    pub(super) quarter: [u8; 3],
    pub(super) small_eighth: u8,
    pub(super) eighth: u8,
}

#[derive(Clone, Debug)]
pub(super) struct Chances {
    pub(super) transform_8: [[u8; 1]; 2],
    pub(super) transform_16: [[u8; 2]; 2],
    pub(super) transform_32: [[u8; 3]; 2],
    pub(super) coefficients: [[[Coefficients; 2]; 2]; 4],
    pub(super) skip: [u8; 3],
    pub(super) inter_mode: [[u8; 3]; 7],
    pub(super) filter: [[u8; 2]; 4],
    pub(super) is_inter: [u8; 4],
    pub(super) compound: [u8; 5],
    pub(super) single_reference: [[u8; 2]; 5],
    pub(super) compound_reference: [u8; 5],
    pub(super) luma: [[u8; 9]; 4],
    pub(super) chroma: [[u8; 9]; 10],
    pub(super) partition: [[u8; 3]; 16],
    pub(super) joint: [u8; 3],
    pub(super) moves: [Move; 2],
}

impl Default for Chances {
    fn default() -> Self {
        let direction = |at: usize| Move {
            sign: MOVE_SIGN[at],
            class: MOVE_CLASS[at],
            small: MOVE_SMALL[at],
            bits: MOVE_BITS[at],
            small_quarter: MOVE_SMALL_QUARTER[at],
            quarter: MOVE_QUARTER[at],
            small_eighth: MOVE_SMALL_EIGHTH[at],
            eighth: MOVE_EIGHTH[at],
        };
        Self {
            transform_8: TRANSFORM_8,
            transform_16: TRANSFORM_16,
            transform_32: TRANSFORM_32,
            coefficients: COEFFICIENTS,
            skip: SKIP,
            inter_mode: INTER_MODE,
            filter: FILTER,
            is_inter: IS_INTER,
            compound: COMPOUND,
            single_reference: SINGLE_REFERENCE,
            compound_reference: COMPOUND_REFERENCE,
            luma: LUMA,
            chroma: CHROMA,
            partition: PARTITION,
            joint: MOVE_JOINT,
            moves: [direction(0), direction(1)],
        }
    }
}

/// How often values came in one direction of a vector.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct MoveCounts {
    pub(super) sign: [u32; 2],
    pub(super) class: [u32; 11],
    pub(super) small: [u32; 2],
    pub(super) bits: [[u32; 2]; 10],
    pub(super) small_quarter: [[u32; 4]; 2],
    pub(super) quarter: [u32; 4],
    pub(super) small_eighth: [u32; 2],
    pub(super) eighth: [u32; 2],
}

/// How often coefficients were 0, 1 or more, and how often there were none left and some.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Tokens {
    pub(super) values: [u32; 3],
    pub(super) more: [u32; 2],
}

/// As [`Coefficients`].
pub(super) type TokenCounts = [[Tokens; 6]; 6];

/// How often each value came in a frame.
#[derive(Clone, Debug, Default)]
pub(super) struct Counts {
    /// By the largest size there could be.
    pub(super) transform: [[[u32; 4]; 2]; 3],
    pub(super) tokens: [[[TokenCounts; 2]; 2]; 4],
    pub(super) skip: [[u32; 2]; 3],
    pub(super) inter_mode: [[u32; 4]; 7],
    pub(super) filter: [[u32; 3]; 4],
    pub(super) is_inter: [[u32; 2]; 4],
    pub(super) compound: [[u32; 2]; 5],
    pub(super) single_reference: [[[u32; 2]; 2]; 5],
    pub(super) compound_reference: [[u32; 2]; 5],
    pub(super) luma: [[u32; 10]; 4],
    pub(super) chroma: [[u32; 10]; 10],
    pub(super) partition: [[u32; 4]; 16],
    pub(super) joint: [u32; 4],
    pub(super) moves: [MoveCounts; 2],
}

/// Adds counts of another tile.
trait Add {
    fn add(&mut self, other: &Self);
}

impl Add for u32 {
    fn add(&mut self, other: &Self) {
        *self += other;
    }
}

impl<T: Add, const N: usize> Add for [T; N] {
    fn add(&mut self, other: &Self) {
        for (own, other) in self.iter_mut().zip(other) {
            own.add(other);
        }
    }
}

macro_rules! add_each {
    ($of:ty: $($field:ident)*) => {
        impl Add for $of {
            fn add(&mut self, other: &Self) {
                $(self.$field.add(&other.$field);)*
            }
        }
    };
}

add_each!(MoveCounts: sign class small bits small_quarter quarter small_eighth eighth);
add_each!(Tokens: values more);
add_each!(Counts: transform tokens skip inter_mode filter is_inter compound single_reference
    compound_reference luma chroma partition joint moves);

impl Counts {
    pub(super) fn merge(&mut self, other: &Self) {
        self.add(other);
    }
}

/// Which references two at once are from: one is always the same, the other is one of two.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pairing {
    pub(super) fixed: i8,
    pub(super) others: [i8; 2],
}

/// How many references inter blocks have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum References {
    One,
    Two,
    /// Each block tells.
    Told,
}

/// What the compressed header tells besides chances.
#[derive(Clone, Copy, Debug)]
pub(super) struct Modes {
    /// The largest transform, or [`SELECTED`].
    pub(super) transform: u8,
    pub(super) references: References,
    pub(super) pairing: Pairing,
}

/// Chances that a frame moves one by one, all in the order they have here.
trait Each {
    fn each(&mut self, by: &mut impl FnMut(&mut u8));
}

impl Each for u8 {
    fn each(&mut self, by: &mut impl FnMut(&mut u8)) {
        by(self);
    }
}

impl<T: Each, const N: usize> Each for [T; N] {
    fn each(&mut self, by: &mut impl FnMut(&mut u8)) {
        for part in self {
            part.each(by);
        }
    }
}

/// Reads the compressed header, which changes `chances`.
pub(super) fn read(data: &[u8], header: &Header, chances: &mut Chances) -> Result<Modes, Error> {
    let bools = &mut start(data)?;
    let transform = if header.quantizer.is_lossless() {
        0
    } else {
        match bools.byte(2) {
            3 => 3 + bools.byte(1),
            size => size,
        }
    };
    if transform == SELECTED {
        update(bools, &mut chances.transform_8);
        update(bools, &mut chances.transform_16);
        update(bools, &mut chances.transform_32);
    }
    for size in &mut chances.coefficients[..=usize::from(transform.min(3))] {
        if bools.flag() {
            for bands in size.iter_mut().flatten() {
                update(
                    bools,
                    bands[0].first_chunk_mut::<3>().ok_or(Error::Damaged)?,
                );
                update(bools, bands[1..].as_flattened_mut());
            }
        }
    }
    update(bools, &mut chances.skip);
    let mut modes = Modes {
        transform,
        references: References::One,
        pairing: pairing(header),
    };
    if !header.is_intra() {
        update(bools, &mut chances.inter_mode);
        if header.taps == SWITCHABLE {
            update(bools, &mut chances.filter);
        }
        update(bools, &mut chances.is_inter);
        modes.references = references(bools, header);
        reference_chances(bools, modes.references, chances);
        update(bools, &mut chances.luma);
        update(bools, &mut chances.partition);
        moves(bools, header.precise, chances);
    }
    Ok(modes)
}

/// A decoder of what comes after its first bit.
pub(super) fn start(data: &[u8]) -> Result<BoolDecoder<'_>, Error> {
    let mut bools = BoolDecoder::new(data);
    if data.is_empty() || bools.flag() {
        return Err(Error::Damaged);
    }
    Ok(bools)
}

fn pairing(header: &Header) -> Pairing {
    let [_, last, golden, alternate] = header.later;
    let (fixed, others) = if last == golden {
        (3, [1, 2])
    } else if last == alternate {
        (2, [1, 3])
    } else {
        (1, [2, 3])
    };
    Pairing { fixed, others }
}

fn references(bools: &mut BoolDecoder<'_>, header: &Header) -> References {
    let [_, last, golden, alternate] = header.later;
    if (golden == last && alternate == last) || !bools.flag() {
        References::One
    } else if bools.flag() {
        References::Told
    } else {
        References::Two
    }
}

fn reference_chances(bools: &mut BoolDecoder<'_>, references: References, chances: &mut Chances) {
    if references == References::Told {
        update(bools, &mut chances.compound);
    }
    if references != References::Two {
        update(bools, &mut chances.single_reference);
    }
    if references != References::One {
        update(bools, &mut chances.compound_reference);
    }
}

fn moves(bools: &mut BoolDecoder<'_>, precise: bool, chances: &mut Chances) {
    let mut set = |chance: &mut u8| {
        if bools.get(252) {
            *chance = bools.byte(7) << 1 | 1;
        }
    };
    chances.joint.each(&mut set);
    for way in &mut chances.moves {
        way.sign.each(&mut set);
        way.class.each(&mut set);
        way.small.each(&mut set);
        way.bits.each(&mut set);
    }
    for way in &mut chances.moves {
        way.small_quarter.each(&mut set);
        way.quarter.each(&mut set);
    }
    if precise {
        for way in &mut chances.moves {
            way.small_eighth.each(&mut set);
            way.eighth.each(&mut set);
        }
    }
}

/// Moves each of the chances that the frame tells to.
fn update(bools: &mut BoolDecoder<'_>, chances: &mut (impl Each + ?Sized)) {
    chances.each(&mut |chance| {
        if bools.get(252) {
            *chance = moved(*chance, distance(bools));
        }
    });
}

impl<T: Each> Each for [T] {
    fn each(&mut self, by: &mut impl FnMut(&mut u8)) {
        for part in self {
            part.each(by);
        }
    }
}

fn distance(bools: &mut BoolDecoder<'_>) -> u8 {
    if !bools.flag() {
        return bools.byte(4);
    }
    if !bools.flag() {
        return bools.byte(4) + 16;
    }
    if !bools.flag() {
        return bools.byte(5) + 32;
    }
    let value = bools.byte(7);
    if value < 65 {
        return value + 64;
    }
    (value << 1) - 1 + bools.byte(1)
}

/// `chance` moved by what the code `distance` stands for (6.3.5).
fn moved(chance: u8, distance: u8) -> u8 {
    let by = i32::from(*INVERSE_MAP.get(usize::from(distance)).unwrap_or(&253));
    let from = i32::from(chance) - 1;
    let near = |by: i32, from: i32| {
        if by > 2 * from {
            by
        } else if by & 1 == 1 {
            from - ((by + 1) >> 1)
        } else {
            from + (by >> 1)
        }
    };
    let moved = if from << 1 <= 255 {
        1 + near(by, from)
    } else {
        255 - near(by, 254 - from)
    };
    moved.clamp(1, 255) as u8
}

/// How far chances go to what was counted: after how many times all the way, and what that is in
/// 256ths.
#[derive(Clone, Copy)]
struct Speed {
    enough: u32,
    most: u32,
}

const MODES: Speed = Speed {
    enough: 20,
    most: 128,
};

impl Speed {
    fn pair(self, chance: &mut u8, [zeros, ones]: [u32; 2]) {
        let total = zeros + ones;
        if total == 0 {
            return;
        }
        let zeros = (u64::from(zeros) << 8) + u64::from(total >> 1);
        let counted = (zeros / u64::from(total)).clamp(1, 255) as u32;
        let factor = self.most * total.min(self.enough) / self.enough;
        let sum = u32::from(*chance) * (256 - factor) + counted * factor;
        *chance = ((sum + 128) >> 8) as u8;
    }

    /// Changes the chances of the branches from `at` on, and gives how often it came there.
    fn tree(self, tree: &[i8], at: usize, chances: &mut [u8], counts: &[u32]) -> u32 {
        let [zeros, ones] = [tree[at], tree[at + 1]].map(|next| {
            if next <= 0 {
                counts[usize::from(next.unsigned_abs())]
            } else {
                self.tree(tree, usize::from(next.unsigned_abs()), chances, counts)
            }
        });
        self.pair(&mut chances[at >> 1], [zeros, ones]);
        zeros + ones
    }
}

fn pairs<const N: usize>(chances: &mut [u8; N], counts: &[[u32; 2]; N]) {
    for (chance, counts) in chances.iter_mut().zip(counts) {
        MODES.pair(chance, *counts);
    }
}

fn trees_of<const N: usize, const M: usize, const K: usize>(
    tree: &[i8],
    chances: &mut [[u8; M]; N],
    counts: &[[u32; K]; N],
) {
    for (chances, counts) in chances.iter_mut().zip(counts) {
        MODES.tree(tree, 0, chances, counts);
    }
}

/// The chances after a frame that was read with `own`, made from `before` with changes: those from
/// before, moved to what was `counted`. `after_key` for a frame after a key frame.
pub(super) fn learn(
    own: &Chances,
    before: &Chances,
    counted: &Counts,
    header: &Header,
    after_key: bool,
) -> Chances {
    let most = if after_key && !header.is_intra() {
        128
    } else {
        112
    };
    let speed = Speed { enough: 24, most };
    let mut chances = own.clone();
    chances.coefficients = before.coefficients;
    let sizes = chances.coefficients.iter_mut().zip(&counted.tokens);
    for (chances, counts) in sizes {
        let chances = chances.as_flattened_mut().as_flattened_mut();
        let counts = counts.as_flattened().as_flattened();
        let contexts = chances.as_flattened_mut().iter_mut();
        for ([more, zero, one], counts) in contexts.zip(counts.as_flattened()) {
            let [zeros, ones, others] = counts.values;
            speed.pair(more, counts.more);
            speed.pair(zero, [zeros, ones + others]);
            speed.pair(one, [ones, others]);
        }
    }
    if header.is_intra() {
        return chances;
    }
    let coefficients = chances.coefficients;
    chances = before.clone();
    chances.coefficients = coefficients;
    learn_modes(&mut chances, counted);
    learn_moves(&mut chances, counted, header.precise);
    if header.taps == SWITCHABLE {
        trees_of(&trees::FILTER, &mut chances.filter, &counted.filter);
    }
    chances
}

fn learn_modes(chances: &mut Chances, counted: &Counts) {
    pairs(&mut chances.is_inter, &counted.is_inter);
    pairs(&mut chances.compound, &counted.compound);
    pairs(&mut chances.compound_reference, &counted.compound_reference);
    let single = chances.single_reference.iter_mut();
    for (chances, counts) in single.zip(&counted.single_reference) {
        pairs(chances, counts);
    }
    pairs(&mut chances.skip, &counted.skip);
    trees_of(
        &trees::INTER_MODE,
        &mut chances.inter_mode,
        &counted.inter_mode,
    );
    trees_of(&trees::MODE, &mut chances.luma, &counted.luma);
    trees_of(&trees::MODE, &mut chances.chroma, &counted.chroma);
    trees_of(
        &trees::PARTITION,
        &mut chances.partition,
        &counted.partition,
    );
    // none were counted where a size was not told
    let [small, middle, large] = &counted.transform;
    trees_of(&trees::PAIR, &mut chances.transform_8, small);
    trees_of(&trees::TRANSFORM_16, &mut chances.transform_16, middle);
    trees_of(&trees::TRANSFORM, &mut chances.transform_32, large);
}

fn learn_moves(chances: &mut Chances, counted: &Counts, precise: bool) {
    MODES.tree(&trees::FOUR, 0, &mut chances.joint, &counted.joint);
    for (way, counts) in chances.moves.iter_mut().zip(&counted.moves) {
        MODES.pair(&mut way.sign, counts.sign);
        MODES.tree(&trees::MOVE_CLASS, 0, &mut way.class, &counts.class);
        MODES.pair(&mut way.small, counts.small);
        pairs(&mut way.bits, &counts.bits);
        trees_of(&trees::FOUR, &mut way.small_quarter, &counts.small_quarter);
        MODES.tree(&trees::FOUR, 0, &mut way.quarter, &counts.quarter);
        if precise {
            MODES.pair(&mut way.small_eighth, counts.small_eighth);
            MODES.pair(&mut way.eighth, counts.eighth);
        }
    }
}
