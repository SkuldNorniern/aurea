//! The headers of slices.

use alloc::vec::Vec;

use super::sets::{Order, Sequence, Settings};
use crate::Error;
use crate::common::layout::Chroma;
use crate::common::nal::Bits;

/// Which rows of a frame a picture has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Part {
    #[default]
    Frame,
    Top,
    Bottom,
}

impl Part {
    /// A bit for the top field and one for the bottom field.
    pub(super) const fn fields(self) -> u8 {
        match self {
            Self::Top => 1,
            Self::Bottom => 2,
            Self::Frame => 3,
        }
    }

    pub(super) const fn is_field(self) -> bool {
        !matches!(self, Self::Frame)
    }

    /// The top field for 0, or the bottom field.
    pub(super) const fn field(at: usize) -> Self {
        if at == 0 { Self::Top } else { Self::Bottom }
    }

    /// The other field.
    pub(super) const fn other(self) -> Self {
        match self {
            Self::Frame => Self::Frame,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
    }
}

/// What the macroblocks of a slice may be predicted from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// Other pictures, one for each part.
    One,
    /// Other pictures, up to two.
    Two,
    /// Their own one.
    Intra,
}

/// How a list of references is changed.
#[derive(Clone, Copy, Debug)]
pub(super) enum Change {
    /// The next one is the picture with a number that is so far from the last.
    Short(i32),
    /// It is the one with this number among those that stay.
    Long(u32),
}

/// What happens to pictures that others may be predicted from.
#[derive(Clone, Copy, Debug)]
pub(super) enum Mark {
    /// The one so many before is no longer used.
    Drop(u32),
    DropLong(u32),
    /// The one so many before stays, as this number.
    Stay(u32, u32),
    /// Only numbers below this one stay.
    Limit(u32),
    DropAll,
    /// The picture itself stays, as this number.
    StaySelf(u32),
}

/// The weights of samples from one reference, for each plane.
#[derive(Clone, Copy, Debug)]
pub(super) struct Weights {
    pub(super) by: [i32; 3],
    pub(super) more: [i32; 3],
}

#[derive(Clone, Debug, Default)]
pub(super) struct Weighing {
    /// Bits of the weights after the point, for luma and chroma.
    pub(super) shifts: [u32; 2],
    pub(super) lists: [Vec<Weights>; 2],
}

/// Where edges are smoothed, and how much.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Smoothing {
    #[default]
    All,
    None,
    /// Not where another slice begins.
    Inside,
}

#[derive(Clone, Debug)]
pub(super) struct Header {
    /// The first macroblock, or pair of them.
    pub(super) first: usize,
    pub(super) kind: Kind,
    pub(super) is_key: bool,
    pub(super) is_reference: bool,
    pub(super) frame_num: u32,
    pub(super) part: Part,
    pub(super) key: u32,
    pub(super) order: [i32; 3],
    pub(super) copy: u32,
    /// Whether vectors that are not stored come from those around them.
    pub(super) direct_from_near: bool,
    pub(super) references: [usize; 2],
    pub(super) changes: [Vec<Change>; 2],
    pub(super) weighing: Option<Weighing>,
    /// `None` when the oldest one goes. For a key picture, whether it stays.
    pub(super) marks: Option<Vec<Mark>>,
    /// Which contexts it starts from, 0 for intra ones.
    pub(super) contexts: usize,
    pub(super) quantizer: i32,
    pub(super) smoothing: Smoothing,
    pub(super) offsets: [i32; 2],
    pub(super) settings: u32,
}

/// The kind of a unit and whether others are predicted from it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Unit {
    pub(super) kind: u8,
    pub(super) is_reference: bool,
}

/// A slice of a key picture.
const KEY: u8 = 5;

/// Which settings the slice in `bits` uses.
pub(super) fn settings_of(mut bits: Bits<'_>) -> Result<u32, Error> {
    bits.long();
    bits.long();
    bits.up_to(255)
}

impl Header {
    /// Reads a header up to the macroblocks.
    pub(super) fn read(
        bits: &mut Bits<'_>,
        unit: Unit,
        sequence: &Sequence,
        settings: &Settings,
    ) -> Result<Self, Error> {
        let first = bits.long() as usize;
        let kind = match bits.up_to(9)? % 5 {
            0 => Kind::One,
            1 => Kind::Two,
            2 => Kind::Intra,
            _ => return Err(Error::Unsupported),
        };
        let mut header = Self {
            first,
            kind,
            is_key: unit.kind == KEY,
            is_reference: unit.is_reference,
            frame_num: 0,
            part: Part::Frame,
            key: 0,
            order: [0; 3],
            copy: 0,
            direct_from_near: false,
            references: [0; 2],
            changes: [Vec::new(), Vec::new()],
            weighing: None,
            marks: None,
            contexts: 0,
            quantizer: 0,
            smoothing: Smoothing::All,
            offsets: [0; 2],
            settings: bits.long(),
        };
        header.read_place(bits, sequence, settings);
        header.read_references(bits, sequence, settings)?;
        if header.is_reference {
            header.read_marks(bits)?;
        }
        if settings.arithmetic && header.kind != Kind::Intra {
            header.contexts = 1 + bits.up_to(2)? as usize;
        }
        header.quantizer = settings.quantizer + bits.signed();
        let least = -6 * (i32::from(sequence.depth) - 8);
        if !(least..=51).contains(&header.quantizer) {
            return Err(Error::Damaged);
        }
        if settings.tells_smoothing {
            header.read_smoothing(bits)?;
        }
        bits.check()?;
        Ok(header)
    }

    fn read_place(&mut self, bits: &mut Bits<'_>, sequence: &Sequence, settings: &Settings) {
        self.frame_num = bits.bits(sequence.frame_num_bits);
        if !sequence.only_frames && bits.flag() {
            self.part = Part::field(usize::from(bits.flag()));
        }
        if self.is_key {
            self.key = bits.long();
        }
        let tells_bottom = settings.tells_order && !self.part.is_field();
        match sequence.order {
            Order::Bits(count) => {
                self.order[0] = bits.bits(count) as i32;
                if tells_bottom {
                    self.order[1] = bits.signed();
                }
            }
            Order::Cycle {
                is_as_expected: false,
                ..
            } => {
                self.order[0] = bits.signed();
                if tells_bottom {
                    self.order[1] = bits.signed();
                }
            }
            _ => {}
        }
        if settings.has_copies {
            self.copy = bits.long();
        }
    }

    fn read_references(
        &mut self,
        bits: &mut Bits<'_>,
        sequence: &Sequence,
        settings: &Settings,
    ) -> Result<(), Error> {
        let lists = match self.kind {
            Kind::Intra => return Ok(()),
            Kind::One => 1,
            Kind::Two => 2,
        };
        if lists == 2 {
            self.direct_from_near = bits.flag();
        }
        let own = bits.flag();
        let most = if self.part.is_field() { 32 } else { 16 };
        for list in 0..lists {
            let count = if own {
                bits.up_to(31)? + 1
            } else {
                settings.references[list]
            };
            if count > most {
                return Err(Error::Damaged);
            }
            self.references[list] = count as usize;
        }
        for list in self.changes.iter_mut().take(lists) {
            *list = changes(bits)?;
        }
        let is_weighted = match self.kind {
            Kind::One => settings.weighted,
            _ => settings.weighted_pairs == 1,
        };
        if is_weighted {
            self.weighing = Some(self.weighing(bits, sequence, lists)?);
        }
        Ok(())
    }

    fn weighing(
        &self,
        bits: &mut Bits<'_>,
        sequence: &Sequence,
        lists: usize,
    ) -> Result<Weighing, Error> {
        let has_chroma = sequence.chroma != Chroma::None;
        let mut weighing = Weighing::default();
        weighing.shifts[0] = bits.up_to(7)?;
        if has_chroma {
            weighing.shifts[1] = bits.up_to(7)?;
        }
        let shifts = weighing.shifts;
        // offsets are for samples of a byte
        let more = [sequence.depth, sequence.chroma_depth].map(|depth| depth - 8);
        for list in 0..lists {
            for _ in 0..self.references[list] {
                let mut weights = Weights {
                    by: [1 << shifts[0], 1 << shifts[1], 1 << shifts[1]],
                    more: [0; 3],
                };
                for planes in [0..1, 1..3].into_iter().take(1 + usize::from(has_chroma)) {
                    if !bits.flag() {
                        continue;
                    }
                    for plane in planes {
                        weights.by[plane] = bits.within(128)?;
                        weights.more[plane] = bits.within(128)? << more[plane.min(1)];
                    }
                }
                weighing.lists[list].push(weights);
            }
        }
        Ok(weighing)
    }

    fn read_marks(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        /// More than there are pictures.
        const MOST: usize = 70;
        if self.is_key {
            bits.skip(1);
            let stays = bits.flag();
            self.marks = stays.then(|| [Mark::StaySelf(0)].into());
            return Ok(());
        }
        if !bits.flag() {
            return Ok(());
        }
        let mut marks = Vec::new();
        while marks.len() < MOST {
            marks.push(match bits.up_to(6)? {
                0 => {
                    self.marks = Some(marks);
                    return bits.check();
                }
                1 => Mark::Drop(bits.long()),
                2 => Mark::DropLong(bits.long()),
                3 => {
                    let before = bits.long();
                    Mark::Stay(before, bits.up_to(15)?)
                }
                4 => Mark::Limit(bits.up_to(16)?),
                5 => Mark::DropAll,
                _ => Mark::StaySelf(bits.up_to(15)?),
            });
        }
        Err(Error::Damaged)
    }

    fn read_smoothing(&mut self, bits: &mut Bits<'_>) -> Result<(), Error> {
        self.smoothing = match bits.up_to(2)? {
            0 => Smoothing::All,
            1 => Smoothing::None,
            _ => Smoothing::Inside,
        };
        if self.smoothing != Smoothing::None {
            self.offsets = [2 * bits.within(6)?, 2 * bits.within(6)?];
        }
        Ok(())
    }

    /// Whether both are of the same picture.
    pub(super) fn is_of_same(&self, other: &Self) -> bool {
        let of = |header: &Self| {
            let kind = (header.is_reference, header.is_key, header.key);
            let place = (header.frame_num, header.part, header.order);
            (place, kind, header.settings)
        };
        of(self) == of(other)
    }

    /// Whether the marks drop all pictures.
    pub(super) fn drops_all(&self) -> bool {
        let marks = self.marks.as_deref().unwrap_or_default();
        marks.iter().any(|mark| matches!(mark, Mark::DropAll))
    }
}

fn changes(bits: &mut Bits<'_>) -> Result<Vec<Change>, Error> {
    /// One for each picture and one that ends them.
    const MOST: usize = 33;
    let mut changes = Vec::new();
    if !bits.flag() {
        return Ok(changes);
    }
    while changes.len() < MOST {
        let kind = bits.up_to(3)?;
        if kind == 3 {
            return Ok(changes);
        }
        let by = bits.long();
        changes.push(match kind {
            0 => Change::Short(-(by as i32).wrapping_add(1)),
            1 => Change::Short((by as i32).wrapping_add(1)),
            _ => Change::Long(by),
        });
    }
    Err(Error::Damaged)
}
